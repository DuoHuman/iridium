//! Known user sound packs → iridium categories. spec://vibe#sound-packs
//!
//! `assets/packs.toml` maps files of recognised pack folders (e.g. AuExtra*)
//! into built-in or new categories, so presets use them automatically.

use crate::error::VibeError;
use crate::library::{Kind, TimeOfDay};
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
pub struct PackCategory {
    pub name: String,
    pub kind: Kind,
    #[serde(default)]
    pub base_rate_per_min: f32,
    #[serde(default = "any")]
    pub time_of_day: Vec<TimeOfDay>,
}

fn any() -> Vec<TimeOfDay> {
    vec![TimeOfDay::Any]
}

#[derive(Clone, Debug, Deserialize)]
pub struct PackRule {
    /// Sub-folder name (case-insensitive).
    pub folder: String,
    /// File stems; `prefix*` = prefix match. Case-insensitive.
    pub files: Vec<String>,
    pub category: String,
    /// Overrides the category's kind for these files.
    #[serde(default)]
    pub kind: Option<Kind>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PackFile {
    #[serde(default, rename = "category")]
    pub categories: Vec<PackCategory>,
    #[serde(default, rename = "rule")]
    pub rules: Vec<PackRule>,
}

/// Where a pack file goes.
#[derive(Clone, Debug, PartialEq)]
pub struct PackTarget {
    pub category: String,
    pub kind: Kind,
}

impl PackFile {
    pub fn parse(text: &str) -> Result<Self, VibeError> {
        let p: PackFile = toml::from_str(text).map_err(|e| VibeError::Manifest(format!("packs: {e}")))?;
        for r in &p.rules {
            if !p.categories.iter().any(|c| c.name == r.category) {
                return Err(VibeError::Manifest(format!("packs: rule for '{}' has no [[category]]", r.category)));
            }
        }
        Ok(p)
    }

    pub fn load(path: &Path) -> Result<Self, VibeError> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    pub fn category(&self, name: &str) -> Option<&PackCategory> {
        self.categories.iter().find(|c| c.name == name)
    }

    /// Classify a file of folder `folder` with file stem `stem`.
    pub fn classify(&self, folder: &str, stem: &str) -> Option<PackTarget> {
        let stem = stem.to_lowercase();
        let rule = self.rules.iter().find(|r| {
            r.folder.eq_ignore_ascii_case(folder)
                && r.files.iter().any(|pat| {
                    let pat = pat.to_lowercase();
                    match pat.strip_suffix('*') {
                        Some(prefix) => stem.starts_with(prefix),
                        None => stem == pat,
                    }
                })
        })?;
        let cat = self.category(&rule.category)?;
        Some(PackTarget { category: cat.name.clone(), kind: rule.kind.unwrap_or(cat.kind) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PackFile {
        PackFile::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/packs.toml")).unwrap()
    }

    #[test]
    fn repo_packs_parse_and_classify() {
        let p = repo();
        let t = |f: &str, s: &str| p.classify(f, s).map(|t| (t.category, t.kind));
        assert_eq!(t("AuExtraNature3", "heron7"), Some(("waterbirds".into(), Kind::Event)));
        assert_eq!(t("auextranature3", "HERON7"), Some(("waterbirds".into(), Kind::Event)), "case-insensitive");
        assert_eq!(t("AuExtraNature4", "OceanFly01"), Some(("sea".into(), Kind::Bed)));
        assert_eq!(t("AuExtraNature5", "Marsh"), Some(("marsh".into(), Kind::Bed)));
        assert_eq!(t("AuExtraNature5", "Wolves"), Some(("night_animals".into(), Kind::Event)));
        assert_eq!(t("AuExtraNature5", "AraNobilis"), None, "unmapped stays a user sound");
        assert_eq!(t("AuExtraForest1", "01"), None);
        assert_eq!(t("SomethingElse", "heron1"), None, "rules are per folder");
    }

    #[test]
    fn every_pack_category_is_translated() {
        for c in repo().categories {
            let ru = crate::i18n::category(&c.name, crate::i18n::Lang::Ru);
            assert_ne!(ru, c.name.replace('_', " "), "{}", c.name);
        }
    }

    #[test]
    fn rule_without_category_is_rejected() {
        let t = r#"
[[rule]]
folder = "X"
files = ["a"]
category = "nope"
"#;
        assert!(PackFile::parse(t).is_err());
    }
}

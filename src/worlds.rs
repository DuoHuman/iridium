//! World catalog (Worlds screen): metadata, tags, sections and search.
//! spec://vibe#gui-redesign — Slint-free so it can be unit-tested.

use serde::Deserialize;
use vibe_engine::i18n::{self, Lang};
use vibe_engine::{Mode, Preset};

/// Where a world comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Builtin,
    User,
    Generated,
}

/// Editorial tags (filter chips). Not medical claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Nature,
    Focus,
    Rest,
    City,
    Space,
}

impl Tag {
    pub const ALL: [Tag; 5] = [Tag::Nature, Tag::Focus, Tag::Rest, Tag::City, Tag::Space];
    pub fn key(self) -> &'static str {
        match self {
            Tag::Nature => "nature",
            Tag::Focus => "focus",
            Tag::Rest => "rest",
            Tag::City => "city",
            Tag::Space => "space",
        }
    }
    pub fn from_key(k: &str) -> Option<Tag> {
        Tag::ALL.into_iter().find(|t| t.key() == k)
    }
}

/// One `[[world]]` of `assets/worlds.toml`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct WorldMeta {
    pub id: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// card art in covers/cards/<card>.jpg (also the scene when cover is unset)
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub collection_en: String,
    #[serde(default)]
    pub collection_ru: String,
    #[serde(default)]
    pub blurb_en: String,
    #[serde(default)]
    pub blurb_ru: String,
}

impl WorldMeta {
    pub fn collection(&self, lang: Lang) -> &str {
        if lang == Lang::Ru {
            &self.collection_ru
        } else {
            &self.collection_en
        }
    }
    pub fn blurb(&self, lang: Lang) -> &str {
        if lang == Lang::Ru {
            &self.blurb_ru
        } else {
            &self.blurb_en
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct WorldsFile {
    #[serde(default)]
    world: Vec<WorldMeta>,
}

pub fn parse_meta(text: &str) -> Result<Vec<WorldMeta>, String> {
    toml::from_str::<WorldsFile>(text).map(|f| f.world).map_err(|e| e.to_string())
}

#[cfg(test)]
pub fn load_meta(path: &std::path::Path) -> Vec<WorldMeta> {
    match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| parse_meta(&t)) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(%e, "worlds.toml not loaded; tags are derived");
            Vec::new()
        }
    }
}

const NATURE: &[&str] = &[
    "rain",
    "thunder",
    "wind",
    "blizzard",
    "fire",
    "fire_events",
    "water",
    "forest",
    "birds",
    "insects",
    "frogs",
    "night_animals",
    "countryside",
    "forest_birds",
    "small_animals",
    "waterbirds",
    "raptors",
    "sea",
    "lake",
    "marsh",
    "nightingales",
];
const CITY: &[&str] = &["city", "cafe"];

/// Tags for worlds without metadata (user / generated): from sounds and moods.
pub fn derive_tags(p: &Preset) -> Vec<Tag> {
    let active = |set: &[&str]| p.activity.iter().any(|(k, v)| *v > 0.05 && set.contains(&k.as_str()));
    let mood = |k: &str| p.moods.get(k).copied().unwrap_or(0.0);
    let mut t = Vec::new();
    if active(NATURE) {
        t.push(Tag::Nature);
    }
    if active(CITY) {
        t.push(Tag::City);
    }
    if p.mode == Mode::Synth || (!active(NATURE) && !active(CITY) && mood("ethereal") > 0.3) {
        t.push(Tag::Space);
    }
    if mood("calm") >= 0.5 && p.params.get("density").is_none_or(|d| *d < 0.4) {
        t.push(Tag::Focus);
    }
    if mood("night") + mood("calm") >= 0.6 {
        t.push(Tag::Rest);
    }
    t
}

/// Library sections (sidebar).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    All,
    Favorites,
    Mine,
    Recent,
    Generated,
}

impl Section {
    pub const ALL: [Section; 5] =
        [Section::All, Section::Favorites, Section::Mine, Section::Recent, Section::Generated];
}

/// A world as the catalog sees it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub origin: Origin,
    pub tags: Vec<Tag>,
    /// lowercase haystack: names (en+ru), collection, blurb, sound names
    pub haystack: String,
}

impl Entry {
    pub fn new(p: &Preset, origin: Origin, meta: Option<&WorldMeta>) -> Self {
        let tags = match meta {
            Some(m) if !m.tags.is_empty() => m.tags.iter().filter_map(|t| Tag::from_key(t)).collect(),
            _ => derive_tags(p),
        };
        let mut hay = vec![p.name_en.clone(), p.name_ru.clone()];
        if let Some(m) = meta {
            hay.extend([m.collection_en.clone(), m.collection_ru.clone(), m.blurb_en.clone(), m.blurb_ru.clone()]);
        }
        for (k, v) in &p.activity {
            if *v > 0.05 {
                hay.push(i18n::category(k, Lang::En));
                hay.push(i18n::category(k, Lang::Ru));
            }
        }
        Self { id: p.id.clone(), origin, tags, haystack: hay.join(" ").to_lowercase() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub section: Section,
    pub tag: Option<Tag>,
    pub query: String,
}

/// Indices into `entries` that pass the filter, in display order
/// (Recent: most recent first; otherwise catalog order).
pub fn apply(entries: &[Entry], f: &Filter, favorites: &[String], recents: &[String]) -> Vec<usize> {
    let words: Vec<String> = f.query.to_lowercase().split_whitespace().map(str::to_string).collect();
    let pass = |e: &Entry| {
        let section = match f.section {
            Section::All => e.origin != Origin::Generated,
            Section::Favorites => favorites.contains(&e.id),
            Section::Mine => e.origin == Origin::User,
            Section::Recent => recents.contains(&e.id),
            Section::Generated => e.origin == Origin::Generated,
        };
        section && f.tag.is_none_or(|t| e.tags.contains(&t)) && words.iter().all(|w| e.haystack.contains(w.as_str()))
    };
    let mut out: Vec<usize> = (0..entries.len()).filter(|i| pass(&entries[*i])).collect();
    if f.section == Section::Recent {
        out.sort_by_key(|i| recents.iter().position(|r| *r == entries[*i].id).unwrap_or(usize::MAX));
    }
    out
}

/// Name check for saving: non-empty, unique (case-insensitive) among `taken`
/// except the world being overwritten.
pub fn validate_name<'a>(name: &str, taken: impl IntoIterator<Item = &'a str>) -> Result<String, NameError> {
    let n = name.trim();
    if n.is_empty() {
        return Err(NameError::Empty);
    }
    if n.chars().count() > 60 {
        return Err(NameError::TooLong);
    }
    let low = n.to_lowercase();
    if taken.into_iter().any(|t| t.trim().to_lowercase() == low) {
        return Err(NameError::Taken);
    }
    Ok(n.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Taken,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(id: &str, en: &str, ru: &str, act: &[(&str, f32)], moods: &[(&str, f32)]) -> Preset {
        let mut t = format!("[[preset]]\nid = \"{id}\"\nname_en = \"{en}\"\nname_ru = \"{ru}\"\n");
        let kv = |v: &[(&str, f32)]| v.iter().map(|(k, x)| format!("{k} = {x}")).collect::<Vec<_>>().join(", ");
        t += &format!("activity = {{ {} }}\nmoods = {{ {} }}\n", kv(act), kv(moods));
        vibe_engine::PresetFile::parse(&t).unwrap().presets.remove(0)
    }

    fn entries() -> Vec<Entry> {
        let meta = parse_meta(
            "[[world]]\nid = \"taiga\"\ncover = \"valley\"\ntags = [\"nature\", \"focus\"]\ncollection_ru = \"Северные ландшафты\"\n",
        )
        .unwrap();
        vec![
            Entry::new(
                &preset("taiga", "Taiga", "Тайга", &[("forest", 0.6)], &[("calm", 0.5)]),
                Origin::Builtin,
                meta.first(),
            ),
            Entry::new(&preset("city", "City", "Город", &[("city", 0.6)], &[("night", 0.5)]), Origin::Builtin, None),
            Entry::new(&preset("user-1", "Mine", "Мой", &[("rain", 0.5)], &[("calm", 1.0)]), Origin::User, None),
            Entry::new(&preset("gen-1", "Gen", "Ген", &[], &[("ethereal", 1.0)]), Origin::Generated, None),
        ]
    }

    #[test]
    fn meta_tags_and_derived_tags() {
        let e = entries();
        assert_eq!(e[0].tags, vec![Tag::Nature, Tag::Focus], "from worlds.toml");
        assert!(e[1].tags.contains(&Tag::City));
        assert!(e[2].tags.contains(&Tag::Nature) && e[2].tags.contains(&Tag::Focus) && e[2].tags.contains(&Tag::Rest));
        assert_eq!(e[3].tags, vec![Tag::Space]);
    }

    #[test]
    fn sections_tags_and_search() {
        let e = entries();
        let ids = |f: &Filter, fav: &[String], rec: &[String]| {
            apply(&e, f, fav, rec).into_iter().map(|i| e[i].id.clone()).collect::<Vec<_>>()
        };
        let all = Filter::default();
        assert_eq!(ids(&all, &[], &[]), ["taiga", "city", "user-1"], "generated only in its own section");
        let gen = Filter { section: Section::Generated, ..Default::default() };
        assert_eq!(ids(&gen, &[], &[]), ["gen-1"]);
        let mine = Filter { section: Section::Mine, ..Default::default() };
        assert_eq!(ids(&mine, &[], &[]), ["user-1"]);
        let fav = Filter { section: Section::Favorites, ..Default::default() };
        assert_eq!(ids(&fav, &["city".into()], &[]), ["city"]);
        let rec = Filter { section: Section::Recent, ..Default::default() };
        assert_eq!(ids(&rec, &[], &["user-1".into(), "taiga".into()]), ["user-1", "taiga"], "recent order");
        let city = Filter { tag: Some(Tag::City), ..Default::default() };
        assert_eq!(ids(&city, &[], &[]), ["city"]);
        // search: Cyrillic, case-insensitive, collection and sound names
        let q = |s: &str| Filter { query: s.into(), ..Default::default() };
        assert_eq!(ids(&q("ТАЙ"), &[], &[]), ["taiga"]);
        assert_eq!(ids(&q("северные"), &[], &[]), ["taiga"]);
        assert_eq!(ids(&q("дождь"), &[], &[]), ["user-1"]);
        assert!(ids(&q("nothing-matches"), &[], &[]).is_empty());
    }

    #[test]
    fn name_validation() {
        let taken = ["Тайга", "My world"];
        assert_eq!(validate_name("  Тайга 2 ", taken), Ok("Тайга 2".into()));
        assert_eq!(validate_name("   ", taken), Err(NameError::Empty));
        assert_eq!(validate_name("тайга", taken), Err(NameError::Taken), "case-insensitive, Cyrillic");
        assert_eq!(validate_name(&"x".repeat(61), taken), Err(NameError::TooLong));
    }

    #[test]
    fn repo_worlds_toml_covers_builtin_presets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let meta = load_meta(&root.join("worlds.toml"));
        let presets = vibe_engine::PresetFile::load(&root.join("presets.toml")).unwrap().presets;
        for p in &presets {
            let m = meta.iter().find(|m| m.id == p.id);
            assert!(m.is_some(), "worlds.toml misses {}", p.id);
            let m = m.unwrap();
            assert!(!m.collection_ru.is_empty() && !m.blurb_ru.is_empty() && !m.blurb_en.is_empty(), "{}", p.id);
            for t in &m.tags {
                assert!(Tag::from_key(t).is_some(), "{}: bad tag {t}", p.id);
            }
            if let Some(c) = &m.cover {
                assert!(root.join("covers").join(format!("{c}.jpg")).exists(), "{c}.jpg");
                assert!(root.join("covers").join(format!("{c}_card.jpg")).exists(), "{c}_card.jpg");
        }
        if let Some(c) = &m.card {
            assert!(root.join("covers").join("cards").join(format!("{c}.jpg")).exists(), "cards/{c}.jpg");
            }
        }
    }
}

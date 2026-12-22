//! Ambient presets: the synth layer chosen independently of the nature-sound
//! world. spec://vibe#ambients
//!
//! A world keeps its nature sounds (activity, distances, time of day); an
//! ambient replaces only the synth character (moods, params, animate).

use serde::Deserialize;
use std::collections::BTreeMap;
use vibe_engine::i18n::Lang;
use vibe_engine::{Mode, Preset};

/// Shipped inside the binary: a handful of synth settings, nothing worth hiding.
const BUILTIN: &str = include_str!("../assets/ambients.toml");

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Ambient {
    pub id: String,
    pub name_en: String,
    pub name_ru: String,
    #[serde(default)]
    pub blurb_en: String,
    #[serde(default)]
    pub blurb_ru: String,
    pub moods: BTreeMap<String, f32>,
    #[serde(default)]
    pub params: BTreeMap<String, f32>,
    #[serde(default)]
    pub animate: Option<[f32; 2]>,
    /// card art in covers/cards/<cover>.jpg
    #[serde(default)]
    pub cover: Option<String>,
    /// full-size scene covers/<scene>.jpg shown while only this ambient plays
    #[serde(default)]
    pub scene: Option<String>,
}

#[derive(Deserialize)]
struct AmbientFile {
    #[serde(rename = "ambient", default)]
    ambients: Vec<Ambient>,
}

/// Parse an ambients file.
pub fn parse(text: &str) -> Result<Vec<Ambient>, toml::de::Error> {
    toml::from_str::<AmbientFile>(text).map(|f| f.ambients)
}

/// The built-in ambient presets (empty, with an error logged, if the file is broken).
pub fn builtin() -> Vec<Ambient> {
    parse(BUILTIN).unwrap_or_else(|e| {
        tracing::error!(%e, "ambients.toml");
        Vec::new()
    })
}

/// Card / cover key of an ambient: never collides with a world id.
pub fn cover_key(id: &str) -> String {
    format!("ambient:{id}")
}

impl Ambient {
    pub fn name(&self, lang: Lang) -> &str {
        match lang {
            Lang::Ru if !self.name_ru.is_empty() => &self.name_ru,
            _ => &self.name_en,
        }
    }

    pub fn blurb(&self, lang: Lang) -> &str {
        match lang {
            Lang::Ru if !self.blurb_ru.is_empty() => &self.blurb_ru,
            _ => &self.blurb_en,
        }
    }

    /// Put this ambient over a world: its synth layer replaces the world's,
    /// the nature layer is untouched. A sounds-only world becomes "ambient +
    /// sounds" so the chosen ambient is actually heard.
    pub fn overlay(&self, p: &mut Preset) {
        p.moods = self.moods.clone();
        p.params = self.params.clone();
        if self.animate.is_some() {
            p.animate = self.animate;
        }
        if p.mode == Mode::Samples {
            p.mode = Mode::Full;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_engine::{builtin_moods, PresetFile};

    #[test]
    fn builtin_ambients_parse_with_known_moods() {
        let list = builtin();
        assert!(list.len() >= 8, "{} ambients", list.len());
        let moods: Vec<&str> = builtin_moods().iter().map(|m| m.key).collect();
        let mut ids = std::collections::HashSet::new();
        for a in &list {
            assert!(ids.insert(a.id.clone()), "duplicate id {}", a.id);
            assert!(!a.name_en.is_empty() && !a.name_ru.is_empty(), "{}", a.id);
            assert!(!a.moods.is_empty(), "{} has no moods", a.id);
            for k in a.moods.keys() {
                assert!(moods.contains(&k.as_str()), "{}: unknown mood {k}", a.id);
            }
        }
    }

    #[test]
    fn overlay_replaces_only_the_synth_layer() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/presets.toml")).unwrap();
        let file = PresetFile::parse(&text).unwrap();
        let world = file.presets.iter().find(|p| p.id == "forest_morning").unwrap();
        let amb = builtin().into_iter().find(|a| a.id == "dark_drone").unwrap();
        let mut p = world.clone();
        amb.overlay(&mut p);
        assert_eq!(p.moods, amb.moods);
        assert_eq!(p.params, amb.params);
        assert_eq!(p.animate, amb.animate);
        // nature layer kept
        assert_eq!(p.activity, world.activity);
        assert_eq!(p.distance, world.distance);
        assert_eq!(p.time_of_day, world.time_of_day);
        assert_eq!(p.mode, world.mode);
    }

    #[test]
    fn sounds_only_world_gets_the_ambient_audible() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/presets.toml")).unwrap();
        let file = PresetFile::parse(&text).unwrap();
        let mut p: Preset = file.presets[0].clone();
        p.mode = Mode::Samples;
        let amb = builtin().into_iter().next().unwrap();
        amb.overlay(&mut p);
        assert_eq!(p.mode, Mode::Full);
    }
}

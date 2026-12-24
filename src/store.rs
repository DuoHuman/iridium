//! Asset discovery + user data (settings, user presets, last session).
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use vibe_engine::{Preset, PresetFile, VibeError};

/// Finds `assets/` next to the exe, in the cwd, or in the source tree (dev).
pub fn assets_dir() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets"));
            // macOS bundle: Contents/MacOS/ → Contents/Resources/assets
            #[cfg(target_os = "macos")]
            candidates.push(dir.join("../Resources/assets"));
            // target/{debug,release}/ → crate root
            if let Some(root) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(root.join("assets"));
            }
        }
    }
    candidates.push(PathBuf::from("assets"));
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets"));
    candidates
        .iter()
        .find(|p| p.join("primitives.toml").exists() || p.join("core.irdpak").exists())
        .cloned()
        .unwrap_or_else(|| PathBuf::from("assets"))
}

/// User data dir. `IRIDIUM_DATA_DIR` overrides it (tests, screenshots, benchmarks)
/// so a test instance never touches the user's settings.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("IRIDIUM_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    directories::ProjectDirs::from("com", "duohum", "dh-vibe")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("dh-vibe-data"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default = "default_master")]
    pub master: f32,
    #[serde(default = "one")]
    pub synth_level: f32,
    #[serde(default = "one")]
    pub samples_level: f32,
    #[serde(default = "default_morph")]
    pub morph_sec: f32,
    #[serde(default)]
    pub auto_on: bool,
    #[serde(default = "default_auto_min")]
    pub auto_min: f32,
    #[serde(default)]
    pub viz_style: Option<String>,
    #[serde(default = "yes")]
    pub close_to_tray: bool,
    /// None = follow the preset's mode; Some = forced ("full"|"samples"|"synth")
    #[serde(default)]
    pub mode_lock: Option<String>,
    /// id of the preset selected when the app was closed (label on restart)
    #[serde(default)]
    pub last_preset_id: Option<String>,
    /// None = follow the system default output device
    #[serde(default)]
    pub audio_device: Option<String>,
    /// time of day from the real clock (sunrise/sunset); on by default (owner request 2026-11-28)
    #[serde(default = "yes")]
    pub tod_auto: bool,
    /// settings schema revision for one-time migrations
    #[serde(default)]
    pub settings_rev: u32,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub sun_shift_min: f64,
    #[serde(default)]
    pub start_on: bool,
    #[serde(default = "default_start")]
    pub start_time: String,
    #[serde(default)]
    pub stop_on: bool,
    #[serde(default = "default_stop")]
    pub stop_time: String,
    #[serde(default)]
    pub stop_action: Option<String>,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default = "yes")]
    pub autostart_play: bool,
    /// folders with the user's own sounds (each sub-folder = one sound)
    #[serde(default = "default_user_dirs")]
    pub user_sound_dirs: Vec<String>,
    /// favourite world ids (Worlds → Favourites)
    #[serde(default)]
    pub favorites: Vec<String>,
    /// recently played world ids, newest first (≤ RECENTS_MAX)
    #[serde(default)]
    pub recents: Vec<String>,
    /// scene frame rate: 30 | 15 | 8 (eco)
    #[serde(default = "default_fps")]
    pub viz_fps: u32,
    /// calm scene: no camera drift, no particles, no event glows
    #[serde(default)]
    pub reduced_motion: bool,
    /// Immersion scene animated (true) or a still image of the world (false)
    #[serde(default = "yes")]
    pub scene_animation: bool,
    /// ambient preset laid over every world (None = the world's own). spec://vibe#ambients
    #[serde(default)]
    pub ambient_id: Option<String>,
    /// the "ambient only" mode lock was set by picking an ambient (a world click undoes it)
    #[serde(default)]
    pub ambient_mode: bool,
    /// ask "world + ambient or world only" when a world is picked (spec://vibe#ambients)
    #[serde(default = "yes")]
    pub ask_world_ambient: bool,
    /// the first-run tour was seen (spec://vibe#onboarding)
    #[serde(default)]
    pub onboarding_done: bool,
    /// the answer used when not asking: true = world + ambient
    #[serde(default = "yes")]
    pub world_with_ambient: bool,
    /// compact player stays above other windows
    #[serde(default = "yes")]
    pub mini_on_top: bool,
    /// restore the last session (world + its edits) on start
    #[serde(default = "yes")]
    pub restore_session: bool,
    /// remote resource manifest URL (empty = not configured). spec://vibe#resource-updates
    #[serde(default)]
    pub resource_url: String,
    /// check for resource updates on start (check only, never auto-download)
    #[serde(default)]
    pub resource_auto_check: bool,
    /// keep decoded user sounds in a machine-bound cache (data dir only)
    #[serde(default)]
    pub user_cache: bool,
    /// total seconds of playback over all runs (paces the DuoHuman banner)
    #[serde(default)]
    pub listened_sec: f64,
    /// the banner may appear once `listened_sec` reaches this
    #[serde(default = "promo_first")]
    pub promo_due_sec: f64,
}

fn promo_first() -> f64 {
    crate::app::PROMO_FIRST_LISTEN_SEC
}

pub const RECENTS_MAX: usize = 12;

fn default_fps() -> u32 {
    30
}

impl Settings {
    /// Move `id` to the front of the recents list.
    pub fn touch_recent(&mut self, id: &str) {
        self.recents.retain(|r| r != id);
        self.recents.insert(0, id.to_string());
        self.recents.truncate(RECENTS_MAX);
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|f| f == id)
    }

    pub fn toggle_favorite(&mut self, id: &str) {
        if self.is_favorite(id) {
            self.favorites.retain(|f| f != id);
        } else {
            self.favorites.push(id.to_string());
        }
    }

    /// Rename an id everywhere it is referenced (world renamed/replaced).
    pub fn forget(&mut self, id: &str) {
        self.favorites.retain(|f| f != id);
        self.recents.retain(|f| f != id);
    }
}

pub fn default_user_sound_dir() -> PathBuf {
    data_dir().join("custom_sounds")
}

fn default_user_dirs() -> Vec<String> {
    vec![default_user_sound_dir().display().to_string()]
}

fn default_start() -> String {
    "08:00".into()
}
fn default_stop() -> String {
    "01:00".into()
}

/// Current settings schema revision. 2: time of day follows the clock by default.
pub const SETTINGS_REV: u32 = 2;

/// One-time upgrades of settings saved by older versions.
pub fn migrate(mut s: Settings) -> Settings {
    if s.settings_rev < 2 {
        s.tod_auto = true;
    }
    s.settings_rev = SETTINGS_REV;
    s
}

fn yes() -> bool {
    true
}

fn default_master() -> f32 {
    0.5
}
fn one() -> f32 {
    1.0
}
fn default_morph() -> f32 {
    15.0
}
fn default_auto_min() -> f32 {
    5.0
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: None,
            master: default_master(),
            synth_level: 1.0,
            samples_level: 1.0,
            morph_sec: default_morph(),
            auto_on: false,
            auto_min: default_auto_min(),
            viz_style: None,
            close_to_tray: true,
            mode_lock: None,
            last_preset_id: None,
            audio_device: None,
            tod_auto: true,
            settings_rev: SETTINGS_REV,
            lat: None,
            lon: None,
            sun_shift_min: 0.0,
            start_on: false,
            start_time: default_start(),
            stop_on: false,
            stop_time: default_stop(),
            stop_action: None,
            autostart: false,
            autostart_play: true,
            user_sound_dirs: default_user_dirs(),
            favorites: Vec::new(),
            recents: Vec::new(),
            viz_fps: default_fps(),
            reduced_motion: false,
            scene_animation: true,
            ambient_id: None,
            ambient_mode: false,
            ask_world_ambient: true,
            onboarding_done: false,
            world_with_ambient: true,
            mini_on_top: true,
            restore_session: true,
            resource_url: String::new(),
            resource_auto_check: false,
            user_cache: false,
            listened_sec: 0.0,
            promo_due_sec: promo_first(),
        }
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn load_settings(&self) -> Settings {
        let s: Settings = std::fs::read_to_string(self.path("settings.toml"))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        migrate(s)
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), VibeError> {
        std::fs::create_dir_all(&self.dir)?;
        let text = toml::to_string_pretty(s).map_err(|e| VibeError::Manifest(e.to_string()))?;
        std::fs::write(self.path("settings.toml"), text)?;
        Ok(())
    }

    pub fn load_presets(&self, name: &str) -> Vec<Preset> {
        load_or_empty(&self.path(name))
    }

    /// Atomic: written to `<name>.tmp`, then renamed over the old file, so a
    /// failed write never destroys existing presets.
    pub fn save_presets(&self, name: &str, presets: &[Preset]) -> Result<(), VibeError> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.path(&format!("{name}.tmp"));
        PresetFile { presets: presets.to_vec() }.save(&tmp)?;
        std::fs::rename(&tmp, self.path(name))?;
        Ok(())
    }
}

pub fn load_or_empty(path: &Path) -> Vec<Preset> {
    match PresetFile::load(path) {
        Ok(f) => f.presets,
        Err(e) => {
            if path.exists() {
                tracing::warn!(path = %path.display(), %e, "presets not loaded");
            }
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("iridium_store_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn clock_time_of_day_is_switched_on_once() {
        // an old file that saved it off: migrated on, once
        let old: Settings = toml::from_str("tod_auto = false").unwrap();
        let s = migrate(old);
        assert!(s.tod_auto);
        assert_eq!(s.settings_rev, SETTINGS_REV);
        // after the migration the user's choice is kept
        let mut off = s.clone();
        off.tod_auto = false;
        let again: Settings = toml::from_str(&toml::to_string(&off).unwrap()).unwrap();
        assert!(!migrate(again).tod_auto);
        assert!(Settings::default().tod_auto);
    }

    #[test]
    fn old_settings_files_still_load() {
        // a settings file from before the redesign: new fields take defaults
        let s: Settings = toml::from_str(
            "master = 0.7
lang = \"ru\"
",
        )
        .unwrap();
        assert_eq!(s.master, 0.7);
        assert_eq!(s.viz_fps, 30);
        assert!(s.restore_session && s.mini_on_top && s.favorites.is_empty());
        // resource fields added later (spec://vibe#resource-updates) default to off/empty
        assert!(s.resource_url.is_empty() && !s.resource_auto_check && !s.user_cache);
        let back: Settings = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.resource_url, "");
    }

    #[test]
    fn recents_and_favorites() {
        let mut s = Settings::default();
        for i in 0..20 {
            s.touch_recent(&format!("w{i}"));
        }
        s.touch_recent("w5");
        assert_eq!(s.recents.len(), RECENTS_MAX);
        assert_eq!(s.recents[0], "w5");
        assert_eq!(s.recents.iter().filter(|r| *r == "w5").count(), 1);
        s.toggle_favorite("a");
        assert!(s.is_favorite("a"));
        s.toggle_favorite("a");
        assert!(!s.is_favorite("a"));
    }

    #[test]
    fn preset_roundtrip_unicode_and_atomic_save() {
        let st = tmp_store("rt");
        let p: Vec<Preset> = vibe_engine::PresetFile::parse(
            "[[preset]]
id = \"user-1\"
name_en = \"Тайга «копия» ✓\"
name_ru = \"Тайга «копия» ✓\"
moods = { calm = 0.5 }
",
        )
        .unwrap()
        .presets;
        st.save_presets("user_presets.toml", &p).unwrap();
        let back = st.load_presets("user_presets.toml");
        assert_eq!(back[0].name_ru, "Тайга «копия» ✓");
        assert!(!st.path("user_presets.toml.tmp").exists(), "temp file renamed away");
        // malformed file → empty list, no panic
        std::fs::write(
            st.path("broken.toml"),
            "[[preset]
id=",
        )
        .unwrap();
        assert!(st.load_presets("broken.toml").is_empty());
        let _ = std::fs::remove_dir_all(&st.dir);
    }
}

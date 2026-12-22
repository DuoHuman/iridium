//! Primitive manifest (assets/primitives.toml) + loaded sample library.
//! spec://vibe#primitives

use crate::error::VibeError;
use crate::packs::PackFile;
use crate::respack::ResPack;
use crate::samples::{self, Normalize, SampleBuf};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::{info, warn};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bed,
    Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeOfDay {
    Any,
    Dawn,
    Day,
    Dusk,
    Night,
}

impl TimeOfDay {
    pub const CYCLE: [TimeOfDay; 4] = [TimeOfDay::Dawn, TimeOfDay::Day, TimeOfDay::Dusk, TimeOfDay::Night];

    pub fn key(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Dawn => "dawn",
            Self::Day => "day",
            Self::Dusk => "dusk",
            Self::Night => "night",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        match s {
            "dawn" => Some(Self::Dawn),
            "day" => Some(Self::Day),
            "dusk" => Some(Self::Dusk),
            "night" => Some(Self::Night),
            _ => None,
        }
    }
    fn bit(self) -> u8 {
        match self {
            Self::Any => 0b1111,
            Self::Dawn => 0b0001,
            Self::Day => 0b0010,
            Self::Dusk => 0b0100,
            Self::Night => 0b1000,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ManifestPrimitive {
    pub id: String,
    pub category: String,
    pub kind: Kind,
    pub prompt: String,
    pub duration_s: f32,
    #[serde(default = "one")]
    pub variants: u8,
    #[serde(default)]
    pub base_rate_per_min: f32,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub excludes: Vec<String>,
    #[serde(default = "any_time")]
    pub time_of_day: Vec<TimeOfDay>,
}

fn one() -> u8 {
    1
}
fn any_time() -> Vec<TimeOfDay> {
    vec![TimeOfDay::Any]
}

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    #[serde(rename = "primitive", default)]
    pub primitives: Vec<ManifestPrimitive>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, VibeError> {
        let m: Manifest = toml::from_str(text).map_err(|e| VibeError::Manifest(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    pub fn load(path: &Path) -> Result<Self, VibeError> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    /// Every `requires`/`excludes` must name an existing category; ids unique.
    pub fn validate(&self) -> Result<(), VibeError> {
        let cats: Vec<&str> = self.primitives.iter().map(|p| p.category.as_str()).collect();
        let mut ids = std::collections::HashSet::new();
        for p in &self.primitives {
            if !ids.insert(p.id.as_str()) {
                return Err(VibeError::Manifest(format!("duplicate id '{}'", p.id)));
            }
            for r in p.requires.iter().chain(p.excludes.iter()) {
                if !cats.contains(&r.as_str()) {
                    return Err(VibeError::Manifest(format!("'{}' refers to unknown category '{r}'", p.id)));
                }
            }
            if p.kind == Kind::Event && p.base_rate_per_min <= 0.0 {
                return Err(VibeError::Manifest(format!("event '{}' needs base_rate_per_min > 0", p.id)));
            }
        }
        Ok(())
    }
}

/// A primitive with its decoded variants; categories are indices into [`Library::categories`].
#[derive(Clone, Debug)]
pub struct Primitive {
    pub id: String,
    pub category: usize,
    pub kind: Kind,
    pub base_rate_per_min: f32,
    pub requires: Vec<usize>,
    pub excludes: Vec<usize>,
    tod_mask: u8,
    pub variants: Vec<SampleBuf>,
}

impl Primitive {
    pub fn allowed_at(&self, tod: TimeOfDay) -> bool {
        self.tod_mask & tod.bit() != 0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Library {
    pub categories: Vec<String>,
    /// Only primitives that have at least one decoded variant.
    pub primitives: Vec<Primitive>,
}

pub const BED_NORM: Normalize = Normalize::Rms { target_db: -24.0, peak_ceiling_db: -3.0, peak_headroom_db: 12.0 };
pub const EVENT_NORM: Normalize = Normalize::Peak { target_db: -6.0 };
/// Beds lose this much at each end (generator fade-in/out, codec edges).
pub const BED_TRIM_S: f32 = 0.25;

// ───────────── user sound folders (spec://vibe#user-sounds) ─────────────

/// Category names of user sounds start with this prefix.
pub const USER_PREFIX: &str = "user:";
/// Files at least this long become looping beds, shorter ones random events.
pub const USER_BED_MIN_S: f32 = 20.0;
/// Memory caps per file (seconds actually decoded).
pub const USER_BED_MAX_S: f32 = 60.0;
pub const USER_EVENT_MAX_S: f32 = 30.0;
/// Nominal event rate per minute for user categories (activity 0.5).
pub const USER_EVENT_RATE: f32 = 1.5;
const AUDIO_EXT: [&str; 6] = ["mp3", "wav", "ogg", "flac", "oga", "wave"];

fn is_audio(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

fn collect_audio(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_audio(&p, out);
        } else if is_audio(&p) {
            out.push(p);
        }
    }
}

/// Group audio files: every sub-folder of a root is a category (files nested
/// deeper belong to it too); loose files in a root form a category named
/// after the root. Same names from several roots merge. Deterministic order.
pub fn scan_user_dirs(roots: &[PathBuf]) -> Vec<(String, Vec<PathBuf>)> {
    let mut groups: std::collections::BTreeMap<String, Vec<PathBuf>> = Default::default();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        let root_name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "sounds".into());
        for p in entries {
            if p.is_dir() {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let mut files = Vec::new();
                collect_audio(&p, &mut files);
                if !files.is_empty() {
                    groups.entry(name).or_default().extend(files);
                }
            } else if is_audio(&p) {
                groups.entry(root_name.clone()).or_default().push(p);
            }
        }
    }
    groups.into_iter().collect()
}

/// Cheap change detector for the user folders (paths, sizes, mtimes).
pub fn user_dirs_signature(roots: &[PathBuf]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (name, files) in scan_user_dirs(roots) {
        name.hash(&mut h);
        for f in files {
            f.hash(&mut h);
            if let Ok(m) = std::fs::metadata(&f) {
                m.len().hash(&mut h);
                if let Ok(t) = m.modified() {
                    t.hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

/// Where the bytes of a sound file live: a loose file or a resource-pack entry.
/// spec://vibe#resource-packs
#[derive(Clone, Debug)]
pub enum AudioSource {
    File(PathBuf),
    Packed { pack: Arc<ResPack>, index: usize },
}

impl AudioSource {
    fn name(&self) -> &str {
        match self {
            Self::File(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            Self::Packed { pack, index } => {
                pack.entries.get(*index).map(|e| e.path.rsplit('/').next().unwrap_or(&e.path)).unwrap_or("")
            }
        }
    }

    /// File name without extension (what packs.toml rules match).
    pub fn stem(&self) -> String {
        match self {
            Self::File(p) => p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            Self::Packed { .. } => {
                let n = self.name();
                n.rsplit_once('.').map_or(n, |(a, _)| a).to_string()
            }
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::File(p) => p.display().to_string(),
            Self::Packed { pack, index } => {
                format!("{}:{}", pack.id, pack.entries.get(*index).map(|e| e.path.as_str()).unwrap_or("?"))
            }
        }
    }

    /// Decode at most `max_secs` into interleaved stereo f32.
    pub fn decode_max(&self, max_secs: f32) -> Result<(Vec<f32>, f32), VibeError> {
        match self {
            Self::File(p) => samples::decode_file_max(p, max_secs),
            Self::Packed { pack, index } => {
                let label = self.label();
                let bytes =
                    pack.read(*index).map_err(|e| VibeError::Decode { path: label.clone(), msg: e.to_string() })?;
                let ext = self.name().rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
                samples::decode_bytes_max(bytes, ext.as_deref(), &label, max_secs)
            }
        }
    }
}

/// Where manifest primitives' files are looked up: resource packs first
/// (in priority order), then loose files. spec://vibe#resource-packs
#[derive(Clone, Debug, Default)]
pub struct SoundLookup {
    pub packs: Vec<Arc<ResPack>>,
    pub loose: Option<PathBuf>,
}

pub const PRIMITIVE_EXT: [&str; 4] = ["mp3", "wav", "ogg", "flac"];

impl SoundLookup {
    pub fn loose(dir: &Path) -> Self {
        Self { packs: Vec::new(), loose: Some(dir.to_path_buf()) }
    }

    /// `<id>_<n>.<ext>` from the first pack / the loose dir that has it.
    pub fn find(&self, id: &str, n: u8) -> Option<AudioSource> {
        for pack in &self.packs {
            for ext in PRIMITIVE_EXT {
                if let Some(index) = pack.find(&format!("{id}_{n}.{ext}")) {
                    return Some(AudioSource::Packed { pack: pack.clone(), index });
                }
            }
        }
        let dir = self.loose.as_ref()?;
        PRIMITIVE_EXT.iter().map(|ext| dir.join(format!("{id}_{n}.{ext}"))).find(|f| f.exists()).map(AudioSource::File)
    }
}

enum Decoded {
    Bed(SampleBuf),
    Event(SampleBuf),
}

/// Decode as `kind` (or by length when `None`): beds stereo ≤ 60 s, events mono ≤ 30 s.
fn decode_user_file(src: &AudioSource, kind: Option<Kind>) -> Option<Decoded> {
    let (mut data, sr) = match src.decode_max(USER_BED_MAX_S) {
        Ok(v) => v,
        Err(e) => {
            warn!(%e, "skipping user sound");
            return None;
        }
    };
    let secs = data.len() as f32 / 2.0 / sr;
    let as_bed = match kind {
        Some(k) => k == Kind::Bed,
        None => secs >= USER_BED_MIN_S,
    };
    if as_bed {
        samples::trim_edges(&mut data, sr, BED_TRIM_S);
        let db = samples::normalize(&mut data, BED_NORM);
        let mut b = SampleBuf::from_interleaved(data, sr);
        b.norm_db = db;
        Some(Decoded::Bed(b))
    } else {
        data.truncate((USER_EVENT_MAX_S * sr) as usize * 2);
        let db = samples::normalize(&mut data, EVENT_NORM);
        let mut b = SampleBuf::from_interleaved_to_mono(data, sr);
        b.norm_db = db;
        Some(Decoded::Event(b))
    }
}

/// Where a decoded file goes.
#[derive(Clone, Debug)]
enum Dest {
    /// index of a residual user group (`★` category)
    User(usize),
    /// recognised pack file → iridium category
    Pack(String),
}

/// Decoded sounds of one destination category (user `★` folder or an
/// iridium category fed by a sound pack). Serializable into the local cache.
#[derive(Clone, Debug)]
pub struct Bucket {
    /// `user:<folder>` or the iridium category name
    pub key: String,
    pub is_pack: bool,
    pub beds: Vec<SampleBuf>,
    pub events: Vec<SampleBuf>,
}

/// Everything that changes how user files are decoded (part of the cache key).
pub fn decode_fingerprint() -> String {
    format!("{BED_NORM:?}|{EVENT_NORM:?}|{BED_TRIM_S}|{USER_BED_MIN_S}|{USER_BED_MAX_S}|{USER_EVENT_MAX_S}|{USER_EVENT_RATE}")
}

/// Route every file (packs.toml → iridium category, else `user:<folder>`)
/// and decode in parallel (≤ 8 threads). Deterministic bucket order.
pub fn decode_buckets(groups: &[(String, Vec<AudioSource>)], packs: Option<&PackFile>) -> Vec<Bucket> {
    // 1) route every file
    let mut items: Vec<(Dest, Option<Kind>, &AudioSource)> = Vec::new();
    for (gi, (folder, files)) in groups.iter().enumerate() {
        for f in files {
            match packs.and_then(|p| p.classify(folder, &f.stem())) {
                Some(t) => items.push((Dest::Pack(t.category), Some(t.kind), f)),
                None => items.push((Dest::User(gi), None, f)),
            }
        }
    }
    // 2) decode in parallel, keep order
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    let chunk = items.len().div_ceil(threads).max(1);
    let mut decoded: Vec<(usize, Decoded)> = Vec::new();
    std::thread::scope(|sc| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .enumerate()
            .map(|(ci, part)| {
                sc.spawn(move || {
                    part.iter()
                        .enumerate()
                        .filter_map(|(k, (_, kind, f))| decode_user_file(f, *kind).map(|d| (ci * chunk + k, d)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            if let Ok(v) = h.join() {
                decoded.extend(v);
            }
        }
    });
    decoded.sort_by_key(|(i, _)| *i);

    // 3) bucket by destination, first-seen order
    let mut buckets: Vec<Bucket> = Vec::new();
    for (i, d) in decoded {
        let (key, is_pack) = match &items[i].0 {
            Dest::User(gi) => (format!("{USER_PREFIX}{}", groups[*gi].0), false),
            Dest::Pack(cat) => (cat.clone(), true),
        };
        let pos = match buckets.iter().position(|b| b.key == key) {
            Some(p) => p,
            None => {
                buckets.push(Bucket { key, is_pack, beds: Vec::new(), events: Vec::new() });
                buckets.len() - 1
            }
        };
        match d {
            Decoded::Bed(b) => buckets[pos].beds.push(b),
            Decoded::Event(b) => buckets[pos].events.push(b),
        }
    }
    buckets
}

/// Result of [`Library::add_user_sounds`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UserLoadStats {
    /// `★` categories (unrecognised folders)
    pub categories: usize,
    pub files: usize,
    pub bytes: usize,
    /// files merged into iridium categories via packs.toml
    pub pack_files: usize,
}

impl Library {
    /// Build from manifest; looks for `<id>_<n>.{mp3,wav,ogg,flac}` in `sounds_dir`.
    /// Missing files are skipped (logged), decode errors are logged, not fatal.
    pub fn load(manifest: &Manifest, sounds_dir: &Path) -> Self {
        Self::load_from(manifest, &SoundLookup::loose(sounds_dir))
    }

    /// Like [`Library::load`], files found via `lookup` (packs, then loose).
    pub fn load_from(manifest: &Manifest, lookup: &SoundLookup) -> Self {
        let mut categories: Vec<String> = Vec::new();
        for p in &manifest.primitives {
            if !categories.contains(&p.category) {
                categories.push(p.category.clone());
            }
        }
        let cat = |name: &str| categories.iter().position(|c| c == name);
        let mut primitives = Vec::new();
        for p in &manifest.primitives {
            let norm = if p.kind == Kind::Bed { BED_NORM } else { EVENT_NORM };
            let mut variants = Vec::new();
            for n in 1..=p.variants.max(1) {
                let Some(src) = lookup.find(&p.id, n) else {
                    continue;
                };
                let (trim, mono) = if p.kind == Kind::Bed { (BED_TRIM_S, false) } else { (0.0, true) };
                // events are positioned by the engine's panner → mono halves memory
                match src.decode_max(f32::INFINITY).map(|(d, sr)| samples::prepare(d, sr, norm, trim, mono)) {
                    Ok(b) => {
                        info!(id = %p.id, variant = n, secs = b.duration_s(), norm_db = b.norm_db, "loaded");
                        variants.push(b);
                    }
                    Err(e) => warn!(%e, "skipping sample"),
                }
            }
            if variants.is_empty() {
                continue;
            }
            primitives.push(Primitive {
                id: p.id.clone(),
                category: cat(&p.category).unwrap_or(0),
                kind: p.kind,
                base_rate_per_min: p.base_rate_per_min,
                requires: p.requires.iter().filter_map(|r| cat(r)).collect(),
                excludes: p.excludes.iter().filter_map(|r| cat(r)).collect(),
                tod_mask: p.time_of_day.iter().fold(0, |m, t| m | t.bit()),
                variants,
            });
        }
        Self { categories, primitives }
    }

    /// Decode user folders (in parallel). Files recognised by `packs`
    /// (e.g. AuExtra) are merged into iridium categories (existing or new);
    /// everything else becomes a `user:<folder>` category: long files → one
    /// looping bed primitive, short → one event primitive.
    pub fn add_user_sounds(&mut self, groups: &[(String, Vec<PathBuf>)]) -> UserLoadStats {
        self.add_user_sounds_with(groups, None)
    }

    pub fn add_user_sounds_with(
        &mut self,
        groups: &[(String, Vec<PathBuf>)],
        packs: Option<&PackFile>,
    ) -> UserLoadStats {
        let groups: Vec<(String, Vec<AudioSource>)> = groups
            .iter()
            .map(|(name, files)| (name.clone(), files.iter().cloned().map(AudioSource::File).collect()))
            .collect();
        let buckets = decode_buckets(&groups, packs);
        self.add_buckets(buckets, packs)
    }

    /// Register decoded buckets (fresh or from the local cache) as primitives.
    pub fn add_buckets(&mut self, buckets: Vec<Bucket>, packs: Option<&PackFile>) -> UserLoadStats {
        let mut stats = UserLoadStats::default();
        for Bucket { key, is_pack, beds, events } in buckets {
            stats.files += beds.len() + events.len();
            stats.bytes += beds.iter().chain(events.iter()).map(|b| b.memory_bytes()).sum::<usize>();
            let (tod, rate) = if is_pack {
                stats.pack_files += beds.len() + events.len();
                let c = packs.and_then(|p| p.category(&key));
                (
                    c.map(|c| c.time_of_day.clone()).unwrap_or_else(|| vec![TimeOfDay::Any]),
                    c.map(|c| c.base_rate_per_min).filter(|r| *r > 0.0).unwrap_or(USER_EVENT_RATE),
                )
            } else {
                stats.categories += 1;
                (vec![TimeOfDay::Any], USER_EVENT_RATE)
            };
            let id = if is_pack { format!("pack:{key}") } else { key.clone() };
            if !beds.is_empty() {
                self.push_primitive(&format!("{id}/loop"), &key, Kind::Bed, 0.0, &[], &[], &tod, beds);
            }
            if !events.is_empty() {
                self.push_primitive(&format!("{id}/events"), &key, Kind::Event, rate, &[], &[], &tod, events);
            }
        }
        info!(
            user_categories = stats.categories,
            pack_files = stats.pack_files,
            files = stats.files,
            mb = stats.bytes / (1 << 20),
            "user sounds loaded"
        );
        stats
    }

    pub fn category_index(&self, name: &str) -> Option<usize> {
        self.categories.iter().position(|c| c == name)
    }

    /// Construct directly (tests / synthetic sources).
    #[allow(clippy::too_many_arguments)]
    pub fn push_primitive(
        &mut self,
        id: &str,
        category: &str,
        kind: Kind,
        base_rate_per_min: f32,
        requires: &[&str],
        excludes: &[&str],
        tod: &[TimeOfDay],
        variants: Vec<SampleBuf>,
    ) {
        let mut idx = |name: &str| match self.categories.iter().position(|c| c == name) {
            Some(i) => i,
            None => {
                self.categories.push(name.to_string());
                self.categories.len() - 1
            }
        };
        let category = idx(category);
        let requires = requires.iter().map(|r| idx(r)).collect();
        let excludes = excludes.iter().map(|r| idx(r)).collect();
        self.primitives.push(Primitive {
            id: id.to_string(),
            category,
            kind,
            base_rate_per_min,
            requires,
            excludes,
            tod_mask: tod.iter().fold(0, |m, t| m | t.bit()),
            variants,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_manifest_parses_and_validates() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/primitives.toml");
        let m = Manifest::load(&path).unwrap();
        assert!(m.primitives.len() >= 20);
        assert!(m.primitives.iter().any(|p| p.id == "wolf_howl" && p.kind == Kind::Event));
    }

    /// Beds need ≥2 variants (spec §primitives); every listed variant has a
    /// file in `assets/sounds` (not in git — skipped when the folder is absent).
    #[test]
    fn repo_manifest_variants_and_files() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let m = Manifest::load(&assets.join("primitives.toml")).unwrap();
        for p in &m.primitives {
            assert!(p.kind == Kind::Event || p.variants >= 2, "bed '{}' needs ≥2 variants", p.id);
        }
        // In a category with beds, events must not widen its time of day: the
        // generator would pick it as a bed when no bed can sound.
        let mask = |p: &ManifestPrimitive| p.time_of_day.iter().fold(0u8, |m, t| m | t.bit()); // Any = all bits
        for c in m.primitives.iter().map(|p| p.category.as_str()) {
            let of = |k: Kind| m.primitives.iter().filter(|p| p.category == c && p.kind == k).fold(0u8, |a, p| a | mask(p));
            let (beds, events) = (of(Kind::Bed), of(Kind::Event));
            assert!(beds == 0 || events & !beds == 0, "category '{c}': events sound outside its beds' time of day");
        }
        let sounds = assets.join("sounds");
        if !sounds.is_dir() {
            eprintln!("assets/sounds absent; file check skipped");
            return;
        }
        let lookup = SoundLookup::loose(&sounds);
        let missing: Vec<String> = m
            .primitives
            .iter()
            .flat_map(|p| (1..=p.variants).map(move |n| (p.id.clone(), n)))
            .filter(|(id, n)| lookup.find(id, *n).is_none())
            .map(|(id, n)| format!("{id}_{n}"))
            .collect();
        assert!(missing.is_empty(), "manifest variants without a file: {missing:?}");
    }

    /// Every category a built-in preset uses exists in the manifest or packs.toml.
    #[test]
    fn repo_presets_use_known_categories() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let m = Manifest::load(&assets.join("primitives.toml")).unwrap();
        let packs = crate::packs::PackFile::load(&assets.join("packs.toml")).unwrap();
        let presets =
            crate::presets::PresetFile::parse(&std::fs::read_to_string(assets.join("presets.toml")).unwrap()).unwrap();
        let known = |c: &str| m.primitives.iter().any(|p| p.category == c) || packs.categories.iter().any(|k| k.name == c);
        for p in &presets.presets {
            for c in p.activity.keys().chain(p.needs.iter()) {
                assert!(known(c), "preset '{}' uses unknown category '{c}'", p.id);
            }
        }
    }

    #[test]
    fn unknown_requires_is_rejected() {
        let t = r#"
[[primitive]]
id = "thunder"
category = "thunder"
kind = "event"
base_rate_per_min = 1
duration_s = 5
prompt = "x"
requires = ["rain"]
"#;
        assert!(matches!(Manifest::parse(t), Err(VibeError::Manifest(_))));
    }

    #[test]
    fn user_folders_become_categories() {
        let dir = std::env::temp_dir().join(format!("vibe_user_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Birds/sub")).unwrap();
        let wav = |p: &Path, secs: f32| {
            let sr = 8000u32;
            let n = (secs * sr as f32) as usize;
            let d: Vec<f32> = (0..n * 2).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.3).collect();
            crate::wav::write_f32_stereo(p, sr, &d).unwrap();
        };
        wav(&dir.join("Birds/chirp.wav"), 2.0);
        wav(&dir.join("Birds/sub/song.wav"), 3.0);
        wav(&dir.join("Birds/dawn_chorus.wav"), 25.0);
        wav(&dir.join("loose.wav"), 1.0);
        std::fs::write(dir.join("Birds/readme.txt"), "not audio").unwrap();

        let groups = scan_user_dirs(&[dir.clone()]);
        let names: Vec<&str> = groups.iter().map(|(n, _)| n.as_str()).collect();
        let root_name = dir.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(names, vec!["Birds", root_name.as_str()]);
        assert_eq!(groups[0].1.len(), 3, "nested files belong to the sub-folder category");

        let mut lib = Library::default();
        lib.push_primitive("rain", "rain", Kind::Bed, 0.0, &[], &[], &[TimeOfDay::Any], vec![]);
        let stats = lib.add_user_sounds(&groups);
        assert_eq!((stats.categories, stats.files), (2, 4));
        assert_eq!(lib.categories[0], "rain", "built-in categories keep their indices");
        let birds = lib.category_index("user:Birds").unwrap();
        let kinds: Vec<Kind> = lib.primitives.iter().filter(|p| p.category == birds).map(|p| p.kind).collect();
        assert_eq!(kinds, vec![Kind::Bed, Kind::Event]);
        let sig = user_dirs_signature(&[dir.clone()]);
        wav(&dir.join("Birds/new.wav"), 1.5);
        assert_ne!(sig, user_dirs_signature(&[dir.clone()]), "adding a file changes the signature");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_files_merge_into_iridium_categories() {
        let dir = std::env::temp_dir().join(format!("vibe_pack_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("AuExtraNature5")).unwrap();
        let wav = |p: &Path, secs: f32| {
            let sr = 8000u32;
            let n = (secs * sr as f32) as usize;
            let d: Vec<f32> = (0..n * 2).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.3).collect();
            crate::wav::write_f32_stereo(p, sr, &d).unwrap();
        };
        wav(&dir.join("AuExtraNature5/Wolves.wav"), 3.0); // → night_animals (event)
        wav(&dir.join("AuExtraNature5/Marsh.wav"), 5.0); // forced bed though short
        wav(&dir.join("AuExtraNature5/AraNobilis.wav"), 2.0); // unmapped → ★
        let packs =
            crate::packs::PackFile::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/packs.toml"))
                .unwrap();
        let mut lib = Library::default();
        lib.push_primitive("owl", "night_animals", Kind::Event, 1.0, &[], &[], &[TimeOfDay::Night], vec![]);
        let st = lib.add_user_sounds_with(&scan_user_dirs(&[dir.clone()]), Some(&packs));
        assert_eq!((st.pack_files, st.categories, st.files), (2, 1, 3));
        let night = lib.category_index("night_animals").unwrap();
        assert_eq!(night, 0, "merged into the existing category");
        assert!(lib.primitives.iter().any(|p| p.id == "pack:night_animals/events" && p.category == night));
        let marsh = lib.category_index("marsh").unwrap();
        assert!(lib.primitives.iter().any(|p| p.category == marsh && p.kind == Kind::Bed));
        assert!(lib.category_index("user:AuExtraNature5").is_some(), "unmapped file keeps a ★ category");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn time_of_day_mask() {
        let mut lib = Library::default();
        lib.push_primitive("owl", "night", Kind::Event, 1.0, &[], &[], &[TimeOfDay::Night], vec![]);
        lib.push_primitive("wind", "wind", Kind::Bed, 0.0, &[], &[], &[TimeOfDay::Any], vec![]);
        assert!(lib.primitives[0].allowed_at(TimeOfDay::Night));
        assert!(!lib.primitives[0].allowed_at(TimeOfDay::Day));
        assert!(TimeOfDay::CYCLE.iter().all(|t| lib.primitives[1].allowed_at(*t)));
    }
}

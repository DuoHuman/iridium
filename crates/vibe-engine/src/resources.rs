//! Installed resource packs: discovery, precedence, folder-pack groups and
//! the machine-bound decoded cache of user sounds. spec://vibe#resource-packs

use crate::library::{AudioSource, Bucket, SoundLookup};
use crate::respack::{self, PackKind, ResPack, RespackError};
use crate::samples::SampleBuf;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::warn;

/// Entry prefix of text assets inside core packs (`meta/primitives.toml`, …).
pub const META_PREFIX: &str = "meta/";
/// Text assets `vibe-pack build` embeds when they sit next to the manifest.
pub const META_FILES: [&str; 4] = ["primitives.toml", "packs.toml", "presets.toml", "worlds.toml"];
/// Entry prefix of artwork inside core packs (`art/covers/rain.jpg`, …).
pub const ART_PREFIX: &str = "art/";
/// Asset folders `vibe-pack build` embeds as artwork (relative to the manifest's folder).
pub const ART_DIRS: [&str; 1] = ["covers"];

/// Where an installed pack came from. Downloaded packs win ties.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackOrigin {
    Downloaded,
    Bundled,
}

#[derive(Clone, Debug)]
pub struct Installed {
    pub origin: PackOrigin,
    pub pack: Arc<ResPack>,
}

/// All usable packs (one per id: the highest version) + why others were skipped.
#[derive(Clone, Debug, Default)]
pub struct ResourceSet {
    pub packs: Vec<Installed>,
    pub errors: Vec<(PathBuf, String)>,
}

/// Precedence (pure): per id the highest version wins, a tie goes to the
/// downloaded copy. Result order: downloaded first, then by id.
/// Input: `(id, version, origin)`; output: indices into the input.
pub fn select(cands: &[(String, u32, PackOrigin)]) -> Vec<usize> {
    let mut best: Vec<usize> = Vec::new();
    for (i, (id, ver, origin)) in cands.iter().enumerate() {
        match best.iter().position(|&b| cands[b].0 == *id) {
            Some(pos) => {
                let (_, bver, borigin) = &cands[best[pos]];
                if (ver, std::cmp::Reverse(*origin)) > (bver, std::cmp::Reverse(*borigin)) {
                    best[pos] = i;
                }
            }
            None => best.push(i),
        }
    }
    best.sort_by(|&a, &b| (cands[a].2, &cands[a].0).cmp(&(cands[b].2, &cands[b].0)));
    best
}

fn list_packs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(respack::EXT)))
        .collect();
    v.sort();
    v
}

impl ResourceSet {
    /// `bundled_dir` = `assets/`, `downloaded_dir` = `<data>/packs/`. Corrupt,
    /// foreign or local-cache files are skipped with a warning, never fatal.
    pub fn discover(bundled_dir: &Path, downloaded_dir: &Path) -> Self {
        let mut found: Vec<Installed> = Vec::new();
        let mut errors = Vec::new();
        for (dir, origin) in [(downloaded_dir, PackOrigin::Downloaded), (bundled_dir, PackOrigin::Bundled)] {
            for path in list_packs(dir) {
                match ResPack::open(&path) {
                    Ok(p) => found.push(Installed { origin, pack: Arc::new(p) }),
                    Err(e) => {
                        warn!(path = %path.display(), %e, "resource pack skipped");
                        errors.push((path, e.to_string()));
                    }
                }
            }
        }
        let cands: Vec<(String, u32, PackOrigin)> =
            found.iter().map(|i| (i.pack.id.clone(), i.pack.version, i.origin)).collect();
        let packs = select(&cands).into_iter().map(|i| found[i].clone()).collect();
        Self { packs, errors }
    }

    /// Text asset embedded in a core pack as `meta/<name>` (manifests,
    /// presets: the selection logic is not shipped as plain text).
    pub fn meta_text(&self, name: &str) -> Option<String> {
        let entry = format!("{META_PREFIX}{name}");
        for i in self.packs.iter().filter(|i| i.pack.kind == PackKind::Core) {
            if i.pack.find(&entry).is_some() {
                match i.pack.read_path(&entry).map(String::from_utf8) {
                    Ok(Ok(t)) => return Some(t),
                    Ok(Err(e)) => warn!(%e, %name, "embedded text is not UTF-8"),
                    Err(e) => warn!(%e, %name, "embedded text unreadable"),
                }
            }
        }
        None
    }

    /// Image (or other binary) asset embedded in a core pack as `art/<path>`,
    /// e.g. `art/covers/rain.jpg`: artwork is not shipped as loose files.
    pub fn art_bytes(&self, path: &str) -> Option<Vec<u8>> {
        let entry = format!("{ART_PREFIX}{path}");
        for i in self.packs.iter().filter(|i| i.pack.kind == PackKind::Core) {
            if i.pack.find(&entry).is_some() {
                match i.pack.read_path(&entry) {
                    Ok(b) => return Some(b),
                    Err(e) => warn!(%e, %path, "embedded art unreadable"),
                }
            }
        }
        None
    }

    pub fn version_of(&self, id: &str) -> Option<u32> {
        self.packs.iter().find(|i| i.pack.id == id).map(|i| i.pack.version)
    }

    /// Lookup for manifest primitives: core packs in precedence order, then loose files.
    pub fn lookup(&self, loose: Option<&Path>) -> SoundLookup {
        SoundLookup {
            packs: self.packs.iter().filter(|i| i.pack.kind == PackKind::Core).map(|i| i.pack.clone()).collect(),
            loose: loose.map(Path::to_path_buf),
        }
    }

    /// Folder packs as `(folder, files)` groups, like [`crate::scan_user_dirs`]
    /// (entry `<folder>/<…>/<file>` belongs to `<folder>`).
    pub fn folder_groups(&self) -> Vec<(String, Vec<AudioSource>)> {
        let mut groups: Vec<(String, Vec<AudioSource>)> = Vec::new();
        for i in self.packs.iter().filter(|i| i.pack.kind == PackKind::Folder) {
            for (index, e) in i.pack.entries.iter().enumerate() {
                let Some((folder, _)) = e.path.split_once('/') else { continue };
                let src = AudioSource::Packed { pack: i.pack.clone(), index };
                match groups.iter_mut().find(|(f, _)| f == folder) {
                    Some((_, v)) => v.push(src),
                    None => groups.push((folder.to_string(), vec![src])),
                }
            }
        }
        groups
    }

    /// `(folder, file stem)` of every folder-pack entry, lower-case: user
    /// files matching one are skipped (the same sound shipped with the app).
    pub fn folder_keys(&self) -> HashSet<(String, String)> {
        self.folder_groups()
            .into_iter()
            .flat_map(|(f, files)| {
                let f = f.to_lowercase();
                files.into_iter().map(move |s| (f.clone(), s.stem().to_lowercase()))
            })
            .collect()
    }

    /// Short identity of the folder packs (part of the user cache key).
    pub fn folder_signature(&self) -> String {
        self.packs
            .iter()
            .filter(|i| i.pack.kind == PackKind::Folder)
            .map(|i| format!("{}@{}:{}", i.pack.id, i.pack.version, i.pack.entries.len()))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Drop user files that a bundled folder pack already provides.
pub fn without_shipped(
    groups: Vec<(String, Vec<PathBuf>)>,
    shipped: &HashSet<(String, String)>,
) -> Vec<(String, Vec<PathBuf>)> {
    if shipped.is_empty() {
        return groups;
    }
    groups
        .into_iter()
        .filter_map(|(name, files)| {
            let low = name.to_lowercase();
            let files: Vec<PathBuf> = files
                .into_iter()
                .filter(|f| {
                    let stem = f.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    !shipped.contains(&(low.clone(), stem))
                })
                .collect();
            (!files.is_empty()).then_some((name, files))
        })
        .collect()
}

// ───────────── decoded user-sound cache (local_cache, data dir only) ─────────────

pub const USER_CACHE_FILE: &str = "user_cache.irdpak";
const USER_CACHE_ID: &str = "user-cache";
/// Bump when the cache layout changes.
pub const USER_CACHE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct CacheMeta {
    key: String,
    buckets: Vec<(String, bool, usize, usize)>,
}

/// Save decoded buckets as `<data_dir>/user_cache.irdpak`.
pub fn save_user_cache(
    data_dir: &Path,
    secret: &[u8; 32],
    key: &str,
    buckets: &[Bucket],
) -> Result<PathBuf, RespackError> {
    let meta = CacheMeta {
        key: key.to_string(),
        buckets: buckets.iter().map(|b| (b.key.clone(), b.is_pack, b.beds.len(), b.events.len())).collect(),
    };
    let meta = serde_json::to_vec(&meta).map_err(|e| RespackError::Index(e.to_string()))?;
    let bufs: Vec<&SampleBuf> = buckets.iter().flat_map(|b| b.beds.iter().chain(b.events.iter())).collect();
    let mut items = vec![("meta.json".to_string(), meta.len() as u64)];
    items.extend(bufs.iter().enumerate().map(|(i, b)| (format!("s/{i}"), b.byte_len() as u64)));
    respack::write_local_cache(data_dir, USER_CACHE_FILE, USER_CACHE_ID, USER_CACHE_VERSION, secret, &items, |i| {
        if i == 0 {
            Ok(meta.clone())
        } else {
            bufs.get(i - 1).map(|b| b.to_bytes()).ok_or_else(|| RespackError::Build("cache index".into()))
        }
    })
}

/// Load the cache if it exists and was built for `key`; anything else → `None`.
pub fn load_user_cache(data_dir: &Path, secret: &[u8; 32], key: &str) -> Option<Vec<Bucket>> {
    let path = data_dir.join(USER_CACHE_FILE);
    if !path.exists() {
        return None;
    }
    let read = || -> Result<Option<Vec<Bucket>>, RespackError> {
        let pack = ResPack::open_local_cache(&path, secret)?;
        if pack.version != USER_CACHE_VERSION {
            return Ok(None);
        }
        let meta: CacheMeta =
            serde_json::from_slice(&pack.read_path("meta.json")?).map_err(|e| RespackError::Index(e.to_string()))?;
        if meta.key != key {
            return Ok(None);
        }
        let mut next = 0usize;
        let mut take = |n: usize| -> Result<Vec<SampleBuf>, RespackError> {
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let bytes = pack.read_path(&format!("s/{next}"))?;
                next += 1;
                v.push(SampleBuf::from_bytes(&bytes).ok_or_else(|| RespackError::Index("bad sample".into()))?);
            }
            Ok(v)
        };
        let mut out = Vec::with_capacity(meta.buckets.len());
        for (bkey, is_pack, nb, ne) in meta.buckets {
            let beds = take(nb)?;
            let events = take(ne)?;
            out.push(Bucket { key: bkey, is_pack, beds, events });
        }
        Ok(Some(out))
    };
    match read() {
        Ok(v) => v,
        Err(e) => {
            warn!(%e, "user cache unreadable; rebuilding");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Kind, Library};
    use crate::respack::{write_pack, write_pack_from_memory, PackSpec};

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vibe_res_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wav_bytes(dir: &Path, secs: f32) -> Vec<u8> {
        let p = dir.join("tmp.wav");
        let sr = 8000u32;
        let n = (secs * sr as f32) as usize;
        let d: Vec<f32> = (0..n * 2).map(|i| ((i / 2) as f32 * 0.05).sin() * 0.3).collect();
        crate::wav::write_f32_stereo(&p, sr, &d).unwrap();
        std::fs::read(&p).unwrap()
    }

    #[test]
    fn precedence_highest_version_then_downloaded() {
        use PackOrigin::*;
        let c = |id: &str, v, o| (id.to_string(), v, o);
        let cands = vec![
            c("core", 1, Bundled),
            c("core", 3, Downloaded),
            c("auextra", 2, Bundled),
            c("auextra", 2, Downloaded),
            c("x", 5, Bundled),
            c("x", 4, Downloaded),
        ];
        let sel = select(&cands);
        let picked: Vec<_> = sel.iter().map(|&i| &cands[i]).collect();
        assert_eq!(picked, vec![&c("auextra", 2, Downloaded), &c("core", 3, Downloaded), &c("x", 5, Bundled)]);
    }

    #[test]
    fn pack_roundtrip_build_read_decode_into_library() {
        let d = tmp("lib");
        let assets = d.join("assets");
        let downloaded = d.join("packs");
        let wav = wav_bytes(&d, 2.0);
        let spec = PackSpec { kind: PackKind::Core, id: "core", version: 1 };
        let meta = ("meta/presets.toml".to_string(), "x = 1".as_bytes().to_vec());
        write_pack_from_memory(&assets.join("core.irdpak"), &spec, &[("owl_1.wav".into(), wav.clone()), meta]).unwrap();
        assert_eq!(ResourceSet::discover(&assets, &downloaded).meta_text("presets.toml").as_deref(), Some("x = 1"));
        // a newer downloaded core adds a second variant
        let spec2 = PackSpec { kind: PackKind::Core, id: "core", version: 2 };
        write_pack_from_memory(
            &downloaded.join("core.irdpak"),
            &spec2,
            &[("owl_1.wav".into(), wav.clone()), ("owl_2.wav".into(), wav)],
        )
        .unwrap();
        // garbage next to them is skipped, not fatal
        std::fs::write(assets.join("broken.irdpak"), b"nope").unwrap();
        let set = ResourceSet::discover(&assets, &downloaded);
        assert_eq!(set.version_of("core"), Some(2));
        assert_eq!(set.errors.len(), 1);
        let m = crate::Manifest::parse(
            "[[primitive]]\nid = \"owl\"\ncategory = \"night\"\nkind = \"event\"\nbase_rate_per_min = 1\nduration_s = 2\nprompt = \"x\"\nvariants = 2\n",
        )
        .unwrap();
        let lib = Library::load_from(&m, &set.lookup(None));
        assert_eq!(lib.primitives.len(), 1);
        assert_eq!(lib.primitives[0].variants.len(), 2);
        assert!((lib.primitives[0].variants[0].duration_s() - 2.0).abs() < 0.05);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn folder_pack_registers_categories_and_cache_roundtrip() {
        let d = tmp("folder");
        let wav = wav_bytes(&d, 3.0);
        let items = vec![
            ("AuExtraNature5/Wolves.wav".to_string(), wav.len() as u64),
            ("AuExtraNature5/Marsh.wav".into(), wav.len() as u64),
        ];
        write_pack(
            &d.join("auextra.irdpak"),
            &PackSpec { kind: PackKind::Folder, id: "auextra", version: 1 },
            &items,
            |_| Ok(wav.clone()),
        )
        .unwrap();
        let set = ResourceSet::discover(&d, &d.join("none"));
        let groups = set.folder_groups();
        assert_eq!(groups.len(), 1);
        assert!(set.folder_keys().contains(&("auextranature5".into(), "wolves".into())));
        let packs =
            crate::PackFile::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/packs.toml")).unwrap();
        let buckets = crate::library::decode_buckets(&groups, Some(&packs));
        let mut lib = Library::default();
        let st = lib.add_buckets(buckets.clone(), Some(&packs));
        assert_eq!(st.pack_files, 2);
        assert!(lib.category_index("night_animals").is_some() && lib.category_index("marsh").is_some());
        assert!(lib.primitives.iter().any(|p| p.kind == Kind::Bed));

        // user files duplicating shipped entries are dropped
        let user =
            vec![("AuExtraNature5".to_string(), vec![PathBuf::from("x/WOLVES.mp3"), PathBuf::from("x/Other.mp3")])];
        let left = without_shipped(user, &set.folder_keys());
        assert_eq!(left[0].1, vec![PathBuf::from("x/Other.mp3")]);

        // decoded cache: same key → identical buckets; other key / secret → miss
        let secret = respack::load_or_create_secret(&d).unwrap();
        save_user_cache(&d, &secret, "k1", &buckets).unwrap();
        let back = load_user_cache(&d, &secret, "k1").unwrap();
        assert_eq!(back.len(), buckets.len());
        assert_eq!(back[0].key, buckets[0].key);
        assert_eq!(back[0].events.len() + back[0].beds.len(), buckets[0].events.len() + buckets[0].beds.len());
        assert!(load_user_cache(&d, &secret, "k2").is_none());
        assert!(load_user_cache(&d, &[9u8; 32], "k1").is_none());
        // the cache is never picked up as a resource pack
        assert!(ResourceSet::discover(&d, &d.join("none")).errors.iter().any(|(p, _)| p.ends_with(USER_CACHE_FILE)));
        let _ = std::fs::remove_dir_all(&d);
    }
}

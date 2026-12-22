//! Resource packs in the app: base library loading, remote manifest, update
//! planning and the background downloader. spec://vibe#resource-updates
//!
//! Never blocks the UI or audio thread: all I/O runs on worker threads that
//! report through an mpsc channel polled by the 30 Hz UI tick.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;
use thiserror::Error;
use vibe_engine::respack::{self, PackKind, ResPack};
use vibe_engine::{Library, Manifest, PackOrigin, ResourceSet};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Artwork `rel` (e.g. `covers/rain.jpg`): decoded from the encrypted core pack;
/// loose files under `assets/` are a development fallback only.
pub fn load_art(set: &ResourceSet, assets: &Path, rel: &str) -> Option<slint::Image> {
    match set.art_bytes(rel) {
        Some(bytes) => match decode_image(&bytes) {
            Ok(img) => Some(img),
            Err(e) => {
                tracing::warn!(%e, %rel, "embedded art not decoded");
                None
            }
        },
        None => slint::Image::load_from_path(&assets.join(rel)).ok(),
    }
}

/// Decode JPEG/PNG bytes into a Slint image (RGB, artwork has no alpha).
pub fn decode_image(bytes: &[u8]) -> Result<slint::Image, image::ImageError> {
    let rgb = image::load_from_memory(bytes)?.to_rgb8();
    let buf = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(rgb.as_raw(), rgb.width(), rgb.height());
    Ok(slint::Image::from_rgb8(buf))
}
pub const MANIFEST_FORMAT: u32 = 1;
const INDEX_FILE: &str = "index.json";
const RETRIES: u32 = 3;
/// Hard cap for a remote manifest (it is a short JSON file).
const MAX_MANIFEST: u64 = 1 << 20;

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("no resource source configured")]
    NoSource,
    #[error("unsupported address '{0}' (https://, file:// or http://localhost only)")]
    BadUrl(String),
    #[error("network: {0}")]
    Network(String),
    #[error("server answered HTTP {0}")]
    Http(u16),
    #[error("manifest: {0}")]
    Manifest(String),
    #[error("download is larger than the declared {0} bytes")]
    TooLarge(u64),
    #[error("size mismatch: {got} bytes, expected {want}")]
    SizeMismatch { got: u64, want: u64 },
    #[error("checksum mismatch")]
    Checksum,
    #[error("pack: {0}")]
    Pack(#[from] respack::RespackError),
    #[error("pack identity: {0}")]
    Identity(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// Coarse error class for localized UI text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    BadUrl,
    Network,
    Manifest,
    Integrity,
    Disk,
}

impl UpdateError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::NoSource | Self::BadUrl(_) => ErrorKind::BadUrl,
            Self::Network(_) | Self::Http(_) => ErrorKind::Network,
            Self::Manifest(_) => ErrorKind::Manifest,
            Self::TooLarge(_) | Self::SizeMismatch { .. } | Self::Checksum | Self::Pack(_) | Self::Identity(_) => {
                ErrorKind::Integrity
            }
            Self::Io(_) => ErrorKind::Disk,
        }
    }

    /// Worth another attempt (transient network trouble, 5xx)?
    fn retryable(&self) -> bool {
        match self {
            Self::Network(_) => true,
            Self::Http(c) => *c >= 500,
            _ => false,
        }
    }
}

// ───────────────────────── base library ─────────────────────────

/// Manifest primitives from packs (downloaded → bundled) or loose files.
pub struct BaseLoad {
    pub library: Library,
    pub resources: ResourceSet,
}

pub fn packs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("packs")
}

/// Text asset: embedded in the core pack (`meta/<name>`), else the loose
/// dev copy in `assets/`. spec://vibe#resource-packs
pub fn asset_text(set: &ResourceSet, assets: &Path, name: &str) -> Option<String> {
    set.meta_text(name).or_else(|| std::fs::read_to_string(assets.join(name)).ok())
}

pub fn load_base(assets: &Path, data_dir: &Path) -> BaseLoad {
    let resources = ResourceSet::discover(assets, &packs_dir(data_dir));
    let text = asset_text(&resources, assets, "primitives.toml").ok_or_else(|| "primitives.toml missing".to_string());
    let library = match text.and_then(|t| Manifest::parse(&t).map_err(|e| e.to_string())) {
        Ok(m) => Library::load_from(&m, &resources.lookup(Some(&assets.join("sounds")))),
        Err(e) => {
            tracing::warn!(%e, "manifest not loaded; synth only");
            Library::default()
        }
    };
    BaseLoad { library, resources }
}

// ───────────────────────── remote manifest ─────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemotePack {
    pub id: String,
    pub version: u32,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub min_app_version: Option<String>,
    #[serde(default)]
    pub title_en: Option<String>,
    #[serde(default)]
    pub title_ru: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RemoteManifest {
    pub format: u32,
    #[serde(default)]
    pub packs: Vec<RemotePack>,
}

pub fn parse_manifest(text: &str) -> Result<RemoteManifest, UpdateError> {
    let m: RemoteManifest = serde_json::from_str(text).map_err(|e| UpdateError::Manifest(e.to_string()))?;
    if m.format != MANIFEST_FORMAT {
        return Err(UpdateError::Manifest(format!("unsupported format {}", m.format)));
    }
    for p in &m.packs {
        if !respack::valid_id(&p.id) {
            return Err(UpdateError::Manifest(format!("invalid pack id '{}'", p.id)));
        }
        if p.sha256.len() != 64 || !p.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(UpdateError::Manifest(format!("'{}': sha256 must be 64 hex digits", p.id)));
        }
        if p.size == 0 {
            return Err(UpdateError::Manifest(format!("'{}': size must be > 0", p.id)));
        }
    }
    Ok(m)
}

/// "1.2.10" → [1, 2, 10]; non-numeric parts count as 0.
fn version_parts(v: &str) -> Vec<u32> {
    v.trim().trim_start_matches('v').split('.').map(|p| p.trim().parse().unwrap_or(0)).collect()
}

/// `a >= b` for dotted versions ("0.10.0" > "0.9.3", "1.0" == "1.0.0").
pub fn version_at_least(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (version_parts(a), version_parts(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x >= y
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanStatus {
    Available,
    UpToDate,
    NeedsNewerApp,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanItem {
    pub pack: RemotePack,
    pub installed: Option<u32>,
    pub status: PlanStatus,
}

/// Pure planning: compare the remote list with installed versions.
pub fn plan_updates(m: &RemoteManifest, installed: impl Fn(&str) -> Option<u32>, app_version: &str) -> Vec<PlanItem> {
    let mut out: Vec<PlanItem> = Vec::new();
    for p in &m.packs {
        // a manifest listing an id twice: keep the newest entry
        if let Some(prev) = out.iter().position(|i| i.pack.id == p.id) {
            if out[prev].pack.version >= p.version {
                continue;
            }
            out.remove(prev);
        }
        let have = installed(&p.id);
        let status = if p.min_app_version.as_deref().is_some_and(|min| !version_at_least(app_version, min)) {
            PlanStatus::NeedsNewerApp
        } else if have.is_some_and(|v| v >= p.version) {
            PlanStatus::UpToDate
        } else {
            PlanStatus::Available
        };
        out.push(PlanItem { pack: p.clone(), installed: have, status });
    }
    out
}

// ───────────────────────── URLs & fetching ─────────────────────────

#[derive(Debug, PartialEq)]
enum Target {
    File(PathBuf),
    Http(String),
}

fn classify_url(url: &str) -> Result<Target, UpdateError> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("file://").map(|_| &u[7..]) {
        // file:///D:/x → D:/x ; file:///srv/x → /srv/x
        let rest = rest.strip_prefix('/').filter(|r| r.get(1..2) == Some(":")).unwrap_or(rest);
        return Ok(Target::File(PathBuf::from(rest.replace("%20", " "))));
    }
    if lower.starts_with("https://") {
        return Ok(Target::Http(u.to_string()));
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        let host = rest.split(['/', ':']).next().unwrap_or("");
        if host == "localhost" || host == "127.0.0.1" {
            return Ok(Target::Http(u.to_string()));
        }
    }
    Err(UpdateError::BadUrl(u.to_string()))
}

/// Resolve a pack URL against the manifest URL (absolute URLs pass through).
pub fn resolve_url(base: &str, rel: &str) -> String {
    let r = rel.trim();
    if r.contains("://") {
        return r.to_string();
    }
    let base = base.trim();
    let dir = match base.rfind('/') {
        Some(i) if i + 1 > base.find("://").map_or(0, |s| s + 3) => &base[..=i],
        _ => return format!("{base}/{}", r.trim_start_matches('/')),
    };
    format!("{dir}{}", r.trim_start_matches("./"))
}

type Body = Box<dyn Read + Send>;

fn open_once(url: &str) -> Result<(Body, Option<u64>), UpdateError> {
    match classify_url(url)? {
        Target::File(p) => {
            let f = std::fs::File::open(&p).map_err(|e| UpdateError::Network(format!("{}: {e}", p.display())))?;
            let len = f.metadata().ok().map(|m| m.len());
            Ok((Box::new(f), len))
        }
        Target::Http(u) => {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(30))
                .user_agent(&format!("iridium/{APP_VERSION}"))
                .build();
            match agent.get(&u).call() {
                Ok(r) => {
                    let len = r.header("Content-Length").and_then(|v| v.parse().ok());
                    Ok((Box::new(r.into_reader()), len))
                }
                Err(ureq::Error::Status(code, _)) => Err(UpdateError::Http(code)),
                Err(e) => Err(UpdateError::Network(e.to_string())),
            }
        }
    }
}

/// Retry transient failures: 3 attempts, 1 s / 2 s / 4 s pauses.
fn with_retries<T>(mut f: impl FnMut() -> Result<T, UpdateError>) -> Result<T, UpdateError> {
    let mut attempt = 0;
    loop {
        match f() {
            Err(e) if e.retryable() && attempt + 1 < RETRIES => {
                tracing::info!(%e, attempt, "resource request failed; retrying");
                std::thread::sleep(Duration::from_secs(1 << attempt));
                attempt += 1;
            }
            r => return r,
        }
    }
}

pub fn fetch_manifest(url: &str) -> Result<RemoteManifest, UpdateError> {
    if url.trim().is_empty() {
        return Err(UpdateError::NoSource);
    }
    let text = with_retries(|| {
        let (body, _) = open_once(url)?;
        let mut s = String::new();
        body.take(MAX_MANIFEST + 1).read_to_string(&mut s).map_err(|e| UpdateError::Network(e.to_string()))?;
        if s.len() as u64 > MAX_MANIFEST {
            return Err(UpdateError::Manifest("too large".into()));
        }
        Ok(s)
    })?;
    parse_manifest(&text)
}

// ───────────────────────── installed index ─────────────────────────

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct IndexItem {
    pub id: String,
    pub version: u32,
    pub sha256: String,
    pub file: String,
    pub installed_utc: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct InstalledIndex {
    #[serde(default)]
    pub packs: Vec<IndexItem>,
}

impl InstalledIndex {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(INDEX_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<(), UpdateError> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
        let text = serde_json::to_string_pretty(self).map_err(|e| UpdateError::Manifest(e.to_string()))?;
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, dir.join(INDEX_FILE))?;
        Ok(())
    }

    fn upsert(&mut self, item: IndexItem) {
        self.packs.retain(|p| p.id != item.id);
        self.packs.push(item);
        self.packs.sort_by(|a, b| a.id.cmp(&b.id));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn rename_with_retries(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for i in 0..5 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(200 * (i + 1)));
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

/// Download one pack into `packs_dir`: size cap, streaming SHA-256, header +
/// identity + entry authentication, atomic rename, index update.
/// `installed_kind`: kind of the pack with this id the app already has (if
/// any); an update may not change it (a mislabelled folder pack must not
/// shadow the core sounds).
pub fn install(
    item: &RemotePack,
    manifest_url: &str,
    packs_dir: &Path,
    installed_kind: Option<PackKind>,
    progress: &dyn Fn(u64, u64),
) -> Result<PathBuf, UpdateError> {
    if !respack::valid_id(&item.id) {
        return Err(UpdateError::Manifest(format!("invalid pack id '{}'", item.id)));
    }
    std::fs::create_dir_all(packs_dir)?;
    let url = resolve_url(manifest_url, &item.url);
    let part = packs_dir.join(format!("{}.{}.part", item.id, respack::EXT));
    let fin = packs_dir.join(format!("{}.{}", item.id, respack::EXT));
    let res = (|| -> Result<(), UpdateError> {
        with_retries(|| {
            let (mut body, _) = open_once(&url)?;
            let mut f = std::io::BufWriter::new(std::fs::File::create(&part)?);
            let mut sha = Sha256::new();
            let mut buf = vec![0u8; 64 * 1024];
            let mut done = 0u64;
            loop {
                let n = body.read(&mut buf).map_err(|e| UpdateError::Network(e.to_string()))?;
                if n == 0 {
                    break;
                }
                done += n as u64;
                if done > item.size {
                    return Err(UpdateError::TooLarge(item.size));
                }
                sha.update(&buf[..n]);
                f.write_all(&buf[..n])?;
                progress(done, item.size);
            }
            f.flush()?;
            if done != item.size {
                return Err(UpdateError::SizeMismatch { got: done, want: item.size });
            }
            if !hex(&sha.finalize()).eq_ignore_ascii_case(&item.sha256) {
                return Err(UpdateError::Checksum);
            }
            Ok(())
        })?;
        let pack = ResPack::open(&part)?; // rejects local caches, tampered headers
        if installed_kind.is_some_and(|k| k != pack.kind) {
            return Err(UpdateError::Identity(format!("'{}' would change kind to {}", pack.id, pack.kind.key())));
        }
        if pack.kind == PackKind::LocalCache || pack.id != item.id || pack.version != item.version {
            return Err(UpdateError::Identity(format!(
                "file is '{}' v{}, manifest says '{}' v{}",
                pack.id, pack.version, item.id, item.version
            )));
        }
        pack.verify_all()?;
        drop(pack); // no handle may stay open on Windows before the rename
        rename_with_retries(&part, &fin)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let mut index = InstalledIndex::load(packs_dir);
    index.upsert(IndexItem {
        id: item.id.clone(),
        version: item.version,
        sha256: item.sha256.to_ascii_lowercase(),
        file: format!("{}.{}", item.id, respack::EXT),
        installed_utc: chrono::Utc::now().to_rfc3339(),
    });
    index.save(packs_dir)?;
    Ok(fin)
}

// ───────────────────────── worker + UI state ─────────────────────────

pub enum Msg {
    Checked(Result<(String, Vec<PlanItem>), UpdateError>),
    Progress {
        id: String,
        done: u64,
        total: u64,
    },
    Installed {
        id: String,
        version: u32,
    },
    Failed {
        id: String,
        error: UpdateError,
    },
    /// installs finished; the new base library (only if something was installed)
    Finished(Option<Box<BaseLoad>>),
}

#[derive(Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    NoSource,
    Checking,
    UpToDate,
    Available(usize),
    Downloading {
        id: String,
        done: u64,
        total: u64,
    },
    Installed(usize),
    /// class of the (first) error + technical detail
    Error(ErrorKind, String),
}

/// UI-side updater state (lives in `App`).
#[derive(Default)]
pub struct Updater {
    pub status: Status,
    pub plan: Vec<PlanItem>,
    /// manifest URL the plan was made from (relative pack URLs)
    pub plan_url: String,
    pub installed_now: usize,
    pub errors: Vec<(ErrorKind, String)>,
    /// kinds of installed packs at check time (kind changes are rejected)
    kinds: Vec<(String, PackKind)>,
    rx: Option<Receiver<Msg>>,
}

impl Updater {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    pub fn available(&self) -> Vec<&PlanItem> {
        self.plan.iter().filter(|p| p.status == PlanStatus::Available).collect()
    }

    pub fn check(&mut self, url: &str, installed: &ResourceSet) {
        if self.busy() {
            return;
        }
        if url.trim().is_empty() {
            self.status = Status::NoSource;
            return;
        }
        let url = url.trim().to_string();
        self.kinds = installed.packs.iter().map(|i| (i.pack.id.clone(), i.pack.kind)).collect();
        let versions: Vec<(String, u32)> =
            installed.packs.iter().map(|i| (i.pack.id.clone(), i.pack.version)).collect();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = Status::Checking;
        std::thread::spawn(move || {
            let r = fetch_manifest(&url).map(|m| {
                let plan = plan_updates(&m, |id| versions.iter().find(|(i, _)| i == id).map(|(_, v)| *v), APP_VERSION);
                (url, plan)
            });
            let _ = tx.send(Msg::Checked(r));
        });
    }

    /// Download every available pack, then rebuild the base library.
    pub fn download(&mut self, assets: PathBuf, data_dir: PathBuf) {
        if self.busy() {
            return;
        }
        let items: Vec<RemotePack> = self.available().into_iter().map(|p| p.pack.clone()).collect();
        if items.is_empty() {
            return;
        }
        let kinds = self.kinds.clone();
        let url = self.plan_url.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.installed_now = 0;
        self.errors.clear();
        self.status = Status::Downloading { id: items[0].id.clone(), done: 0, total: items[0].size };
        std::thread::spawn(move || worker_install(items, url, assets, data_dir, kinds, tx));
    }

    /// Drain messages; returns a new base library when packs were installed.
    pub fn poll(&mut self) -> Option<Box<BaseLoad>> {
        let rx = self.rx.as_ref()?;
        let mut out = None;
        let mut done = false;
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Checked(Ok((url, plan))) => {
                    self.plan_url = url;
                    self.plan = plan;
                    let n = self.available().len();
                    self.status = if n > 0 { Status::Available(n) } else { Status::UpToDate };
                    done = true;
                }
                Msg::Checked(Err(e)) => {
                    tracing::warn!(%e, "resource check failed");
                    self.status = if matches!(e, UpdateError::NoSource) {
                        Status::NoSource
                    } else {
                        Status::Error(e.kind(), e.to_string())
                    };
                    done = true;
                }
                Msg::Progress { id, done: d, total } => self.status = Status::Downloading { id, done: d, total },
                Msg::Installed { id, version } => {
                    tracing::info!(%id, version, "resource pack installed");
                    self.installed_now += 1;
                    for p in &mut self.plan {
                        if p.pack.id == id {
                            p.installed = Some(version);
                            p.status = PlanStatus::UpToDate;
                        }
                    }
                }
                Msg::Failed { id, error } => {
                    tracing::warn!(%id, %error, "resource pack download failed");
                    self.errors.push((error.kind(), format!("{id}: {error}")));
                }
                Msg::Finished(base) => {
                    out = base;
                    self.status = if let Some((kind, _)) = self.errors.first() {
                        let detail: Vec<&str> = self.errors.iter().map(|(_, d)| d.as_str()).collect();
                        Status::Error(*kind, detail.join("; "))
                    } else {
                        Status::Installed(self.installed_now)
                    };
                    done = true;
                }
            }
        }
        if done {
            self.rx = None;
        }
        out
    }

    /// Download progress 0..1, or -1 when not downloading.
    pub fn progress(&self) -> f32 {
        match &self.status {
            Status::Downloading { done, total, .. } if *total > 0 => (*done as f32 / *total as f32).clamp(0.0, 1.0),
            _ => -1.0,
        }
    }
}

fn worker_install(
    items: Vec<RemotePack>,
    url: String,
    assets: PathBuf,
    data_dir: PathBuf,
    kinds: Vec<(String, PackKind)>,
    tx: Sender<Msg>,
) {
    let dir = packs_dir(&data_dir);
    let mut any = false;
    for item in &items {
        let id = item.id.clone();
        let txp = tx.clone();
        let last = std::cell::Cell::new(0u64);
        let progress = |done: u64, total: u64| {
            // ~1 % steps: the UI polls at 30 Hz, no need to flood the channel
            if done == total || done.saturating_sub(last.get()) >= (total / 100).max(64 * 1024) {
                last.set(done);
                let _ = txp.send(Msg::Progress { id: id.clone(), done, total });
            }
        };
        let kind = kinds.iter().find(|(i, _)| *i == item.id).map(|(_, k)| *k);
        match install(item, &url, &dir, kind, &progress) {
            Ok(_) => {
                any = true;
                let _ = tx.send(Msg::Installed { id: item.id.clone(), version: item.version });
            }
            Err(error) => {
                let _ = tx.send(Msg::Failed { id: item.id.clone(), error });
            }
        }
    }
    let base = any.then(|| Box::new(load_base(&assets, &data_dir)));
    let _ = tx.send(Msg::Finished(base));
}

/// One line per installed pack: `(id, "v3 · downloaded · 12.2 MB")`-like parts.
pub fn pack_rows(set: &ResourceSet) -> Vec<(String, u32, PackOrigin, PackKind, u64, usize)> {
    set.packs
        .iter()
        .map(|i| (i.pack.id.clone(), i.pack.version, i.origin, i.pack.kind, i.pack.plain_bytes(), i.pack.entries.len()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_engine::respack::{write_pack_from_memory, PackSpec};

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("iridium_res_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn file_url(p: &Path) -> String {
        format!("file:///{}", p.display().to_string().replace('\\', "/"))
    }

    fn sha_of(p: &Path) -> String {
        hex(&Sha256::digest(std::fs::read(p).unwrap()))
    }

    const SHA0: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn manifest_parse_and_validation() {
        let ok = format!(
            r#"{{"format":1,"packs":[{{"id":"core","version":3,"url":"core.irdpak","size":10,"sha256":"{SHA0}","min_app_version":"0.2.0","title_ru":"Ядро"}}]}}"#
        );
        let m = parse_manifest(&ok).unwrap();
        assert_eq!(m.packs[0].version, 3);
        assert_eq!(m.packs[0].title_ru.as_deref(), Some("Ядро"));
        assert!(parse_manifest(r#"{"format":2,"packs":[]}"#).is_err());
        assert!(parse_manifest("not json").is_err());
        let bad_id = ok.replace("\"core\"", "\"../evil\"");
        assert!(matches!(parse_manifest(&bad_id), Err(UpdateError::Manifest(_))));
        let bad_sha = ok.replace(SHA0, "abc");
        assert!(parse_manifest(&bad_sha).is_err());
    }

    #[test]
    fn version_compare_and_update_plan() {
        assert!(version_at_least("0.10.0", "0.9.3"));
        assert!(version_at_least("1.0", "1.0.0"));
        assert!(!version_at_least("0.1.0", "0.2"));
        let p = |id: &str, v: u32, min: Option<&str>| RemotePack {
            id: id.into(),
            version: v,
            url: format!("{id}.irdpak"),
            size: 1,
            sha256: SHA0.into(),
            min_app_version: min.map(String::from),
            title_en: None,
            title_ru: None,
        };
        let m = RemoteManifest {
            format: 1,
            packs: vec![
                p("core", 2, None),
                p("auextra", 1, None),
                p("new", 1, None),
                p("future", 1, Some("9.0")),
                p("new", 2, None),
            ],
        };
        let installed = |id: &str| match id {
            "core" => Some(1),
            "auextra" => Some(1),
            _ => None,
        };
        let plan = plan_updates(&m, installed, "0.1.0");
        let st: Vec<(&str, u32, PlanStatus)> =
            plan.iter().map(|i| (i.pack.id.as_str(), i.pack.version, i.status)).collect();
        assert_eq!(
            st,
            vec![
                ("core", 2, PlanStatus::Available),
                ("auextra", 1, PlanStatus::UpToDate),
                ("future", 1, PlanStatus::NeedsNewerApp),
                ("new", 2, PlanStatus::Available),
            ]
        );
    }

    #[test]
    fn urls_schemes_and_relative_resolution() {
        assert!(matches!(classify_url("https://example.org/m.json"), Ok(Target::Http(_))));
        assert!(matches!(classify_url("http://localhost:8080/m.json"), Ok(Target::Http(_))));
        assert!(matches!(classify_url("http://example.org/m.json"), Err(UpdateError::BadUrl(_))));
        assert!(matches!(classify_url("ftp://x"), Err(UpdateError::BadUrl(_))));
        assert_eq!(classify_url("file:///D:/r/m.json").unwrap(), Target::File(PathBuf::from("D:/r/m.json")));
        assert_eq!(resolve_url("https://h.org/res/m.json", "core-2.irdpak"), "https://h.org/res/core-2.irdpak");
        assert_eq!(resolve_url("file:///D:/r/m.json", "./a.irdpak"), "file:///D:/r/a.irdpak");
        assert_eq!(resolve_url("https://h.org/m.json", "https://cdn.org/a.irdpak"), "https://cdn.org/a.irdpak");
        assert!(matches!(fetch_manifest("  "), Err(UpdateError::NoSource)));
    }

    #[test]
    fn install_verifies_checksum_size_and_identity_offline() {
        let d = tmp("inst");
        let remote = d.join("remote");
        let spec = PackSpec { kind: PackKind::Core, id: "core", version: 2 };
        write_pack_from_memory(&remote.join("core-2.irdpak"), &spec, &[("rain_1.mp3".into(), vec![1, 2, 3])]).unwrap();
        let src = remote.join("core-2.irdpak");
        let size = std::fs::metadata(&src).unwrap().len();
        let manifest_url = file_url(&remote.join("manifest.json"));
        let good = RemotePack {
            id: "core".into(),
            version: 2,
            url: "core-2.irdpak".into(),
            size,
            sha256: sha_of(&src),
            min_app_version: None,
            title_en: None,
            title_ru: None,
        };
        let packs = d.join("data/packs");
        let none = |_: u64, _: u64| {};

        // wrong checksum: rejected, nothing installed, no leftovers
        let bad = RemotePack { sha256: SHA0.into(), ..good.clone() };
        assert!(matches!(install(&bad, &manifest_url, &packs, None, &none), Err(UpdateError::Checksum)));
        assert!(!packs.join("core.irdpak").exists() && !packs.join("core.irdpak.part").exists());
        // declared smaller than the file: aborted while streaming
        let small = RemotePack { size: size - 10, ..good.clone() };
        assert!(matches!(install(&small, &manifest_url, &packs, None, &none), Err(UpdateError::TooLarge(_))));
        // correct checksum but the manifest claims another version: identity check
        let liar = RemotePack { version: 5, ..good.clone() };
        assert!(matches!(install(&liar, &manifest_url, &packs, None, &none), Err(UpdateError::Identity(_))));
        // a file that is not a pack at all (sha matches, header check fails)
        std::fs::write(remote.join("fake.irdpak"), b"MP3 bytes, not a pack").unwrap();
        let fake = RemotePack {
            url: "fake.irdpak".into(),
            size: 21,
            sha256: sha_of(&remote.join("fake.irdpak")),
            ..good.clone()
        };
        assert!(matches!(install(&fake, &manifest_url, &packs, None, &none), Err(UpdateError::Pack(_))));
        // the same id may not switch kind (core → folder)
        assert!(matches!(
            install(&good, &manifest_url, &packs, Some(PackKind::Folder), &none),
            Err(UpdateError::Identity(_))
        ));

        // good one: installed, indexed, reported, discovered as downloaded
        let seen = std::cell::Cell::new(0u64);
        let prog = |d: u64, _: u64| seen.set(d);
        let fin = install(&good, &manifest_url, &packs, Some(PackKind::Core), &prog).unwrap();
        assert_eq!(seen.get(), size);
        assert_eq!(ResPack::open(&fin).unwrap().version, 2);
        let idx = InstalledIndex::load(&packs);
        assert_eq!((idx.packs[0].id.as_str(), idx.packs[0].version), ("core", 2));
        let set = ResourceSet::discover(&d.join("assets_none"), &packs);
        assert_eq!(set.version_of("core"), Some(2));
        assert_eq!(set.packs[0].origin, PackOrigin::Downloaded);

        // the whole check → plan path through a local manifest
        let m = format!(
            r#"{{"format":1,"packs":[{{"id":"core","version":2,"url":"core-2.irdpak","size":{size},"sha256":"{}"}}]}}"#,
            good.sha256
        );
        std::fs::write(remote.join("manifest.json"), m).unwrap();
        let plan = plan_updates(&fetch_manifest(&manifest_url).unwrap(), |id| set.version_of(id), APP_VERSION);
        assert_eq!(plan[0].status, PlanStatus::UpToDate);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn updater_reports_missing_source() {
        let mut u = Updater::default();
        u.check("", &ResourceSet::default());
        assert_eq!(u.status, Status::NoSource);
        assert!(!u.busy());
        assert_eq!(u.progress(), -1.0);
    }

    /// In-process HTTP stub on 127.0.0.1: serves `responses` in order, one per
    /// connection; returns the base URL and the connection counter.
    fn stub_server(responses: Vec<(u16, Vec<u8>)>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, BufReader};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for (code, body) in responses {
                let Ok((mut sock, _)) = listener.accept() else { return };
                h.fetch_add(1, Ordering::SeqCst);
                let mut r = BufReader::new(sock.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    line.clear();
                }
                let head = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = sock.write_all(head.as_bytes());
                let _ = sock.write_all(&body);
            }
        });
        (format!("http://127.0.0.1:{port}"), hits)
    }

    #[test]
    fn http_download_retries_5xx_and_not_4xx() {
        use std::sync::atomic::Ordering;
        let d = tmp("http");
        let src = d.join("core-2.irdpak");
        let spec = PackSpec { kind: PackKind::Core, id: "core", version: 2 };
        write_pack_from_memory(&src, &spec, &[("rain_1.mp3".into(), vec![9; 100])]).unwrap();
        let body = std::fs::read(&src).unwrap();
        let item = RemotePack {
            id: "core".into(),
            version: 2,
            url: "core-2.irdpak".into(),
            size: body.len() as u64,
            sha256: sha_of(&src),
            min_app_version: None,
            title_en: None,
            title_ru: None,
        };
        let none = |_: u64, _: u64| {};
        let packs = d.join("packs");
        // sandboxed runners may forbid loopback connections (WSAEACCES 10013)
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        if let Err(e) = std::net::TcpStream::connect(probe.local_addr().unwrap()) {
            eprintln!("loopback connections blocked here ({e}); HTTP stub test skipped");
            return;
        }

        // 404: a clear error, exactly one request (client errors are not retried)
        let (base, hits) = stub_server(vec![(404, b"no".to_vec())]);
        let r = install(&item, &format!("{base}/m.json"), &packs, None, &none);
        assert!(matches!(r, Err(UpdateError::Http(404))), "{r:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // 503 then 200: retried after the backoff and installed
        let (base, hits) = stub_server(vec![(503, b"busy".to_vec()), (200, body.clone())]);
        let fin = install(&item, &format!("{base}/m.json"), &packs, None, &none).unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(ResPack::open(&fin).unwrap().version, 2);

        // manifest over HTTP + plan
        let m = format!(
            r#"{{"format":1,"packs":[{{"id":"core","version":3,"url":"core-3.irdpak","size":5,"sha256":"{SHA0}"}}]}}"#
        );
        let (base, _) = stub_server(vec![(200, m.into_bytes())]);
        let plan = plan_updates(&fetch_manifest(&format!("{base}/m.json")).unwrap(), |_| Some(2), APP_VERSION);
        assert_eq!(plan[0].status, PlanStatus::Available);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The real packs of this checkout (skipped when not built):
    /// `cargo test --release -p dh-vibe real_packs -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_packs_load_end_to_end() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        if !assets.join("core.irdpak").exists() {
            eprintln!("assets/core.irdpak not built; skipped");
            return;
        }
        let data = tmp("real");
        let t = std::time::Instant::now();
        let base = load_base(&assets, &data);
        let variants: usize = base.library.primitives.iter().map(|p| p.variants.len()).sum();
        eprintln!("core: {variants} variants in {:.2} s", t.elapsed().as_secs_f32());
        assert!(base.resources.version_of("core").is_some_and(|v| v >= 3));
        let manifest_text = base.resources.meta_text("primitives.toml").expect("manifest embedded");
        let manifest = vibe_engine::library::Manifest::parse(&manifest_text).unwrap();
        let listed: usize = manifest.primitives.iter().map(|p| p.variants as usize).sum();
        assert_eq!(variants, listed, "every manifest variant is in the core pack");
        if base.resources.version_of("auextra").is_some() {
            let packs_text = asset_text(&base.resources, &assets, "packs.toml").unwrap();
            let packs = vibe_engine::PackFile::parse(&packs_text).unwrap();
            let t = std::time::Instant::now();
            let buckets = vibe_engine::decode_buckets(&base.resources.folder_groups(), Some(&packs));
            let mut lib = base.library.clone();
            let st = lib.add_buckets(buckets, Some(&packs));
            eprintln!("auextra: {} files, {} MB in {:.2} s", st.files, st.bytes >> 20, t.elapsed().as_secs_f32());
            assert_eq!((st.pack_files, st.categories), (106, 0));
        }
        let _ = std::fs::remove_dir_all(&data);
    }
}

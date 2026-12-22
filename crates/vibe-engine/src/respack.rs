//! Encrypted resource packs (`*.irdpak`). spec://vibe#resource-packs
//!
//! Anti-casual-copying obfuscation, NOT DRM: the key ships inside the binary.
//! The header is authenticated (it is the AEAD associated data of the
//! encrypted index), so foreign, truncated or tampered files are rejected by
//! [`ResPack::open`] before any audio is read.
//!
//! ```text
//! magic "IRDPAK" | format u16 | kind u8 | id_len u8 | id | version u32 | count u32
//! | index nonce [24] | index_len u32 | index ciphertext | entry ciphertexts…
//! ```

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{Key, Tag, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const MAGIC: &[u8; 6] = b"IRDPAK";
pub const FORMAT: u16 = 1;
pub const EXT: &str = "irdpak";
/// Name of the per-install secret mixed into the local cache key.
pub const SECRET_FILE: &str = "respack.secret";
const TAG_LEN: u64 = 16;
const NONCE_LEN: usize = 24;
/// Sanity cap for the encrypted index (a corrupt length must not allocate GBs).
const MAX_INDEX: u32 = 64 << 20;

#[derive(Debug, Error)]
pub enum RespackError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a resource pack (bad magic)")]
    BadMagic,
    #[error("unsupported pack format {0}")]
    UnsupportedFormat(u16),
    #[error("unknown pack kind {0}")]
    UnknownKind(u8),
    #[error("pack is truncated")]
    Truncated,
    #[error("invalid pack id '{0}'")]
    BadId(String),
    #[error("header authentication failed (tampered or foreign pack)")]
    HeaderAuth,
    #[error("entry '{0}' failed authentication")]
    EntryAuth(String),
    #[error("index: {0}")]
    Index(String),
    #[error("pack kind {found:?} not allowed here (expected {expected})")]
    KindMismatch { expected: &'static str, found: PackKind },
    #[error("local cache packs need the install secret")]
    NeedSecret,
    #[error("local cache must be written inside the data dir: {0}")]
    OutsideDataDir(String),
    #[error("entry '{0}' not found")]
    NotFound(String),
    #[error("build: {0}")]
    Build(String),
}

/// What a pack holds; also part of the key derivation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackKind {
    /// files of `primitives.toml` primitives (`<id>_<n>.<ext>`)
    Core,
    /// a sound-pack folder (`<folder>/<file>`), routed by packs.toml (e.g. AuExtra)
    Folder,
    /// decoded user sounds; machine-bound, never distributable
    LocalCache,
}

impl PackKind {
    fn byte(self) -> u8 {
        match self {
            Self::Core => 0,
            Self::Folder => 1,
            Self::LocalCache => 2,
        }
    }
    fn from_byte(b: u8) -> Result<Self, RespackError> {
        match b {
            0 => Ok(Self::Core),
            1 => Ok(Self::Folder),
            2 => Ok(Self::LocalCache),
            _ => Err(RespackError::UnknownKind(b)),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Folder => "folder",
            Self::LocalCache => "local_cache",
        }
    }
    /// May this kind ship with the app or be downloaded?
    pub fn distributable(self) -> bool {
        self != Self::LocalCache
    }
}

/// Pack ids end up in file names: `[a-z0-9_-]{1,32}`.
pub fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

// Master key = A ^ B (not stored in one piece; see the threat model above).
const KA: [u8; 32] = [
    0x5d, 0x91, 0x0e, 0xc4, 0x7a, 0x33, 0xb8, 0x02, 0xe9, 0x4f, 0x16, 0xd7, 0x8c, 0x60, 0x2b, 0xf5, 0x37, 0xa1, 0x58,
    0x0c, 0xce, 0x74, 0x99, 0x1d, 0x63, 0xbe, 0x05, 0x8a, 0xf2, 0x47, 0xd0, 0x2e,
];
const KB: [u8; 32] = [
    0xa3, 0x1c, 0x77, 0x58, 0x0f, 0xe2, 0x4d, 0x96, 0x31, 0xcb, 0x84, 0x6a, 0x15, 0xf8, 0xd3, 0x40, 0x9e, 0x27, 0x6c,
    0xb5, 0x02, 0x8f, 0x5a, 0xe1, 0x3d, 0x76, 0xc9, 0x14, 0xab, 0x60, 0x08, 0xd7,
];

fn derive_key(kind: PackKind, secret: Option<&[u8; 32]>) -> Result<Key, RespackError> {
    let mut h = Sha256::new();
    h.update(b"iridium/respack/v1");
    h.update([kind.byte()]);
    let mut master = [0u8; 32];
    for (i, m) in master.iter_mut().enumerate() {
        *m = KA[i] ^ KB[i];
    }
    h.update(master);
    if kind == PackKind::LocalCache {
        h.update(secret.ok_or(RespackError::NeedSecret)?);
    }
    Ok(Key::from(<[u8; 32]>::from(h.finalize())))
}

/// Per-install secret for the local cache (`<data_dir>/respack.secret`),
/// created on first use. A copied cache is useless elsewhere.
pub fn load_or_create_secret(data_dir: &Path) -> Result<[u8; 32], RespackError> {
    let path = data_dir.join(SECRET_FILE);
    if let Ok(b) = std::fs::read(&path) {
        if let Ok(s) = <[u8; 32]>::try_from(b.as_slice()) {
            return Ok(s);
        }
    }
    let mut s = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut s);
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(&path, s)?;
    Ok(s)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexRow {
    p: String,
    o: u64,
    l: u64,
    n: [u8; NONCE_LEN],
}

/// One stored file.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: String,
    offset: u64,
    /// ciphertext length (plain + 16-byte tag)
    len: u64,
    nonce: [u8; NONCE_LEN],
}

impl Entry {
    pub fn plain_len(&self) -> u64 {
        self.len.saturating_sub(TAG_LEN)
    }
}

/// An opened pack: header + index in memory, entries read on demand
/// (no file handle is kept, so the file can be replaced while loaded).
#[derive(Clone)]
pub struct ResPack {
    pub path: PathBuf,
    pub kind: PackKind,
    pub id: String,
    pub version: u32,
    pub entries: Vec<Entry>,
    header: Vec<u8>,
    data_start: u64,
    cipher: XChaCha20Poly1305,
}

impl std::fmt::Debug for ResPack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResPack")
            .field("path", &self.path)
            .field("kind", &self.kind)
            .field("id", &self.id)
            .field("version", &self.version)
            .field("entries", &self.entries.len())
            .finish()
    }
}

fn header_bytes(kind: PackKind, id: &str, version: u32, count: u32, nonce: &[u8; NONCE_LEN]) -> Vec<u8> {
    let mut h = Vec::with_capacity(48 + id.len());
    h.extend_from_slice(MAGIC);
    h.extend_from_slice(&FORMAT.to_le_bytes());
    h.push(kind.byte());
    h.push(id.len() as u8);
    h.extend_from_slice(id.as_bytes());
    h.extend_from_slice(&version.to_le_bytes());
    h.extend_from_slice(&count.to_le_bytes());
    h.extend_from_slice(nonce);
    h
}

fn entry_aad(header: &[u8], index: u32, path: &str) -> Vec<u8> {
    let mut a = Vec::with_capacity(header.len() + 4 + path.len());
    a.extend_from_slice(header);
    a.extend_from_slice(&index.to_le_bytes());
    a.extend_from_slice(path.as_bytes());
    a
}

fn read_exact_or_truncated(f: &mut impl Read, buf: &mut [u8]) -> Result<(), RespackError> {
    f.read_exact(buf).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            RespackError::Truncated
        } else {
            e.into()
        }
    })
}

/// Cheap header peek (no key needed): kind, id, version. For listings.
pub fn peek(path: &Path) -> Result<(PackKind, String, u32), RespackError> {
    let mut f = File::open(path)?;
    let (kind, id, version, _, _) = read_header(&mut f)?;
    Ok((kind, id, version))
}

/// → (kind, id, version, count, header bytes)
fn read_header(f: &mut File) -> Result<(PackKind, String, u32, u32, Vec<u8>), RespackError> {
    let mut fixed = [0u8; 10];
    read_exact_or_truncated(f, &mut fixed)?;
    if &fixed[..6] != MAGIC {
        return Err(RespackError::BadMagic);
    }
    let format = u16::from_le_bytes([fixed[6], fixed[7]]);
    if format != FORMAT {
        return Err(RespackError::UnsupportedFormat(format));
    }
    let kind = PackKind::from_byte(fixed[8])?;
    let mut id = vec![0u8; fixed[9] as usize];
    read_exact_or_truncated(f, &mut id)?;
    let id = String::from_utf8(id).map_err(|e| RespackError::BadId(e.to_string()))?;
    if !valid_id(&id) {
        return Err(RespackError::BadId(id));
    }
    let mut rest = [0u8; 8 + NONCE_LEN];
    read_exact_or_truncated(f, &mut rest)?;
    let version = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
    let count = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]);
    let mut header = fixed.to_vec();
    header.extend_from_slice(id.as_bytes());
    header.extend_from_slice(&rest);
    Ok((kind, id, version, count, header))
}

impl ResPack {
    /// Open a distributable pack (core / folder). Local caches are rejected.
    pub fn open(path: &Path) -> Result<Self, RespackError> {
        Self::open_inner(path, None, false)
    }

    /// Open the machine-bound local cache with the install secret.
    pub fn open_local_cache(path: &Path, secret: &[u8; 32]) -> Result<Self, RespackError> {
        Self::open_inner(path, Some(secret), true)
    }

    fn open_inner(path: &Path, secret: Option<&[u8; 32]>, want_cache: bool) -> Result<Self, RespackError> {
        let mut f = File::open(path)?;
        let file_len = f.metadata()?.len();
        let (kind, id, version, count, header) = read_header(&mut f)?;
        match (want_cache, kind) {
            (false, PackKind::LocalCache) => {
                return Err(RespackError::KindMismatch { expected: "core|folder", found: kind });
            }
            (true, k) if k != PackKind::LocalCache => {
                return Err(RespackError::KindMismatch { expected: "local_cache", found: kind });
            }
            _ => {}
        }
        let cipher = XChaCha20Poly1305::new(&derive_key(kind, secret)?);
        let nonce: [u8; NONCE_LEN] =
            header[header.len() - NONCE_LEN..].try_into().map_err(|_| RespackError::Truncated)?;
        let mut len = [0u8; 4];
        read_exact_or_truncated(&mut f, &mut len)?;
        let index_len = u32::from_le_bytes(len);
        if index_len > MAX_INDEX || (index_len as u64) < TAG_LEN {
            return Err(RespackError::Truncated);
        }
        let data_start = header.len() as u64 + 4 + index_len as u64;
        if data_start > file_len {
            return Err(RespackError::Truncated);
        }
        let mut ct = vec![0u8; index_len as usize];
        read_exact_or_truncated(&mut f, &mut ct)?;
        let split = ct.len() - TAG_LEN as usize;
        let tag = Tag::clone_from_slice(&ct[split..]);
        ct.truncate(split);
        cipher
            .decrypt_in_place_detached(XNonce::from_slice(&nonce), &header, &mut ct, &tag)
            .map_err(|_| RespackError::HeaderAuth)?;
        let rows: Vec<IndexRow> = serde_json::from_slice(&ct).map_err(|e| RespackError::Index(e.to_string()))?;
        if rows.len() != count as usize {
            return Err(RespackError::Index(format!("{} rows, header says {count}", rows.len())));
        }
        let data_len = file_len - data_start;
        let mut entries = Vec::with_capacity(rows.len());
        for r in rows {
            if r.l < TAG_LEN || r.o.checked_add(r.l).is_none_or(|end| end > data_len) {
                return Err(RespackError::Truncated);
            }
            entries.push(Entry { path: r.p, offset: r.o, len: r.l, nonce: r.n });
        }
        Ok(Self { path: path.to_path_buf(), kind, id, version, entries, header, data_start, cipher })
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.path == path)
    }

    /// Total plain bytes stored.
    pub fn plain_bytes(&self) -> u64 {
        self.entries.iter().map(Entry::plain_len).sum()
    }

    /// Decrypt entry `i` (authenticated against header, slot and path).
    pub fn read(&self, i: usize) -> Result<Vec<u8>, RespackError> {
        let e = self.entries.get(i).ok_or_else(|| RespackError::NotFound(format!("#{i}")))?;
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.data_start + e.offset))?;
        let mut buf = vec![0u8; e.len as usize];
        read_exact_or_truncated(&mut f, &mut buf)?;
        let split = buf.len() - TAG_LEN as usize;
        let tag = Tag::clone_from_slice(&buf[split..]);
        buf.truncate(split);
        let aad = entry_aad(&self.header, i as u32, &e.path);
        self.cipher
            .decrypt_in_place_detached(XNonce::from_slice(&e.nonce), &aad, &mut buf, &tag)
            .map_err(|_| RespackError::EntryAuth(e.path.clone()))?;
        Ok(buf)
    }

    pub fn read_path(&self, path: &str) -> Result<Vec<u8>, RespackError> {
        let i = self.find(path).ok_or_else(|| RespackError::NotFound(path.to_string()))?;
        self.read(i)
    }

    /// Authenticate every entry (`vibe-pack verify`, post-download check).
    pub fn verify_all(&self) -> Result<(), RespackError> {
        for i in 0..self.entries.len() {
            self.read(i)?;
        }
        Ok(())
    }
}

/// What to write: pack identity + `(entry path, plain length)` list; the bytes
/// come from a callback so large packs are encrypted one entry at a time.
pub struct PackSpec<'a> {
    pub kind: PackKind,
    pub id: &'a str,
    pub version: u32,
}

/// Write a distributable pack (core / folder). `fetch(i)` returns entry `i`.
pub fn write_pack<F>(out: &Path, spec: &PackSpec<'_>, items: &[(String, u64)], fetch: F) -> Result<(), RespackError>
where
    F: FnMut(usize) -> Result<Vec<u8>, RespackError>,
{
    if !spec.kind.distributable() {
        return Err(RespackError::KindMismatch { expected: "core|folder", found: spec.kind });
    }
    write_inner(out, spec, None, items, fetch)
}

/// Write the machine-bound local cache. `file_name` must be a bare file name;
/// the cache always lands directly in `data_dir` (never under `assets/`).
pub fn write_local_cache<F>(
    data_dir: &Path,
    file_name: &str,
    id: &str,
    version: u32,
    secret: &[u8; 32],
    items: &[(String, u64)],
    fetch: F,
) -> Result<PathBuf, RespackError>
where
    F: FnMut(usize) -> Result<Vec<u8>, RespackError>,
{
    let bare = Path::new(file_name).file_name().is_some_and(|n| n == file_name)
        && !file_name.contains(['/', '\\', ':'])
        && file_name != ".."
        && file_name != ".";
    if !bare {
        return Err(RespackError::OutsideDataDir(file_name.to_string()));
    }
    let out = data_dir.join(file_name);
    write_inner(&out, &PackSpec { kind: PackKind::LocalCache, id, version }, Some(secret), items, fetch)?;
    Ok(out)
}

fn write_inner<F>(
    out: &Path,
    spec: &PackSpec<'_>,
    secret: Option<&[u8; 32]>,
    items: &[(String, u64)],
    mut fetch: F,
) -> Result<(), RespackError>
where
    F: FnMut(usize) -> Result<Vec<u8>, RespackError>,
{
    if !valid_id(spec.id) {
        return Err(RespackError::BadId(spec.id.to_string()));
    }
    let count = u32::try_from(items.len()).map_err(|_| RespackError::Build("too many entries".into()))?;
    let cipher = XChaCha20Poly1305::new(&derive_key(spec.kind, secret)?);
    let mut rng = rand::rngs::OsRng;
    let mut index_nonce = [0u8; NONCE_LEN];
    rng.fill_bytes(&mut index_nonce);
    let header = header_bytes(spec.kind, spec.id, spec.version, count, &index_nonce);
    let mut rows = Vec::with_capacity(items.len());
    let mut offset = 0u64;
    for (path, len) in items {
        let mut n = [0u8; NONCE_LEN];
        rng.fill_bytes(&mut n);
        rows.push(IndexRow { p: path.clone(), o: offset, l: len + TAG_LEN, n });
        offset += len + TAG_LEN;
    }
    let mut index = serde_json::to_vec(&rows).map_err(|e| RespackError::Index(e.to_string()))?;
    let tag = cipher
        .encrypt_in_place_detached(XNonce::from_slice(&index_nonce), &header, &mut index)
        .map_err(|_| RespackError::Build("index encryption".into()))?;
    index.extend_from_slice(&tag);
    let index_len = u32::try_from(index.len()).map_err(|_| RespackError::Build("index too large".into()))?;

    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = out.with_extension(format!("{EXT}.tmp"));
    let res = (|| -> Result<(), RespackError> {
        let mut f = std::io::BufWriter::new(File::create(&tmp)?);
        f.write_all(&header)?;
        f.write_all(&index_len.to_le_bytes())?;
        f.write_all(&index)?;
        for (i, row) in rows.iter().enumerate() {
            let mut data = fetch(i)?;
            if data.len() as u64 + TAG_LEN != row.l {
                return Err(RespackError::Build(format!("'{}' changed size while packing", row.p)));
            }
            let aad = entry_aad(&header, i as u32, &row.p);
            let tag = cipher
                .encrypt_in_place_detached(XNonce::from_slice(&row.n), &aad, &mut data)
                .map_err(|_| RespackError::Build("entry encryption".into()))?;
            f.write_all(&data)?;
            f.write_all(&tag)?;
        }
        f.flush()?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, out)?;
    Ok(())
}

/// Convenience for small in-memory packs (tests, tools).
pub fn write_pack_from_memory(
    out: &Path,
    spec: &PackSpec<'_>,
    files: &[(String, Vec<u8>)],
) -> Result<(), RespackError> {
    let items: Vec<(String, u64)> = files.iter().map(|(p, b)| (p.clone(), b.len() as u64)).collect();
    write_pack(out, spec, &items, |i| Ok(files[i].1.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vibe_respack_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample_pack(dir: &Path) -> PathBuf {
        let out = dir.join("core.irdpak");
        let files =
            vec![("rain_1.mp3".to_string(), b"hello rain".to_vec()), ("wind_1.wav".to_string(), vec![7u8; 5000])];
        write_pack_from_memory(&out, &PackSpec { kind: PackKind::Core, id: "core", version: 3 }, &files).unwrap();
        out
    }

    #[test]
    fn roundtrip_and_no_plaintext_on_disk() {
        let d = tmp("rt");
        let out = sample_pack(&d);
        let p = ResPack::open(&out).unwrap();
        assert_eq!((p.kind, p.id.as_str(), p.version, p.entries.len()), (PackKind::Core, "core", 3, 2));
        assert_eq!(p.read_path("rain_1.mp3").unwrap(), b"hello rain");
        assert_eq!(p.read_path("wind_1.wav").unwrap(), vec![7u8; 5000]);
        assert_eq!(p.plain_bytes(), 5010);
        p.verify_all().unwrap();
        let raw = std::fs::read(&out).unwrap();
        assert!(!raw.windows(10).any(|w| w == b"hello rain"), "entry bytes are encrypted");
        assert!(!raw.windows(10).any(|w| w == b"rain_1.mp3"), "the index is encrypted too");
        assert_eq!(peek(&out).unwrap(), (PackKind::Core, "core".to_string(), 3));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tampered_header_byte_is_rejected_by_header_check() {
        let d = tmp("hdr");
        let out = sample_pack(&d);
        let mut raw = std::fs::read(&out).unwrap();
        // version field: magic 6 + format 2 + kind 1 + id_len 1 + "core" 4 = 14
        raw[14] ^= 0x01;
        std::fs::write(&out, &raw).unwrap();
        assert!(matches!(ResPack::open(&out), Err(RespackError::HeaderAuth)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tampered_entry_byte_fails_only_that_entry() {
        let d = tmp("ent");
        let out = sample_pack(&d);
        let mut raw = std::fs::read(&out).unwrap();
        let last = raw.len() - 30; // inside the last entry ciphertext
        raw[last] ^= 0x80;
        std::fs::write(&out, &raw).unwrap();
        let p = ResPack::open(&out).unwrap();
        assert_eq!(p.read_path("rain_1.mp3").unwrap(), b"hello rain");
        assert!(matches!(p.read_path("wind_1.wav"), Err(RespackError::EntryAuth(_))));
        assert!(p.verify_all().is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wrong_magic_format_and_truncation_are_rejected() {
        let d = tmp("magic");
        let out = sample_pack(&d);
        let raw = std::fs::read(&out).unwrap();
        let f = d.join("x.irdpak");
        let mut m = raw.clone();
        m[0] = b'X';
        std::fs::write(&f, &m).unwrap();
        assert!(matches!(ResPack::open(&f), Err(RespackError::BadMagic)));
        let mut v = raw.clone();
        v[6] = 9;
        std::fs::write(&f, &v).unwrap();
        assert!(matches!(ResPack::open(&f), Err(RespackError::UnsupportedFormat(9))));
        std::fs::write(&f, &raw[..raw.len() - 100]).unwrap();
        assert!(matches!(ResPack::open(&f), Err(RespackError::Truncated)));
        std::fs::write(&f, &raw[..20]).unwrap();
        assert!(matches!(ResPack::open(&f), Err(RespackError::Truncated)));
        std::fs::write(&f, b"ID3\x04 an mp3").unwrap();
        assert!(matches!(ResPack::open(&f), Err(RespackError::BadMagic)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn local_cache_is_machine_bound_and_never_distributable() {
        let d = tmp("cache");
        let secret = load_or_create_secret(&d).unwrap();
        assert_eq!(load_or_create_secret(&d).unwrap(), secret, "secret is stable");
        let items = vec![("a".to_string(), 3u64)];
        // distributable writer refuses the cache kind; cache writer refuses paths
        let spec = PackSpec { kind: PackKind::LocalCache, id: "user", version: 1 };
        assert!(matches!(
            write_pack(&d.join("c.irdpak"), &spec, &items, |_| Ok(vec![1, 2, 3])),
            Err(RespackError::KindMismatch { .. })
        ));
        for bad in ["../assets/x.irdpak", "sub/x.irdpak", "C:\\x.irdpak", ".."] {
            let r = write_local_cache(&d, bad, "user", 1, &secret, &items, |_| Ok(vec![1, 2, 3]));
            assert!(matches!(r, Err(RespackError::OutsideDataDir(_))), "{bad}");
        }
        let out =
            write_local_cache(&d, "user_cache.irdpak", "user", 1, &secret, &items, |_| Ok(vec![1, 2, 3])).unwrap();
        assert_eq!(out.parent(), Some(d.as_path()));
        // assets/updater loaders reject it; another install's secret cannot read it
        assert!(matches!(ResPack::open(&out), Err(RespackError::KindMismatch { .. })));
        assert_eq!(ResPack::open_local_cache(&out, &secret).unwrap().read(0).unwrap(), vec![1, 2, 3]);
        assert!(matches!(ResPack::open_local_cache(&out, &[0u8; 32]), Err(RespackError::HeaderAuth)));
        // and a distributable pack is not accepted as a cache
        let core = sample_pack(&d);
        assert!(matches!(ResPack::open_local_cache(&core, &secret), Err(RespackError::KindMismatch { .. })));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ids_are_sanitized() {
        assert!(valid_id("core") && valid_id("auextra-2_b"));
        for bad in ["", "Core", "../x", "a/b", "a b", "очень", &"x".repeat(33)] {
            assert!(!valid_id(bad), "{bad}");
        }
        let d = tmp("id");
        let r = write_pack_from_memory(
            &d.join("x.irdpak"),
            &PackSpec { kind: PackKind::Core, id: "../evil", version: 1 },
            &[],
        );
        assert!(matches!(r, Err(RespackError::BadId(_))));
        let _ = std::fs::remove_dir_all(&d);
    }
}

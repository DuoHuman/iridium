//! vibe-pack — build / verify / list encrypted resource packs (`*.irdpak`).
//! Developer tool (en only, like vibe-play). spec://vibe#resource-packs
//!
//!   vibe-pack build      --manifest assets/primitives.toml --sounds assets/sounds --out assets/core.irdpak --version N [--id core]
//!   vibe-pack build-user --dir <folder of pack folders> --packs assets/packs.toml --out assets/auextra.irdpak --version N [--id auextra]
//!   vibe-pack verify <file.irdpak>
//!   vibe-pack list   <file.irdpak>

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use vibe_engine::library::PRIMITIVE_EXT;
use vibe_engine::resources::{ART_DIRS, ART_PREFIX, META_FILES, META_PREFIX};
use vibe_engine::respack::{self, PackKind, PackSpec, ResPack};
use vibe_engine::{scan_user_dirs, Manifest, PackFile};

const USAGE: &str = "\
usage:
  vibe-pack build      --manifest FILE --sounds DIR --out FILE --version N [--id core] [--no-meta]
                       (embeds primitives/packs/presets/worlds.toml next to the manifest as meta/…, and covers/ as art/covers/…)
  vibe-pack build-user --dir DIR --packs FILE --out FILE --version N [--id auextra]
  vibe-pack verify FILE
  vibe-pack list   FILE";

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn need(args: &[String], name: &str) -> Result<String, String> {
    opt(args, name).ok_or_else(|| format!("missing {name}\n{USAGE}"))
}

fn version(args: &[String]) -> Result<u32, String> {
    need(args, "--version")?.parse::<u32>().map_err(|e| format!("--version: {e}"))
}

/// Write `files` (entry path → source file) as a pack, streaming one file at a time.
fn write(out: &Path, kind: PackKind, id: &str, ver: u32, files: &[(String, PathBuf)]) -> Result<(), String> {
    let mut items = Vec::with_capacity(files.len());
    for (name, src) in files {
        let len = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?.len();
        items.push((name.clone(), len));
    }
    respack::write_pack(out, &PackSpec { kind, id, version: ver }, &items, |i| Ok(std::fs::read(&files[i].1)?))
        .map_err(|e| e.to_string())?;
    let p = ResPack::open(out).map_err(|e| format!("written pack does not open: {e}"))?;
    p.verify_all().map_err(|e| format!("written pack does not verify: {e}"))?;
    let mb = p.plain_bytes() as f64 / (1u64 << 20) as f64;
    println!("{}: {} '{}' v{} — {} entries, {mb:.1} MB", out.display(), kind.key(), id, ver, p.entries.len());
    Ok(())
}

fn build(args: &[String]) -> Result<(), String> {
    let manifest_path = PathBuf::from(need(args, "--manifest")?);
    let manifest = Manifest::load(&manifest_path).map_err(|e| e.to_string())?;
    let sounds = PathBuf::from(need(args, "--sounds")?);
    let out = PathBuf::from(need(args, "--out")?);
    let id = opt(args, "--id").unwrap_or_else(|| "core".into());
    let mut files = Vec::new();
    let mut missing = 0;
    for p in &manifest.primitives {
        for n in 1..=p.variants.max(1) {
            match PRIMITIVE_EXT.iter().map(|ext| format!("{}_{n}.{ext}", p.id)).find(|f| sounds.join(f).exists()) {
                Some(name) => files.push((name.clone(), sounds.join(name))),
                None => missing += 1,
            }
        }
    }
    if files.is_empty() {
        return Err(format!("no sound files of the manifest found in {}", sounds.display()));
    }
    // manifests + presets ride along encrypted (the loose copies are dev-only)
    if !args.iter().any(|a| a == "--no-meta") {
        let dir = manifest_path.parent().unwrap_or(Path::new("."));
        for name in META_FILES {
            let src = if name == "primitives.toml" { manifest_path.clone() } else { dir.join(name) };
            if src.exists() {
                files.push((format!("{META_PREFIX}{name}"), src));
            }
        }
        // artwork (covers, scenes, card art) rides along encrypted too
        for d in ART_DIRS {
            let root = dir.join(d);
            let mut art = Vec::new();
            collect_files(&root, &mut art);
            art.sort();
            for p in art {
                if let Ok(rel) = p.strip_prefix(dir) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    files.push((format!("{ART_PREFIX}{rel}"), p));
                }
            }
        }
    }
    if missing > 0 {
        println!("note: {missing} variants listed in the manifest have no file (skipped)");
    }
    write(&out, PackKind::Core, &id, version(args)?, &files)
}

/// Every regular file under dir, recursively (missing dir = nothing).
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

/// Folders routed exactly like `Library::add_user_sounds_with`; only files the
/// packs.toml rules recognise are packed (unmatched ones would be ★ categories).
fn build_user(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(need(args, "--dir")?);
    let packs = PackFile::load(Path::new(&need(args, "--packs")?)).map_err(|e| e.to_string())?;
    let out = PathBuf::from(need(args, "--out")?);
    let id = opt(args, "--id").unwrap_or_else(|| "auextra".into());
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut per_cat: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped = 0;
    for (folder, paths) in scan_user_dirs(std::slice::from_ref(&dir)) {
        let base = dir.join(&folder);
        for f in paths {
            let stem = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let Some(t) = packs.classify(&folder, &stem) else {
                skipped += 1;
                continue;
            };
            let rel = f.strip_prefix(&base).unwrap_or(&f);
            let rel = if rel.is_absolute() { Path::new(f.file_name().unwrap_or_default()) } else { rel };
            let name = format!("{folder}/{}", rel.to_string_lossy().replace('\\', "/"));
            if files.iter().any(|(n, _)| *n == name) {
                println!("note: duplicate entry {name} skipped");
                continue;
            }
            *per_cat.entry(t.category).or_default() += 1;
            files.push((name, f));
        }
    }
    if files.is_empty() {
        return Err(format!("no files in {} match the packs.toml rules", dir.display()));
    }
    for (c, n) in &per_cat {
        println!("  {c}: {n}");
    }
    println!("{} files mapped, {skipped} unrecognised (not packed)", files.len());
    write(&out, PackKind::Folder, &id, version(args)?, &files)
}

fn open(args: &[String]) -> Result<ResPack, String> {
    let path = args.get(1).ok_or_else(|| USAGE.to_string())?;
    ResPack::open(Path::new(path)).map_err(|e| format!("{path}: {e}"))
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("build") => build(args),
        Some("build-user") => build_user(args),
        Some("verify") => {
            let p = open(args)?;
            p.verify_all().map_err(|e| e.to_string())?;
            println!("ok: {} '{}' v{}, {} entries authenticated", p.kind.key(), p.id, p.version, p.entries.len());
            Ok(())
        }
        Some("list") => {
            let p = open(args)?;
            println!("{} '{}' v{} ({} entries)", p.kind.key(), p.id, p.version, p.entries.len());
            for e in &p.entries {
                println!("{:>10}  {}", e.plain_len(), e.path);
            }
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

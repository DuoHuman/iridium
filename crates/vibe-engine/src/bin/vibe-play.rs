//! vibe-play — developer console for the DH Vibe engine (live tweaking).
//! Not the end-user UI (that one is Slint + i18n, roadmap step 4).
//!
//!   vibe-play [--seed N] [--sounds DIR] [--manifest FILE] [--user-dir DIR] [--exec "cmd; cmd"]
//!   vibe-play --render out.wav --secs 60 [--exec "..."]   # offline, no device

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;
use vibe_engine::{
    builtin_moods, Bus, Command, Engine, Kind, Library, Manifest, Mixer, Mode, Param, TimeOfDay, MAX_MOODS,
};

const HELP: &str = "\
commands:
  mood calm                     single mood     | mood calm=0.6 dark=0.4  blend
  moods                         list moods
  set <param> <0..1>            override param  | unset <param> | unset all
  params                        show live (smoothed) values
  act <category> <0..1>         sample activity | cats  list categories
  fire <primitive_id>           trigger an event now | prims  list loaded primitives
  tod dawn|day|dusk|night       time of day (gates primitives)
  mode full|samples|synth       ambient + sounds / sounds only / ambient only
  dist <near> <far>             event distance range 0..1
  animate <depth> <rate>        random-walk depth 0..1, rate 0..2
  master|synth|samples <0..1.5> bus levels
  status                        peaks, events
  help | quit
params: brightness density warmth space decay tape wow noise_color bloom drone pad modal noise_bed";

struct Ctx {
    categories: Vec<String>,
    prims: Vec<(String, usize, Kind)>,
}

fn parse(line: &str, ctx: &Ctx) -> Result<Vec<Command>, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let num = |i: usize| -> Result<f32, String> {
        words.get(i).ok_or("missing value")?.parse::<f32>().map_err(|e| e.to_string())
    };
    let moods = builtin_moods();
    let mood_idx = |k: &str| moods.iter().position(|m| m.key == k).ok_or(format!("unknown mood '{k}'"));
    match words.first().copied() {
        Some("mood") => {
            let mut w = [0.0f32; MAX_MOODS];
            for item in &words[1..] {
                let (k, v) = item.split_once('=').unwrap_or((item, "1"));
                w[mood_idx(k)?] = v.parse::<f32>().map_err(|e| e.to_string())?;
            }
            if w.iter().all(|v| *v <= 0.0) {
                return Err("give at least one mood".into());
            }
            Ok(vec![Command::SetMoodWeights(w)])
        }
        Some("set") => {
            let p = words.get(1).and_then(|k| Param::from_key(k)).ok_or("unknown param")?;
            Ok(vec![Command::SetParam { param: p, value: Some(num(2)?) }])
        }
        Some("unset") => match words.get(1).copied() {
            Some("all") => Ok(Param::ALL.iter().map(|p| Command::SetParam { param: *p, value: None }).collect()),
            Some(k) => {
                let p = Param::from_key(k).ok_or("unknown param")?;
                Ok(vec![Command::SetParam { param: p, value: None }])
            }
            None => Err("unset <param>|all".into()),
        },
        Some("act") => {
            let name = words.get(1).ok_or("act <category> <value>")?;
            let category = ctx.categories.iter().position(|c| c == name).ok_or(format!("unknown category '{name}'"))?;
            Ok(vec![Command::SetActivity { category, value: num(2)? }])
        }
        Some("fire") => {
            let id = words.get(1).ok_or("fire <primitive_id>")?;
            let primitive = ctx.prims.iter().position(|p| p.0 == *id).ok_or(format!("'{id}' not loaded"))?;
            Ok(vec![Command::Trigger { primitive }])
        }
        Some("tod") => {
            let t = words.get(1).and_then(|k| TimeOfDay::from_key(k)).ok_or("tod dawn|day|dusk|night")?;
            Ok(vec![Command::SetTimeOfDay(t)])
        }
        Some("dist") => Ok(vec![Command::SetDistance { near: num(1)?, far: num(2)? }]),
        Some("mode") => {
            let m = words.get(1).and_then(|k| Mode::from_key(k)).ok_or("mode full|samples|synth")?;
            Ok(vec![Command::SetMode(m)])
        }
        Some("animate") => Ok(vec![Command::SetAnimate { depth: num(1)?, rate: num(2)? }]),
        Some(b @ ("master" | "synth" | "samples")) => {
            let bus = match b {
                "master" => Bus::Master,
                "synth" => Bus::Synth,
                _ => Bus::Samples,
            };
            Ok(vec![Command::SetLevel { bus, value: num(1)? }])
        }
        Some(other) => Err(format!("unknown command '{other}' (help)")),
        None => Ok(vec![]),
    }
}

fn default_assets() -> PathBuf {
    let local = PathBuf::from("assets");
    if local.join("primitives.toml").exists() {
        return local;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn main() {
    tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
    ).init();
    let args: Vec<String> = std::env::args().collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let assets = default_assets();
    let manifest_path = opt("--manifest").map(PathBuf::from).unwrap_or_else(|| assets.join("primitives.toml"));
    let sounds = opt("--sounds").map(PathBuf::from).unwrap_or_else(|| assets.join("sounds"));
    let seed = opt("--seed").and_then(|s| s.parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs())
    });
    let exec = opt("--exec").unwrap_or_default();

    let library = match Manifest::load(&manifest_path) {
        Ok(m) => Library::load(&m, &sounds),
        Err(e) => {
            eprintln!("manifest {}: {e} — running synth only", manifest_path.display());
            Library::default()
        }
    };
    let mut library = library;
    if let Some(dir) = opt("--user-dir") {
        let t = std::time::Instant::now();
        let groups = vibe_engine::scan_user_dirs(&[PathBuf::from(dir)]);
        let packs = vibe_engine::PackFile::load(&assets.join("packs.toml")).ok();
        let st = library.add_user_sounds_with(&groups, packs.as_ref());
        println!(
            "user sounds: {} ★ categories, {} merged pack files, {} files, {} MB in {:.1}s",
            st.categories,
            st.pack_files,
            st.files,
            st.bytes / (1 << 20),
            t.elapsed().as_secs_f32()
        );
    }
    let ctx = Ctx {
        categories: library.categories.clone(),
        prims: library.primitives.iter().map(|p| (p.id.clone(), p.category, p.kind)).collect(),
    };
    println!("seed {seed}; loaded {} primitives from {}", ctx.prims.len(), sounds.display());

    let initial: Vec<Command> = exec
        .split(';')
        .filter_map(|c| match parse(c, &ctx) {
            Ok(v) => Some(v),
            Err(e) => {
                eprintln!("--exec '{}': {e}", c.trim());
                None
            }
        })
        .flatten()
        .collect();

    // Offline render mode.
    if let Some(out) = opt("--render") {
        let secs: f32 = opt("--secs").and_then(|s| s.parse().ok()).unwrap_or(60.0);
        let sr = 48_000u32;
        let mut mixer = Mixer::new(library, sr as f32, seed);
        initial.into_iter().for_each(|c| mixer.handle(c));
        let mut buf = vec![0.0f32; (secs * sr as f32) as usize * 2];
        mixer.render(&mut buf);
        let peak = buf.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        let rms = (buf.iter().map(|v| v * v).sum::<f32>() / buf.len().max(1) as f32).sqrt();
        match vibe_engine::wav::write_f32_stereo(std::path::Path::new(&out), sr, &buf) {
            Ok(()) => println!(
                "wrote {out}: {secs}s, peak {:.1} dBFS, rms {:.1} dBFS, events {}",
                20.0 * peak.max(1e-9).log10(),
                20.0 * rms.max(1e-9).log10(),
                mixer.telemetry().events_total.load(std::sync::atomic::Ordering::Relaxed)
            ),
            Err(e) => eprintln!("write {out}: {e}"),
        }
        return;
    }

    let mut engine = match Engine::start(library, seed) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for c in initial {
        let _ = engine.send(c);
    }
    println!("playing at {} Hz. type 'help'.", engine.sample_rate);

    let stdin = std::io::stdin();
    loop {
        print!("vibe> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let line = line.trim();
        match line {
            "quit" | "exit" | "q" => break,
            "help" | "?" => println!("{HELP}"),
            "moods" => {
                for m in &engine.moods {
                    println!("  {:9} root {:6.1} Hz  {:?}", m.key, m.root_hz, m.scale);
                }
            }
            "cats" => {
                for (i, c) in ctx.categories.iter().enumerate() {
                    let n = ctx.prims.iter().filter(|p| p.1 == i).count();
                    println!("  {c:14} {}", if n > 0 { format!("{n} loaded") } else { "— (no files)".into() });
                }
            }
            "prims" => {
                for (id, cat, kind) in &ctx.prims {
                    println!("  {id:18} {:?} [{}]", kind, ctx.categories[*cat]);
                }
            }
            "params" => {
                let t = engine.telemetry();
                println!("  root {:.1} Hz", t.root_hz());
                for p in Param::ALL {
                    let v = t.param(p);
                    println!("  {:12} {:.2} {}", p.key(), v, "#".repeat((v * 30.0) as usize));
                }
            }
            "status" => {
                let t = engine.telemetry();
                let (l, r) = t.peaks();
                let last = t.last_event.load(std::sync::atomic::Ordering::Relaxed) as usize;
                println!(
                    "  peak L {:.1} R {:.1} dBFS | events active {} total {} | last {}",
                    20.0 * l.max(1e-9).log10(),
                    20.0 * r.max(1e-9).log10(),
                    t.active_events.load(std::sync::atomic::Ordering::Relaxed),
                    t.events_total.load(std::sync::atomic::Ordering::Relaxed),
                    if last > 0 { ctx.prims.get(last - 1).map_or("?", |p| p.0.as_str()) } else { "-" }
                );
            }
            _ => match parse(line, &ctx) {
                Ok(cmds) => {
                    for c in cmds {
                        if let Err(e) = engine.send(c) {
                            eprintln!("{e}");
                        }
                    }
                }
                Err(e) => eprintln!("{e}"),
            },
        }
    }
    let _ = engine.send(Command::SetLevel { bus: Bus::Master, value: 0.0 });
    std::thread::sleep(Duration::from_millis(150));
}

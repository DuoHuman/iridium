//! Presets, smooth preset morphing and procedural preset generation.
//! spec://vibe#presets
//!
//! The [`Director`] runs on the UI/control side (allocation allowed) and turns
//! user actions, preset changes and auto-evolve into [`Command`]s for the
//! audio thread. It is the single source of truth for "current state", so the
//! UI can display it and save it as a preset.

use crate::error::VibeError;
use crate::i18n::{self, Lang};
use crate::library::{Kind, Library, TimeOfDay};
use crate::mixer::Command;
use crate::params::{blend, Mode, Mood, MoodWeights, Param, MAX_MOODS, PARAM_COUNT};
use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

// ───────────────────────────── file format ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name_en: String,
    pub name_ru: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_of_day: Option<TimeOfDay>,
    /// mood key → weight
    #[serde(default)]
    pub moods: BTreeMap<String, f32>,
    /// param key → value (overrides of the mood blend)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, f32>,
    /// category → activity
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub activity: BTreeMap<String, f32>,
    /// [depth, rate]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animate: Option<[f32; 2]>,
    /// [near, far]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<[f32; 2]>,
    /// 0..1 self-variation of the scene (default 0.5)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variety: Option<f32>,
    /// Categories that must have sounds for this preset to be offered
    /// (e.g. presets built on an optional user sound pack).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
}

impl Preset {
    pub fn name(&self, lang: Lang) -> &str {
        match lang {
            Lang::En => &self.name_en,
            Lang::Ru => &self.name_ru,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PresetFile {
    #[serde(rename = "preset", default)]
    pub presets: Vec<Preset>,
}

impl PresetFile {
    pub fn parse(text: &str) -> Result<Self, VibeError> {
        toml::from_str(text).map_err(|e| VibeError::Manifest(format!("presets: {e}")))
    }
    pub fn load(path: &Path) -> Result<Self, VibeError> {
        Self::parse(&std::fs::read_to_string(path)?)
    }
    pub fn to_toml(&self) -> Result<String, VibeError> {
        toml::to_string_pretty(self).map_err(|e| VibeError::Manifest(format!("presets: {e}")))
    }
    pub fn save(&self, path: &Path) -> Result<(), VibeError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_toml()?)?;
        Ok(())
    }
}

// ───────────────────────────── state ─────────────────────────────

/// Complete engine state as the UI sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub mode: Mode,
    pub weights: MoodWeights,
    pub overrides: [Option<f32>; PARAM_COUNT],
    pub animate: [f32; 2],
    /// per category index
    pub activity: Vec<f32>,
    pub tod: TimeOfDay,
    pub distance: [f32; 2],
    pub variety: f32,
}

impl Target {
    pub fn default_for(categories: usize) -> Self {
        let mut weights = [0.0; MAX_MOODS];
        weights[0] = 1.0;
        Self {
            mode: Mode::Full,
            weights,
            overrides: [None; PARAM_COUNT],
            animate: [0.3, 0.15],
            activity: vec![0.0; categories],
            tod: TimeOfDay::Day,
            distance: [0.1, 0.8],
            variety: 0.5,
        }
    }

    /// Resolve a preset against the loaded moods and categories. Unknown keys are ignored.
    pub fn from_preset(p: &Preset, moods: &[Mood], categories: &[String]) -> Self {
        let mut t = Self::default_for(categories.len());
        let mut w = [0.0; MAX_MOODS];
        for (k, v) in &p.moods {
            if let Some(i) = moods.iter().position(|m| m.key == k) {
                if i < MAX_MOODS {
                    w[i] = v.max(0.0);
                }
            }
        }
        if w.iter().any(|v| *v > 0.0) {
            t.weights = w;
        }
        for (k, v) in &p.params {
            if let Some(param) = Param::from_key(k) {
                t.overrides[param.idx()] = Some(v.clamp(0.0, 1.0));
            }
        }
        for (k, v) in &p.activity {
            if let Some(i) = categories.iter().position(|c| c == k) {
                t.activity[i] = v.clamp(0.0, 1.0);
            }
        }
        t.mode = p.mode;
        if let Some(tod) = p.time_of_day {
            if tod != TimeOfDay::Any {
                t.tod = tod;
            }
        }
        if let Some(a) = p.animate {
            t.animate = a;
        }
        if let Some(d) = p.distance {
            t.distance = d;
        }
        if let Some(v) = p.variety {
            t.variety = v.clamp(0.0, 1.0);
        }
        t
    }

    pub fn to_preset(&self, id: &str, name_en: &str, name_ru: &str, moods: &[Mood], categories: &[String]) -> Preset {
        let round = |v: f32| (v * 1000.0).round() / 1000.0;
        Preset {
            id: id.to_string(),
            name_en: name_en.to_string(),
            name_ru: name_ru.to_string(),
            mode: self.mode,
            time_of_day: Some(self.tod),
            moods: moods
                .iter()
                .zip(self.weights.iter())
                .filter(|(_, w)| **w > 0.0)
                .map(|(m, w)| (m.key.to_string(), round(*w)))
                .collect(),
            params: Param::ALL
                .iter()
                .filter_map(|p| self.overrides[p.idx()].map(|v| (p.key().to_string(), round(v))))
                .collect(),
            activity: categories
                .iter()
                .zip(self.activity.iter())
                .filter(|(_, a)| **a > 0.0)
                .map(|(c, a)| (c.clone(), round(*a)))
                .collect(),
            animate: Some(self.animate.map(round)),
            distance: Some(self.distance.map(round)),
            variety: Some(round(self.variety)),
            needs: vec![],
        }
    }

    /// Effective param values: override or mood blend.
    pub fn resolved_params(&self, moods: &[Mood]) -> [f32; PARAM_COUNT] {
        let base = blend(moods, &self.weights).map(|b| b.values).unwrap_or([0.5; PARAM_COUNT]);
        let mut out = base;
        for i in 0..PARAM_COUNT {
            if let Some(v) = self.overrides[i] {
                out[i] = v;
            }
        }
        out
    }

    /// Full command set that puts the engine into this state.
    pub fn commands(&self) -> Vec<Command> {
        let mut c = vec![
            Command::SetMode(self.mode),
            Command::SetMoodWeights(self.weights),
            Command::SetAnimate { depth: self.animate[0], rate: self.animate[1] },
            Command::SetTimeOfDay(self.tod),
            Command::SetDistance { near: self.distance[0], far: self.distance[1] },
            Command::SetVariety(self.variety),
        ];
        for p in Param::ALL {
            c.push(Command::SetParam { param: p, value: self.overrides[p.idx()] });
        }
        for (i, a) in self.activity.iter().enumerate() {
            c.push(Command::SetActivity { category: i, value: *a });
        }
        c
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Interpolated state during a morph (params always concrete).
fn mix_state(from: &Target, to: &Target, moods: &[Mood], s: f32) -> Target {
    let fp = from.resolved_params(moods);
    let tp = to.resolved_params(moods);
    // normalize weights so blending A→B is a straight path
    let norm = |w: &MoodWeights| {
        let sum: f32 = w.iter().map(|v| v.max(0.0)).sum();
        let mut o = *w;
        if sum > 0.0 {
            o.iter_mut().for_each(|v| *v = v.max(0.0) / sum);
        }
        o
    };
    let (fw, tw) = (norm(&from.weights), norm(&to.weights));
    let mut weights = [0.0; MAX_MOODS];
    for i in 0..MAX_MOODS {
        weights[i] = lerp(fw[i], tw[i], s);
    }
    let mut overrides = [None; PARAM_COUNT];
    for i in 0..PARAM_COUNT {
        overrides[i] = Some(lerp(fp[i], tp[i], s));
    }
    Target {
        mode: if s < 0.5 { from.mode } else { to.mode },
        weights,
        overrides,
        animate: [lerp(from.animate[0], to.animate[0], s), lerp(from.animate[1], to.animate[1], s)],
        activity: from.activity.iter().zip(to.activity.iter()).map(|(a, b)| lerp(*a, *b, s)).collect(),
        tod: if s < 0.5 { from.tod } else { to.tod },
        distance: [lerp(from.distance[0], to.distance[0], s), lerp(from.distance[1], to.distance[1], s)],
        variety: lerp(from.variety, to.variety, s),
    }
}

// ───────────────────────────── generator ─────────────────────────────

/// What the generator knows about each category.
#[derive(Clone, Debug)]
pub struct CategoryInfo {
    pub name: String,
    pub has_bed: bool,
    pub has_event: bool,
    pub tod: Vec<TimeOfDay>,
    pub requires: Vec<usize>,
    pub excludes: Vec<usize>,
}

impl CategoryInfo {
    pub fn from_library(lib: &Library) -> Vec<CategoryInfo> {
        let mut out: Vec<CategoryInfo> = lib
            .categories
            .iter()
            .map(|c| CategoryInfo {
                name: c.clone(),
                has_bed: false,
                has_event: false,
                tod: vec![],
                requires: vec![],
                excludes: vec![],
            })
            .collect();
        for p in &lib.primitives {
            let Some(ci) = out.get_mut(p.category) else { continue };
            match p.kind {
                Kind::Bed => ci.has_bed = true,
                Kind::Event => ci.has_event = true,
            }
            for t in TimeOfDay::CYCLE {
                if p.allowed_at(t) && !ci.tod.contains(&t) {
                    ci.tod.push(t);
                }
            }
            for r in &p.requires {
                if !ci.requires.contains(r) {
                    ci.requires.push(*r);
                }
            }
            for e in &p.excludes {
                if !ci.excludes.contains(e) {
                    ci.excludes.push(*e);
                }
            }
        }
        out
    }

    fn available_at(&self, t: TimeOfDay) -> bool {
        (self.has_bed || self.has_event) && self.tod.contains(&t)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GenOptions {
    /// `None` = random.
    pub mode: Option<Mode>,
    pub time_of_day: Option<TimeOfDay>,
}

fn mood_affinity(t: TimeOfDay) -> &'static [&'static str] {
    match t {
        TimeOfDay::Dawn => &["ethereal", "calm", "frozen", "warm"],
        TimeOfDay::Day => &["calm", "warm", "ethereal"],
        TimeOfDay::Dusk => &["warm", "dark", "calm", "night"],
        TimeOfDay::Night | TimeOfDay::Any => &["night", "dark", "frozen", "ethereal"],
    }
}

/// Procedurally generate a coherent preset. Deterministic for a given `seed`.
pub fn generate(seed: u64, moods: &[Mood], cats: &[CategoryInfo], opts: GenOptions) -> Preset {
    let mut rng = SmallRng::seed_from_u64(seed);
    let tod = opts.time_of_day.unwrap_or_else(|| TimeOfDay::CYCLE[rng.gen_range(0..4)]);
    let mut mode = opts.mode.unwrap_or_else(|| match rng.gen_range(0..10) {
        0..=5 => Mode::Full,
        6..=7 => Mode::Samples,
        _ => Mode::Synth,
    });

    // sounds
    let mut chosen: Vec<(usize, f32)> = Vec::new();
    if mode != Mode::Synth {
        let beds: Vec<usize> = (0..cats.len()).filter(|&i| cats[i].has_bed && cats[i].available_at(tod)).collect();
        let events: Vec<usize> =
            (0..cats.len()).filter(|&i| cats[i].has_event && !cats[i].has_bed && cats[i].available_at(tod)).collect();
        let n_beds = if beds.is_empty() { 0 } else { rng.gen_range(1..=beds.len().min(2)) };
        let n_events = if events.is_empty() { 0 } else { rng.gen_range(0..=events.len().min(3)) };
        let mut pick = |pool: &[usize], n: usize, lo: f32, hi: f32, rng: &mut SmallRng| {
            let mut pool = pool.to_vec();
            for _ in 0..n {
                if pool.is_empty() {
                    break;
                }
                let c = pool.swap_remove(rng.gen_range(0..pool.len()));
                chosen.push((c, rng.gen_range(lo..hi)));
            }
        };
        pick(&beds, n_beds, 0.35, 0.85, &mut rng);
        pick(&events, n_events, 0.25, 0.9, &mut rng);
        // requires: add a missing requirement if it's available, else drop the dependant
        let mut i = 0;
        while i < chosen.len() {
            let c = chosen[i].0;
            let mut keep = true;
            for &r in &cats[c].requires {
                if chosen.iter().any(|(x, _)| *x == r) {
                    continue;
                }
                if cats.get(r).is_some_and(|ci| ci.available_at(tod)) {
                    chosen.push((r, rng.gen_range(0.4..0.8)));
                } else {
                    keep = false;
                }
            }
            if keep {
                i += 1;
            } else {
                chosen.remove(i);
            }
        }
        // excludes: chosen categories silence others — don't pick both
        let excluded: Vec<usize> = chosen.iter().flat_map(|(c, _)| cats[*c].excludes.clone()).collect();
        chosen.retain(|(c, _)| !excluded.contains(c));
        if chosen.is_empty() && mode == Mode::Samples {
            mode = Mode::Full; // nothing to play in samples-only
        }
    }

    // moods: 1..3 from the time-of-day affinity list (+ frozen for snow)
    let mut pool: Vec<&str> = mood_affinity(tod).to_vec();
    if chosen.iter().any(|(c, _)| cats[*c].name == "blizzard") && !pool.contains(&"frozen") {
        pool.push("frozen");
    }
    let mut mood_w = BTreeMap::new();
    for _ in 0..rng.gen_range(1..=3usize) {
        if pool.is_empty() {
            break;
        }
        let k = pool.swap_remove(rng.gen_range(0..pool.len()));
        if moods.iter().any(|m| m.key == k) {
            mood_w.insert(k.to_string(), (rng.gen_range(0.3f32..1.0) * 100.0).round() / 100.0);
        }
    }
    if mood_w.is_empty() {
        if let Some(m) = moods.first() {
            mood_w.insert(m.key.to_string(), 1.0);
        }
    }

    // a few param nudges around the blend
    let mut tmp = Target::default_for(0);
    tmp.weights = [0.0; MAX_MOODS];
    for (k, w) in &mood_w {
        if let Some(i) = moods.iter().position(|m| m.key == k) {
            if i < MAX_MOODS {
                tmp.weights[i] = *w;
            }
        }
    }
    let base = tmp.resolved_params(moods);
    let mut params = BTreeMap::new();
    for _ in 0..rng.gen_range(0..=3usize) {
        let p = Param::ALL[rng.gen_range(0..PARAM_COUNT)];
        let v = (base[p.idx()] + rng.gen_range(-0.25f32..0.25)).clamp(0.0, 1.0);
        params.insert(p.key().to_string(), (v * 100.0).round() / 100.0);
    }

    // name: "<Time> · <Sound> & <Sound>" or "<Time> · <Mood>"
    let main_mood = mood_w.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|(k, _)| k.clone()).unwrap_or_default();
    let name = |lang: Lang| {
        let mut sounds: Vec<(usize, f32)> = chosen.clone();
        sounds.sort_by(|a, b| b.1.total_cmp(&a.1));
        let label = if sounds.is_empty() || mode == Mode::Synth {
            i18n::mood(&main_mood, lang)
        } else {
            sounds
                .iter()
                .take(2)
                .map(|(c, _)| i18n::category(&cats[*c].name, lang))
                .collect::<Vec<_>>()
                .join(i18n::and(lang))
        };
        format!("{} · {}", i18n::time_of_day(tod, lang), label)
    };
    let near = (rng.gen_range(0.0f32..0.3) * 100.0).round() / 100.0;
    let far = ((near + rng.gen_range(0.3f32..0.7)).min(1.0) * 100.0).round() / 100.0;
    Preset {
        id: format!("gen-{seed:x}"),
        name_en: name(Lang::En),
        name_ru: name(Lang::Ru),
        mode,
        time_of_day: Some(tod),
        moods: mood_w,
        params,
        activity: chosen.iter().map(|(c, a)| (cats[*c].name.clone(), (a * 100.0).round() / 100.0)).collect(),
        animate: Some([
            (rng.gen_range(0.2f32..0.6) * 100.0).round() / 100.0,
            (rng.gen_range(0.05f32..0.4) * 100.0).round() / 100.0,
        ]),
        distance: Some([near, far]),
        variety: None,
        needs: vec![],
    }
}

// ───────────────────────────── director ─────────────────────────────

#[derive(Clone, Debug)]
struct Morph {
    from: Target,
    to: Target,
    t: f32,
    dur: f32,
}

#[derive(Clone, Debug)]
pub struct AutoEvolve {
    /// Seconds between generated presets.
    pub interval_s: f32,
    /// Morph duration into each new preset.
    pub morph_s: f32,
    pub options: GenOptions,
}

/// Output of [`Director::tick`].
#[derive(Debug, Default)]
pub struct Tick {
    pub commands: Vec<Command>,
    /// Set when auto-evolve generated (and started morphing into) a preset.
    pub generated: Option<Preset>,
}

pub struct Director {
    moods: Vec<Mood>,
    cats: Vec<CategoryInfo>,
    categories: Vec<String>,
    current: Target,
    morph: Option<Morph>,
    auto: Option<AutoEvolve>,
    auto_timer: f32,
    seed_rng: SmallRng,
}

impl Director {
    pub fn new(moods: Vec<Mood>, library: &Library, seed: u64) -> Self {
        let categories = library.categories.clone();
        Self {
            current: Target::default_for(categories.len()),
            cats: CategoryInfo::from_library(library),
            categories,
            moods,
            morph: None,
            auto: None,
            auto_timer: 0.0,
            seed_rng: SmallRng::seed_from_u64(seed ^ 0x5EED),
        }
    }

    pub fn moods(&self) -> &[Mood] {
        &self.moods
    }
    pub fn categories(&self) -> &[String] {
        &self.categories
    }
    pub fn category_info(&self) -> &[CategoryInfo] {
        &self.cats
    }
    /// The state the user set / is morphing towards.
    pub fn target(&self) -> &Target {
        self.morph.as_ref().map_or(&self.current, |m| &m.to)
    }
    /// What is audible right now (interpolated while morphing).
    pub fn view(&self) -> Target {
        match &self.morph {
            Some(m) => mix_state(&m.from, &m.to, &self.moods, smoothstep(m.t / m.dur)),
            None => self.current.clone(),
        }
    }
    pub fn is_morphing(&self) -> bool {
        self.morph.is_some()
    }
    pub fn morph_progress(&self) -> Option<f32> {
        self.morph.as_ref().map(|m| (m.t / m.dur).clamp(0.0, 1.0))
    }

    pub fn resolve(&self, p: &Preset) -> Target {
        Target::from_preset(p, &self.moods, &self.categories)
    }

    /// Current state as a preset (for saving).
    pub fn snapshot(&self, id: &str, name_en: &str, name_ru: &str) -> Preset {
        self.view().to_preset(id, name_en, name_ru, &self.moods, &self.categories)
    }

    /// Switch to a preset; `morph_s` ≤ 0 = immediate.
    pub fn apply(&mut self, preset: &Preset, morph_s: f32) -> Vec<Command> {
        let to = self.resolve(preset);
        self.apply_target(to, morph_s)
    }

    pub fn apply_target(&mut self, to: Target, morph_s: f32) -> Vec<Command> {
        let from = self.view();
        if morph_s <= 0.0 {
            self.morph = None;
            self.current = to;
            return self.current.commands();
        }
        // mode turning *on* something happens at once so it can fade in with the morph
        let mut cmds = Vec::new();
        if to.mode == Mode::Full && from.mode != Mode::Full {
            cmds.push(Command::SetMode(Mode::Full));
        }
        let mut from = from;
        if to.mode == Mode::Full {
            from.mode = Mode::Full;
        }
        self.morph = Some(Morph { from, to, t: 0.0, dur: morph_s });
        cmds
    }

    /// Generate a preset (does not apply it).
    pub fn generate(&mut self, options: GenOptions) -> Preset {
        let seed = self.seed_rng.gen::<u64>();
        generate(seed, &self.moods, &self.cats, options)
    }

    pub fn set_auto(&mut self, auto: Option<AutoEvolve>) {
        self.auto = auto;
        self.auto_timer = 0.0;
    }
    pub fn auto(&self) -> Option<&AutoEvolve> {
        self.auto.as_ref()
    }

    /// Advance morph / auto-evolve. Call ~10–20× per second.
    pub fn tick(&mut self, dt: f32) -> Tick {
        let mut out = Tick::default();
        if let Some(auto) = self.auto.clone() {
            self.auto_timer += dt;
            if self.auto_timer >= auto.interval_s.max(5.0) && self.morph.is_none() {
                self.auto_timer = 0.0;
                let p = self.generate(auto.options);
                out.commands.extend(self.apply(&p, auto.morph_s));
                out.generated = Some(p);
            }
        }
        if let Some(m) = &mut self.morph {
            m.t += dt;
            if m.t >= m.dur {
                let to = m.to.clone();
                self.morph = None;
                self.current = to;
                out.commands.extend(self.current.commands());
            } else {
                let s = smoothstep(m.t / m.dur);
                let state = mix_state(&m.from, &m.to, &self.moods, s);
                out.commands.extend(state.commands());
            }
        }
        out
    }

    // ── direct user edits: cancel any morph, edit the target, emit one command ──

    fn edit(&mut self) -> &mut Target {
        if self.morph.is_some() {
            // freeze where we are and continue from there
            self.current = self.view();
            // keep the overrides only where the user had them in the destination
            self.morph = None;
        }
        self.auto_timer = 0.0;
        &mut self.current
    }

    pub fn set_mood_weight(&mut self, mood: usize, w: f32) -> Vec<Command> {
        let t = self.edit();
        if mood < MAX_MOODS {
            t.weights[mood] = w.clamp(0.0, 1.0);
        }
        if t.weights.iter().all(|v| *v <= 0.0) {
            return vec![]; // engine keeps the last non-empty blend
        }
        vec![Command::SetMoodWeights(t.weights)]
    }

    pub fn set_param(&mut self, p: Param, v: Option<f32>) -> Vec<Command> {
        let t = self.edit();
        t.overrides[p.idx()] = v.map(|x| x.clamp(0.0, 1.0));
        vec![Command::SetParam { param: p, value: t.overrides[p.idx()] }]
    }

    pub fn set_activity(&mut self, category: usize, v: f32) -> Vec<Command> {
        let t = self.edit();
        match t.activity.get_mut(category) {
            Some(a) => {
                *a = v.clamp(0.0, 1.0);
                vec![Command::SetActivity { category, value: *a }]
            }
            None => vec![],
        }
    }

    pub fn set_mode(&mut self, m: Mode) -> Vec<Command> {
        self.edit().mode = m;
        vec![Command::SetMode(m)]
    }

    pub fn set_time_of_day(&mut self, tod: TimeOfDay) -> Vec<Command> {
        self.edit().tod = tod;
        vec![Command::SetTimeOfDay(tod)]
    }

    pub fn set_animate(&mut self, depth: f32, rate: f32) -> Vec<Command> {
        let t = self.edit();
        t.animate = [depth.clamp(0.0, 1.0), rate.clamp(0.0, 2.0)];
        vec![Command::SetAnimate { depth: t.animate[0], rate: t.animate[1] }]
    }

    /// The library changed (user sounds loaded): new categories are appended,
    /// existing indices stay valid, activity vectors grow with zeros.
    pub fn set_library(&mut self, library: &Library) {
        self.categories = library.categories.clone();
        self.cats = CategoryInfo::from_library(library);
        let n = self.categories.len();
        self.current.activity.resize(n, 0.0);
        if let Some(m) = &mut self.morph {
            m.from.activity.resize(n, 0.0);
            m.to.activity.resize(n, 0.0);
        }
    }

    /// Set the time of day without cancelling a running morph (clock-driven
    /// time of day): applies to the current state and the morph endpoints.
    pub fn force_time_of_day(&mut self, tod: TimeOfDay) -> Vec<Command> {
        self.current.tod = tod;
        if let Some(m) = &mut self.morph {
            m.from.tod = tod;
            m.to.tod = tod;
        }
        vec![Command::SetTimeOfDay(tod)]
    }

    pub fn set_variety(&mut self, v: f32) -> Vec<Command> {
        let t = self.edit();
        t.variety = v.clamp(0.0, 1.0);
        vec![Command::SetVariety(t.variety)]
    }

    pub fn set_distance(&mut self, near: f32, far: f32) -> Vec<Command> {
        let t = self.edit();
        t.distance = [near.clamp(0.0, 1.0), far.clamp(0.0, 1.0)];
        vec![Command::SetDistance { near: t.distance[0], far: t.distance[1] }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::builtin_moods;

    fn lib() -> Library {
        let mut l = Library::default();
        let v = || vec![crate::samples::SampleBuf::from_interleaved(vec![0.0; 960], 48_000.0)];
        l.push_primitive("rain", "rain", Kind::Bed, 0.0, &[], &[], &[TimeOfDay::Any], v());
        l.push_primitive("thunder", "thunder", Kind::Event, 1.0, &["rain"], &[], &[TimeOfDay::Any], v());
        l.push_primitive("blizzard", "blizzard", Kind::Bed, 0.0, &[], &["birds"], &[TimeOfDay::Any], v());
        l.push_primitive("bird", "birds", Kind::Event, 5.0, &[], &[], &[TimeOfDay::Dawn, TimeOfDay::Day], v());
        l.push_primitive("wolf", "night_animals", Kind::Event, 1.0, &[], &[], &[TimeOfDay::Night], v());
        l
    }

    fn repo_presets() -> PresetFile {
        PresetFile::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/presets.toml")).unwrap()
    }

    #[test]
    fn builtin_presets_parse_and_reference_known_keys() {
        let file = repo_presets();
        assert!(file.presets.len() >= 16);
        let moods = builtin_moods();
        let manifest =
            crate::library::Manifest::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/primitives.toml"))
                .unwrap();
        let packs =
            crate::packs::PackFile::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/packs.toml"))
                .unwrap();
        let known = |c: &str| manifest.primitives.iter().any(|m| m.category == c) || packs.category(c).is_some();
        let mut ids = std::collections::HashSet::new();
        for p in &file.presets {
            for n in &p.needs {
                assert!(known(n), "{}: needs unknown category {n}", p.id);
            }
            assert!(ids.insert(&p.id), "duplicate {}", p.id);
            assert!(!p.name_en.is_empty() && !p.name_ru.is_empty());
            assert!(!p.moods.is_empty() || p.mode == Mode::Samples, "{}", p.id);
            for k in p.moods.keys() {
                assert!(moods.iter().any(|m| &m.key == k), "{}: mood {k}", p.id);
            }
            for k in p.params.keys() {
                assert!(Param::from_key(k).is_some(), "{}: param {k}", p.id);
            }
            for k in p.activity.keys() {
                assert!(known(k), "{}: category {k}", p.id);
            }
            if p.mode == Mode::Samples {
                assert!(!p.activity.is_empty(), "{}", p.id);
            }
        }
    }

    #[test]
    fn preset_roundtrip_through_target() {
        let moods = builtin_moods();
        let cats = lib().categories;
        let p = &repo_presets().presets[0];
        let t = Target::from_preset(p, &moods, &cats);
        let back = t.to_preset(&p.id, &p.name_en, &p.name_ru, &moods, &cats);
        let t2 = Target::from_preset(&back, &moods, &cats);
        assert_eq!(t.mode, t2.mode);
        assert_eq!(t.tod, t2.tod);
        for i in 0..MAX_MOODS {
            assert!((t.weights[i] - t2.weights[i]).abs() < 1e-3);
        }
        assert_eq!(t.activity, t2.activity);
        let text = PresetFile { presets: vec![back] }.to_toml().unwrap();
        assert_eq!(PresetFile::parse(&text).unwrap().presets.len(), 1);
    }

    #[test]
    fn generator_is_deterministic_and_respects_rules() {
        let moods = builtin_moods();
        let library = lib();
        let cats = CategoryInfo::from_library(&library);
        let bird = library.category_index("birds").unwrap();
        let thunder = library.category_index("thunder").unwrap();
        assert_eq!(
            generate(1, &moods, &cats, GenOptions::default()),
            generate(1, &moods, &cats, GenOptions::default())
        );
        let mut distinct = std::collections::HashSet::new();
        for seed in 0..300u64 {
            let p = generate(seed, &moods, &cats, GenOptions::default());
            distinct.insert(p.name_en.clone());
            let tod = p.time_of_day.unwrap();
            assert!(!p.moods.is_empty());
            for c in p.activity.keys() {
                let ci = &cats[library.category_index(c).unwrap()];
                assert!(ci.tod.contains(&tod), "{c} at {tod:?}");
            }
            if p.activity.contains_key("thunder") {
                assert!(p.activity.contains_key("rain"), "thunder needs rain");
            }
            assert!(!(p.activity.contains_key("blizzard") && p.activity.contains_key("birds")));
            if p.mode == Mode::Synth {
                assert!(p.activity.is_empty());
            }
            if p.mode == Mode::Samples {
                assert!(!p.activity.is_empty());
            }
            for v in p.activity.values().chain(p.params.values()) {
                assert!((0.0..=1.0).contains(v));
            }
        }
        assert!(distinct.len() > 10, "only {} distinct names", distinct.len());
        let _ = (bird, thunder);
    }

    #[test]
    fn morph_interpolates_then_lands_exactly() {
        let library = lib();
        let mut d = Director::new(builtin_moods(), &library, 1);
        let presets = repo_presets().presets;
        let a = presets.iter().find(|p| p.id == "rainy_night").unwrap();
        let b = presets.iter().find(|p| p.id == "deep_space").unwrap();
        d.apply(a, 0.0);
        let ta = d.target().clone();
        d.apply(b, 10.0);
        assert!(d.is_morphing());
        let mut last = Vec::new();
        for _ in 0..50 {
            last = d.tick(0.1).commands; // 5 s
        }
        let mid = d.view();
        let rain = library.category_index("rain").unwrap();
        let a_rain = ta.activity[rain];
        let b_rain = d.target().activity[rain];
        assert!(mid.activity[rain] < a_rain.max(b_rain) && mid.activity[rain] > a_rain.min(b_rain));
        assert!(!last.is_empty());
        for _ in 0..60 {
            d.tick(0.1);
        }
        assert!(!d.is_morphing());
        assert_eq!(d.view(), d.resolve(b));
    }

    #[test]
    fn user_edit_cancels_morph_and_keeps_position() {
        let library = lib();
        let mut d = Director::new(builtin_moods(), &library, 2);
        let presets = repo_presets().presets;
        d.apply(&presets[0], 0.0);
        d.apply(&presets[1], 10.0);
        for _ in 0..30 {
            d.tick(0.1);
        }
        let before = d.view();
        let cmds = d.set_param(Param::Brightness, Some(0.9));
        assert_eq!(cmds.len(), 1);
        assert!(!d.is_morphing());
        let after = d.view();
        assert_eq!(after.activity, before.activity);
        assert_eq!(after.overrides[Param::Brightness.idx()], Some(0.9));
    }

    #[test]
    fn auto_evolve_generates_and_morphs() {
        let library = lib();
        let mut d = Director::new(builtin_moods(), &library, 3);
        d.set_auto(Some(AutoEvolve { interval_s: 10.0, morph_s: 4.0, options: GenOptions::default() }));
        let mut generated = 0;
        for _ in 0..(60 * 10) {
            if d.tick(0.1).generated.is_some() {
                generated += 1;
            }
        }
        // every 10 s once the previous morph finished → ~4–6 in 60 s
        assert!((4..=6).contains(&generated), "generated {generated}");
    }
}

//! Sample scene: looping beds with random crossfades + Aura-style stochastic
//! event scheduler with distance and coupling rules. spec://vibe#primitives

use crate::dsp::{equal_power, pan_gains, OnePole, RandomWalk, Smoother};
use crate::library::{Kind, Library, TimeOfDay};
use rand::rngs::SmallRng;
use rand::Rng;

/// Category counts as "present" above this activity (requires/excludes rules).
pub const PRESENT: f32 = 0.05;
const EVENT_VOICES: usize = 16;
const BED_SEND: f32 = 0.12;
/// Bed crossfade length range, seconds.
const XF_MIN: f32 = 3.0;
const XF_MAX: f32 = 8.0;
/// A new head always gets at least this much material after its crossfade.
const MIN_HOLD_S: f32 = 6.0;

#[derive(Clone, Copy, Debug, Default)]
struct Head {
    variant: usize,
    pos: f64,
    /// playback-rate multiplier (tiny pitch variation per head)
    rate: f64,
}

struct Bed {
    prim: usize,
    heads: [Head; 2],
    /// Index of the head we are fading *to* (or playing alone).
    cur: usize,
    /// Crossfade progress 0..1 (1 = done).
    xfade: f32,
    xfade_step: f32,
    next_swap_s: f32,
    gain: Smoother,
    target: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct EventVoice {
    active: bool,
    prim: usize,
    variant: usize,
    pos: f64,
    step: f64,
    gain_l: f32,
    gain_r: f32,
    send: f32,
}

pub struct Scene {
    lib: Library,
    sr: f32,
    beds: Vec<Bed>,
    /// Per primitive: last triggered variant (no-repeat-last).
    last_variant: Vec<Option<usize>>,
    voices: [EventVoice; EVENT_VOICES],
    lp: [(OnePole, OnePole); EVENT_VOICES],
    activity: Vec<f32>,
    /// Per category, recomputed at control rate.
    allowed: Vec<bool>,
    tod: TimeOfDay,
    near: f32,
    far: f32,
    /// Count of triggered events (telemetry / tests).
    pub triggered: u64,
    pub last_triggered: Option<usize>,
    /// 0..1: how much the scene wanders on its own (spec://vibe#variety)
    variety: f32,
    /// per category: slow activity drift
    drift: Vec<RandomWalk>,
    /// per category: (target, value, remaining seconds) of a swell/lull episode
    episode: Vec<(f32, f32, f32)>,
    /// per category: effective activity multiplier
    life: Vec<f32>,
}

impl Scene {
    pub fn new(lib: Library, sr: f32, control_rate: f32, rng: &mut SmallRng) -> Self {
        let mut beds = Vec::new();
        for (i, p) in lib.primitives.iter().enumerate() {
            if p.kind != Kind::Bed {
                continue;
            }
            let v = rng.gen_range(0..p.variants.len());
            let b = &p.variants[v];
            let usable = b.frames as f64 - (MIN_HOLD_S * b.sr) as f64;
            let pos = if usable > 1.0 { rng.gen_range(0.0..usable) } else { 0.0 };
            beds.push(Bed {
                prim: i,
                heads: [Head { variant: v, pos, rate: 1.0 }, Head::default()],
                cur: 0,
                xfade: 1.0,
                xfade_step: 0.0,
                next_swap_s: rng.gen_range(15.0..45.0),
                gain: Smoother::new(0.0, 2.5, control_rate),
                target: 0.0,
            });
        }
        let n_prims = lib.primitives.len();
        let n_cats = lib.categories.len();
        Self {
            lib,
            sr,
            beds,
            last_variant: vec![None; n_prims],
            voices: [EventVoice::default(); EVENT_VOICES],
            lp: Default::default(),
            activity: vec![0.0; n_cats],
            allowed: vec![true; n_cats],
            tod: TimeOfDay::Day,
            near: 0.1,
            far: 0.8,
            triggered: 0,
            last_triggered: None,
            variety: 0.5,
            drift: vec![RandomWalk::default(); n_cats],
            episode: vec![(0.0, 0.0, 0.0); n_cats],
            life: vec![1.0; n_cats],
        }
    }

    pub fn set_variety(&mut self, v: f32) {
        self.variety = v.clamp(0.0, 1.0);
    }

    /// Activity after drift/episodes (what is actually heard).
    pub fn effective_activity(&self, category: usize) -> f32 {
        (self.activity(category) * self.life.get(category).copied().unwrap_or(1.0)).clamp(0.0, 1.25)
    }

    /// Slow per-category life: random drift + occasional swells/lulls.
    fn update_life(&mut self, dt: f32, rng: &mut SmallRng) {
        let v = self.variety;
        for c in 0..self.activity.len() {
            if self.activity[c] <= 0.0 || v <= 0.0 {
                self.life[c] = 1.0;
                continue;
            }
            let w = self.drift[c].step(rng.gen_range(-1.0..1.0), 0.02 + 0.03 * v, dt);
            let ep = &mut self.episode[c];
            ep.2 -= dt;
            if ep.2 <= 0.0 {
                ep.0 = 0.0;
                // on average one episode per category every ~200 s at variety 1
                if rng.gen::<f32>() < v * dt / 200.0 {
                    ep.0 = if rng.gen::<f32>() < 0.6 { 0.8 } else { -0.65 };
                    ep.2 = rng.gen_range(30.0..120.0);
                }
            }
            ep.1 += (ep.0 - ep.1) * (dt / 10.0).min(1.0);
            self.life[c] = (1.0 + 0.6 * v * w + ep.1 * (2.0 * v).min(1.0)).clamp(0.15, 1.9);
        }
    }

    pub fn library(&self) -> &Library {
        &self.lib
    }

    pub fn set_activity(&mut self, category: usize, value: f32) {
        if let Some(a) = self.activity.get_mut(category) {
            *a = value.clamp(0.0, 1.0);
        }
    }

    pub fn activity(&self, category: usize) -> f32 {
        self.activity.get(category).copied().unwrap_or(0.0)
    }

    pub fn set_time_of_day(&mut self, tod: TimeOfDay) {
        self.tod = tod;
    }

    pub fn set_distance(&mut self, near: f32, far: f32) {
        let (a, b) = (near.clamp(0.0, 1.0), far.clamp(0.0, 1.0));
        (self.near, self.far) = if a <= b { (a, b) } else { (b, a) };
    }

    pub fn active_events(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    fn present(&self, cat: usize) -> bool {
        self.activity.get(cat).is_some_and(|a| *a > PRESENT)
    }

    /// Category gating: excluded by any present + time-allowed primitive.
    fn update_rules(&mut self) {
        self.allowed.iter_mut().for_each(|a| *a = true);
        for p in &self.lib.primitives {
            if !p.allowed_at(self.tod) || !self.activity.get(p.category).is_some_and(|a| *a > PRESENT) {
                continue;
            }
            for &c in &p.excludes {
                if c != p.category {
                    if let Some(a) = self.allowed.get_mut(c) {
                        *a = false;
                    }
                }
            }
        }
    }

    fn eligible(&self, prim: usize) -> bool {
        let p = &self.lib.primitives[prim];
        p.allowed_at(self.tod)
            && self.allowed.get(p.category).copied().unwrap_or(false)
            && p.requires.iter().all(|&c| self.present(c))
    }

    pub fn control(&mut self, dt: f32, rng: &mut SmallRng) {
        self.update_rules();
        self.update_life(dt, rng);
        // Beds: target gain + random variant/offset crossfades.
        for bi in 0..self.beds.len() {
            let prim = self.beds[bi].prim;
            let ok = self.eligible(prim);
            let cat = self.lib.primitives[prim].category;
            let a = self.effective_activity(cat);
            let n_var = self.lib.primitives[prim].variants.len();
            let bed = &mut self.beds[bi];
            bed.target = if ok { a.powf(1.3) } else { 0.0 };
            bed.gain.next(bed.target);
            bed.next_swap_s -= dt;
            if bed.xfade < 1.0 {
                continue;
            }
            // Never play through the end of a file (the wrap is where texture
            // jumps are audible): hand over to a fresh head while the current
            // one still has enough material for a full crossfade.
            let cur = bed.heads[bed.cur];
            let cur_buf = &self.lib.primitives[prim].variants[cur.variant];
            let remaining_s = ((cur_buf.frames as f64 - cur.pos) / cur_buf.sr as f64) as f32;
            let forced = remaining_s < XF_MAX + 0.5;
            if !(forced || bed.next_swap_s <= 0.0) {
                continue;
            }
            let to = if n_var > 1 {
                let mut v = rng.gen_range(0..n_var - 1);
                if v >= cur.variant {
                    v += 1;
                }
                v
            } else {
                cur.variant
            };
            let xf = rng.gen_range(XF_MIN..XF_MAX).min((remaining_s - 0.2).max(0.05) * if forced { 1.0 } else { 0.9 });
            let to_buf = &self.lib.primitives[prim].variants[to];
            let usable = to_buf.frames as f64 - ((xf + MIN_HOLD_S) * to_buf.sr) as f64;
            let pos = if usable > 1.0 { rng.gen_range(0.0..usable) } else { 0.0 };
            let next = 1 - bed.cur;
            let semis = rng.gen_range(-1.0f64..1.0) * 0.4 * self.variety as f64;
            bed.heads[next] = Head { variant: to, pos, rate: (semis / 12.0).exp2() };
            bed.cur = next;
            bed.xfade = 0.0;
            bed.xfade_step = 1.0 / (xf * self.sr);
            bed.next_swap_s = rng.gen_range(20.0..60.0);
        }
        // Events: Poisson process per primitive, rate scaled by activity (0.5 = nominal).
        for prim in 0..self.lib.primitives.len() {
            let p = &self.lib.primitives[prim];
            if p.kind != Kind::Event {
                continue;
            }
            let a = self.effective_activity(p.category);
            if a <= 0.0 || !self.eligible(prim) {
                continue;
            }
            let rate = p.base_rate_per_min / 60.0 * 2.0 * a;
            if rng.gen::<f32>() < rate * dt {
                self.trigger(prim, rng);
            }
        }
    }

    /// Start one event of primitive `prim` (public for tests / manual triggers).
    pub fn trigger(&mut self, prim: usize, rng: &mut SmallRng) -> bool {
        let Some(slot) = self.voices.iter().position(|v| !v.active) else {
            return false;
        };
        let p = &self.lib.primitives[prim];
        let n = p.variants.len();
        if n == 0 {
            return false;
        }
        let variant = match self.last_variant[prim] {
            Some(last) if n > 1 => {
                let mut v = rng.gen_range(0..n - 1);
                if v >= last {
                    v += 1;
                }
                v
            }
            _ => rng.gen_range(0..n),
        };
        self.last_variant[prim] = Some(variant);
        let d = rng.gen_range(self.near..=self.far.max(self.near));
        let gain = rng.gen_range(0.6..1.0) / (1.0 + 3.0 * d);
        let (pl, pr) = pan_gains(rng.gen_range(-0.85..0.85));
        let cutoff = 800.0 + 17_000.0 * (1.0 - d).powi(2);
        self.lp[slot].0.set_cutoff(cutoff, self.sr);
        self.lp[slot].1.set_cutoff(cutoff, self.sr);
        self.voices[slot] = EventVoice {
            active: true,
            prim,
            variant,
            pos: 0.0,
            // random pitch per event (±1.5 semitones at variety 1): few variants feel like many
            step: (p.variants[variant].sr / self.sr) as f64
                * ((rng.gen_range(-1.0f64..1.0) * 1.5 * self.variety as f64) / 12.0).exp2(),
            gain_l: gain * pl,
            gain_r: gain * pr,
            send: 0.15 + 0.6 * d,
        };
        self.triggered += 1;
        self.last_triggered = Some(prim);
        true
    }

    /// Returns (dry_l, dry_r, send_l, send_r).
    #[inline]
    pub fn tick(&mut self) -> (f32, f32, f32, f32) {
        let (mut dl, mut dr, mut sl, mut sr) = (0.0, 0.0, 0.0, 0.0);
        let out_sr = self.sr as f64;
        for bed in &mut self.beds {
            let g = bed.gain.value;
            if g < 1e-4 && bed.target <= 0.0 {
                continue;
            }
            let p = &self.lib.primitives[bed.prim];
            let mix = |h: &mut Head, w: f32| -> (f32, f32) {
                let buf = &p.variants[h.variant];
                // No wrap: past the end a head is silent (control always
                // crossfades away before that happens).
                let (l, r) = buf.read_once(h.pos).unwrap_or((0.0, 0.0));
                h.pos += buf.sr as f64 / out_sr * h.rate;
                (l * w, r * w)
            };
            let (l, r) = if bed.xfade < 1.0 {
                let (w_out, w_in) = equal_power(bed.xfade);
                bed.xfade = (bed.xfade + bed.xfade_step).min(1.0);
                let cur = bed.cur;
                let (a, b) = bed.heads.split_at_mut(1);
                let (h_in, h_out) = if cur == 0 { (&mut a[0], &mut b[0]) } else { (&mut b[0], &mut a[0]) };
                let (il, ir) = mix(h_in, w_in);
                let (ol, or) = mix(h_out, w_out);
                (il + ol, ir + or)
            } else {
                mix(&mut bed.heads[bed.cur], 1.0)
            };
            dl += l * g;
            dr += r * g;
            sl += l * g * BED_SEND;
            sr += r * g * BED_SEND;
        }
        for (v, lp) in self.voices.iter_mut().zip(self.lp.iter_mut()) {
            if !v.active {
                continue;
            }
            let buf = &self.lib.primitives[v.prim].variants[v.variant];
            match buf.read_once(v.pos) {
                Some((l, r)) => {
                    let m = 0.5 * (l + r);
                    let l = lp.0.tick(l * 0.7 + m * 0.3) * v.gain_l;
                    let r = lp.1.tick(r * 0.7 + m * 0.3) * v.gain_r;
                    dl += l;
                    dr += r;
                    sl += l * v.send;
                    sr += r * v.send;
                    v.pos += v.step;
                }
                None => v.active = false,
            }
        }
        (dl, dr, sl, sr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::SampleBuf;
    use rand::SeedableRng;

    fn tone(frames: usize, sr: f32) -> SampleBuf {
        let mut d = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let v = (n as f32 * 0.05).sin() * 0.5;
            d.push(v);
            d.push(v);
        }
        SampleBuf::from_interleaved(d, sr)
    }

    fn lib() -> Library {
        let mut l = Library::default();
        let t = || vec![tone(4800, 48_000.0), tone(4800, 48_000.0), tone(4800, 48_000.0)];
        l.push_primitive("rain", "rain", Kind::Bed, 0.0, &[], &[], &[TimeOfDay::Any], t());
        l.push_primitive("thunder", "thunder", Kind::Event, 6.0, &["rain"], &[], &[TimeOfDay::Any], t());
        l.push_primitive("blizzard", "blizzard", Kind::Bed, 0.0, &[], &["birds"], &[TimeOfDay::Any], t());
        l.push_primitive("bird", "birds", Kind::Event, 30.0, &[], &[], &[TimeOfDay::Day], t());
        l
    }

    fn run(scene: &mut Scene, secs: f32, rng: &mut SmallRng) {
        let dt = 64.0 / 48_000.0;
        let blocks = (secs / dt) as usize;
        for _ in 0..blocks {
            scene.control(dt, rng);
            for _ in 0..64 {
                scene.tick();
            }
        }
    }

    #[test]
    fn event_rate_matches_poisson_mean() {
        let mut rng = SmallRng::seed_from_u64(7);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let birds = s.library().category_index("birds").unwrap();
        s.set_activity(birds, 0.5); // nominal → 30/min
        run(&mut s, 120.0, &mut rng);
        let expected = 60.0;
        let got = s.triggered as f32;
        assert!((got - expected).abs() < expected * 0.3, "got {got}");
    }

    #[test]
    fn requires_gates_events() {
        let mut rng = SmallRng::seed_from_u64(1);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let thunder = s.library().category_index("thunder").unwrap();
        let rain = s.library().category_index("rain").unwrap();
        s.set_activity(thunder, 1.0);
        run(&mut s, 30.0, &mut rng);
        assert_eq!(s.triggered, 0, "thunder without rain");
        s.set_activity(rain, 0.5);
        run(&mut s, 30.0, &mut rng);
        assert!(s.triggered > 0);
    }

    #[test]
    fn excludes_and_time_of_day_gate_events() {
        let mut rng = SmallRng::seed_from_u64(2);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let birds = s.library().category_index("birds").unwrap();
        let bliz = s.library().category_index("blizzard").unwrap();
        s.set_activity(birds, 1.0);
        s.set_activity(bliz, 1.0);
        run(&mut s, 20.0, &mut rng);
        assert_eq!(s.triggered, 0, "blizzard excludes birds");
        s.set_activity(bliz, 0.0);
        s.set_time_of_day(TimeOfDay::Night);
        run(&mut s, 20.0, &mut rng);
        assert_eq!(s.triggered, 0, "birds are day-only");
        s.set_time_of_day(TimeOfDay::Day);
        run(&mut s, 20.0, &mut rng);
        assert!(s.triggered > 0);
    }

    #[test]
    fn no_repeat_last_variant() {
        let mut rng = SmallRng::seed_from_u64(3);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let bird = s.library().primitives.iter().position(|p| p.id == "bird").unwrap();
        let mut last = None;
        for _ in 0..50 {
            s.voices.iter_mut().for_each(|v| v.active = false);
            assert!(s.trigger(bird, &mut rng));
            let v = s.last_variant[bird];
            assert_ne!(v, last);
            last = v;
        }
    }

    /// Regression: a bed whose file ends in a gap (codec padding / texture
    /// jump at the loop point) must never expose it — heads crossfade away
    /// before the end, and the overlap keeps energy constant.
    #[test]
    fn bed_never_plays_through_file_end() {
        let sr = 48_000.0;
        let frames = (12.0 * sr) as usize;
        let mut d = Vec::with_capacity(frames * 2);
        let mut x: u32 = 12345;
        for n in 0..frames {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let v = if n > frames - (0.3 * sr) as usize { 0.0 } else { (x as f32 / u32::MAX as f32 - 0.5) * 0.5 };
            d.push(v);
            d.push(v);
        }
        let mut l = Library::default();
        l.push_primitive(
            "rain",
            "rain",
            Kind::Bed,
            0.0,
            &[],
            &[],
            &[TimeOfDay::Any],
            vec![SampleBuf::from_interleaved(d, sr)],
        );
        let mut rng = SmallRng::seed_from_u64(9);
        let mut s = Scene::new(l, sr, 750.0, &mut rng);
        s.set_activity(0, 1.0);
        run(&mut s, 12.0, &mut rng); // fade-in done
        let dt = 64.0 / sr;
        let mut windows = Vec::new();
        let (mut acc, mut n) = (0.0f32, 0usize);
        for _ in 0..((180.0 / dt) as usize) {
            s.control(dt, &mut rng);
            for _ in 0..64 {
                let (l, _, _, _) = s.tick();
                acc += l * l;
                n += 1;
                if n == 960 {
                    windows.push((acc / n as f32).sqrt());
                    acc = 0.0;
                    n = 0;
                }
            }
        }
        let mut sorted = windows.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = sorted[sorted.len() / 2];
        let min = sorted[0];
        assert!(min > median * 0.6, "dip: min {min} vs median {median}");
    }

    #[test]
    fn variety_makes_activity_wander_but_zero_stays_silent() {
        let mut rng = SmallRng::seed_from_u64(21);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let rain = s.library().category_index("rain").unwrap();
        let birds = s.library().category_index("birds").unwrap();
        s.set_variety(1.0);
        s.set_activity(rain, 0.5);
        let dt = 64.0 / 48_000.0;
        let (mut lo, mut hi) = (f32::MAX, 0.0f32);
        for _ in 0..((600.0 / dt) as usize) {
            s.control(dt, &mut rng);
            let a = s.effective_activity(rain);
            lo = lo.min(a);
            hi = hi.max(a);
            assert_eq!(s.effective_activity(birds), 0.0);
        }
        assert!(hi - lo > 0.2, "rain only moved {lo}..{hi}");
        // variety 0 = exactly the preset value
        s.set_variety(0.0);
        s.control(dt, &mut rng);
        assert_eq!(s.effective_activity(rain), 0.5);
    }

    #[test]
    fn bed_fades_in_and_out_smoothly() {
        let mut rng = SmallRng::seed_from_u64(4);
        let mut s = Scene::new(lib(), 48_000.0, 750.0, &mut rng);
        let rain = s.library().category_index("rain").unwrap();
        s.set_activity(rain, 1.0);
        run(&mut s, 10.0, &mut rng);
        let g = s.beds[0].gain.value;
        assert!(g > 0.95, "gain {g}");
        s.set_activity(rain, 0.0);
        run(&mut s, 15.0, &mut rng);
        assert!(s.beds[0].gain.value < 0.01);
    }
}

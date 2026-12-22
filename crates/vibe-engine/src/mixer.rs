//! The whole signal graph, deterministic for a given seed. Runs inside the
//! audio callback (no allocation / locks after construction) or offline.
//! spec://vibe#audio-graph, spec://vibe#threads

use crate::dsp::{Fdn, OnePole, RandomWalk, Smoother, TapeLoop};
use crate::library::{Library, TimeOfDay};
use crate::params::{blend, builtin_moods, Mode, Mood, MoodWeights, Param, Scale, MAX_MOODS, PARAM_COUNT};
use crate::scene::Scene;
use crate::voices::{ControlCtx, Drone, Modal, NoiseBed, Pad};
use fundsp::prelude32::{limiter_stereo, AudioUnit};
use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

pub const CONTROL_BLOCK: usize = 64;
/// AGC target RMS (≈ -22 dBFS) and gain limits (-9..+3 dB).
const AGC_TARGET: f32 = 0.079;
const AGC_MIN: f32 = 0.355;
const AGC_MAX: f32 = 1.41;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Master,
    Synth,
    Samples,
}

/// Commands from UI/control → audio thread. `Copy`, so sending never allocates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    SetMoodWeights(MoodWeights),
    /// `None` clears the override (param follows the mood blend again).
    SetParam {
        param: Param,
        value: Option<f32>,
    },
    SetAnimate {
        depth: f32,
        rate: f32,
    },
    SetActivity {
        category: usize,
        value: f32,
    },
    SetTimeOfDay(TimeOfDay),
    SetDistance {
        near: f32,
        far: f32,
    },
    SetLevel {
        bus: Bus,
        value: f32,
    },
    /// Fire an event primitive now (by primitive index).
    Trigger {
        primitive: usize,
    },
    /// Full / samples only / synth only (2 s fade).
    SetMode(Mode),
    /// 0..1: scene drift, sound episodes, pitch variation, key changes.
    SetVariety(f32),
}

/// Lock-free state published by the audio thread.
#[derive(Debug, Default)]
pub struct Telemetry {
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    pub active_events: AtomicU32,
    pub events_total: AtomicU64,
    /// primitive index + 1, 0 = none
    pub last_event: AtomicU32,
    params: [AtomicU32; PARAM_COUNT],
    root_hz: AtomicU32,
    /// RMS of output bands: <250 Hz, 250–3500 Hz, >3500 Hz (for visualizers).
    bands: [AtomicU32; 3],
}

impl Telemetry {
    pub fn peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.peak_l.load(Ordering::Relaxed)), f32::from_bits(self.peak_r.load(Ordering::Relaxed)))
    }
    pub fn param(&self, p: Param) -> f32 {
        f32::from_bits(self.params[p.idx()].load(Ordering::Relaxed))
    }
    pub fn root_hz(&self) -> f32 {
        f32::from_bits(self.root_hz.load(Ordering::Relaxed))
    }
    /// (low, mid, high) RMS, updated ~30×/s.
    pub fn bands(&self) -> [f32; 3] {
        [0, 1, 2].map(|i| f32::from_bits(self.bands[i].load(Ordering::Relaxed)))
    }
}

pub struct Mixer {
    sr: f32,
    moods: Vec<Mood>,
    weights: MoodWeights,
    overrides: [Option<f32>; PARAM_COUNT],
    smooth: Vec<Smoother>,
    walks: [RandomWalk; PARAM_COUNT],
    animate_depth: f32,
    animate_rate: f32,
    root_hz: f32,
    scale: Scale,
    drone: Drone,
    pad: Pad,
    modal: Modal,
    noise: NoiseBed,
    tape: TapeLoop,
    fdn: Fdn,
    scene: Scene,
    limiter: Box<dyn AudioUnit>,
    levels: [Smoother; 3],
    level_targets: [f32; 3],
    mode: Mode,
    variety: f32,
    /// current key change in semitones and seconds until the next one
    transpose: f32,
    next_key_change_s: f32,
    /// (synth, samples) mode gates, faded.
    gates: [Smoother; 2],
    fdn_prev: (f32, f32),
    /// Slow loudness leveler (keeps moods comparable): mean-square follower + gain.
    agc_ms: f32,
    agc_gain: Smoother,
    agc_acc: f32,
    ctx: ControlCtx,
    counter: usize,
    rng: SmallRng,
    peak: (f32, f32),
    band_lp: [OnePole; 2],
    band_acc: [f32; 3],
    band_n: usize,
    telemetry_blocks: usize,
    telemetry: Arc<Telemetry>,
}

impl Mixer {
    pub fn new(library: Library, sr: f32, seed: u64) -> Self {
        let mut rng = SmallRng::seed_from_u64(seed);
        let control_rate = sr / CONTROL_BLOCK as f32;
        let moods = builtin_moods();
        let mut weights = [0.0; MAX_MOODS];
        weights[0] = 1.0;
        let initial = blend(&moods, &weights).map(|b| b.values).unwrap_or([0.5; PARAM_COUNT]);
        let mut limiter: Box<dyn AudioUnit> = Box::new(limiter_stereo(0.005, 0.3));
        limiter.set_sample_rate(sr as f64);
        limiter.allocate();
        let scene = Scene::new(library, sr, control_rate, &mut rng);
        let pad = Pad::new(&mut rng);
        Self {
            sr,
            root_hz: moods[0].root_hz,
            scale: moods[0].scale,
            moods,
            weights,
            overrides: [None; PARAM_COUNT],
            smooth: initial.iter().map(|v| Smoother::new(*v, 1.5, control_rate)).collect(),
            walks: Default::default(),
            animate_depth: 0.3,
            animate_rate: 0.15,
            drone: Drone::new(sr, seed),
            pad,
            modal: Modal::new(seed),
            noise: NoiseBed::new(sr, seed),
            tape: TapeLoop::new(sr),
            fdn: Fdn::new(sr),
            scene,
            limiter,
            levels: [
                Smoother::new(0.8, 0.05, control_rate),
                Smoother::new(1.0, 0.05, control_rate),
                Smoother::new(1.0, 0.05, control_rate),
            ],
            level_targets: [0.8, 1.0, 1.0],
            mode: Mode::Full,
            variety: 0.5,
            transpose: 0.0,
            next_key_change_s: 120.0,
            gates: [Smoother::new(1.0, 0.7, control_rate), Smoother::new(1.0, 0.7, control_rate)],
            fdn_prev: (0.0, 0.0),
            agc_ms: AGC_TARGET * AGC_TARGET,
            agc_gain: Smoother::new(1.0, 4.0, control_rate),
            agc_acc: 0.0,
            ctx: ControlCtx {
                sr,
                dt: CONTROL_BLOCK as f32 / sr,
                values: initial,
                root_hz: 110.0,
                scale: Scale::MajorPentatonic,
            },
            counter: 0,
            rng,
            peak: (0.0, 0.0),
            band_lp: {
                let mut a = OnePole::default();
                let mut b = OnePole::default();
                a.set_cutoff(250.0, sr);
                b.set_cutoff(3500.0, sr);
                [a, b]
            },
            band_acc: [0.0; 3],
            band_n: 0,
            telemetry_blocks: 0,
            telemetry: Arc::new(Telemetry::default()),
        }
    }

    pub fn telemetry(&self) -> Arc<Telemetry> {
        self.telemetry.clone()
    }

    pub fn library(&self) -> &Library {
        self.scene.library()
    }

    pub fn moods(&self) -> &[Mood] {
        &self.moods
    }

    pub fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SetMoodWeights(w) => {
                if w.iter().any(|v| *v > 0.0) {
                    self.weights = w;
                }
            }
            Command::SetParam { param, value } => {
                self.overrides[param.idx()] = value.map(|v| v.clamp(0.0, 1.0));
            }
            Command::SetAnimate { depth, rate } => {
                self.animate_depth = depth.clamp(0.0, 1.0);
                self.animate_rate = rate.clamp(0.0, 2.0);
            }
            Command::SetActivity { category, value } => self.scene.set_activity(category, value),
            Command::SetTimeOfDay(t) => self.scene.set_time_of_day(t),
            Command::SetDistance { near, far } => self.scene.set_distance(near, far),
            Command::SetLevel { bus, value } => {
                let i = match bus {
                    Bus::Master => 0,
                    Bus::Synth => 1,
                    Bus::Samples => 2,
                };
                self.level_targets[i] = value.clamp(0.0, 1.5);
            }
            Command::SetMode(m) => self.mode = m,
            Command::SetVariety(v) => {
                self.variety = v.clamp(0.0, 1.0);
                self.scene.set_variety(self.variety);
            }
            Command::Trigger { primitive } => {
                if primitive < self.scene.library().primitives.len() {
                    self.scene.trigger(primitive, &mut self.rng);
                }
            }
        }
    }

    fn control(&mut self) {
        let dt = self.ctx.dt;
        // occasional key changes around the mood's home key (more often with variety)
        self.next_key_change_s -= dt;
        if self.next_key_change_s <= 0.0 {
            self.next_key_change_s = self.rng.gen_range(80.0..220.0) / (0.4 + self.variety);
            if self.variety > 0.01 {
                const STEPS: [f32; 8] = [5.0, 7.0, -5.0, 2.0, -2.0, 3.0, -3.0, -7.0];
                self.transpose = if self.transpose != 0.0 && self.rng.gen::<f32>() < 0.5 {
                    0.0 // come back home
                } else {
                    STEPS[self.rng.gen_range(0..STEPS.len())]
                };
            } else {
                self.transpose = 0.0;
            }
        }
        if let Some(b) = blend(&self.moods, &self.weights) {
            self.root_hz = b.root_hz * (self.transpose / 12.0).exp2();
            self.scale = b.scale;
            for i in 0..PARAM_COUNT {
                let base = self.overrides[i].unwrap_or(b.values[i]);
                let w = self.walks[i].step(self.rng.gen_range(-1.0..1.0), self.animate_rate, dt);
                let depth = self.animate_depth * (0.5 + self.variety);
                let v = (base + w * depth * 0.5).clamp(0.0, 1.0);
                self.ctx.values[i] = self.smooth[i].next(v);
            }
        }
        self.ctx.root_hz = self.root_hz;
        self.ctx.scale = self.scale;
        let c = self.ctx;
        self.drone.control(&c, &mut self.rng);
        self.pad.control(&c, &mut self.rng);
        self.modal.control(&c, &mut self.rng);
        self.noise.control(&c, &mut self.rng);
        self.fdn.set_params(c.p(Param::Space), c.p(Param::Decay), c.p(Param::Brightness));
        let tf = c.p(Param::TapeFeedback);
        self.tape.feedback = 0.3 + 0.65 * tf;
        self.tape.wow = c.p(Param::TapeWow);
        self.tape.set_tone(c.p(Param::Brightness));
        self.scene.control(dt, &mut self.rng);
        for i in 0..3 {
            self.levels[i].next(self.level_targets[i]);
        }
        let (gs, gm) = self.mode.gates();
        self.gates[0].next(gs);
        self.gates[1].next(gm);
        // AGC: 3 s mean-square window, gain glides with 4 s time constant.
        let block_ms = self.agc_acc / CONTROL_BLOCK as f32;
        self.agc_acc = 0.0;
        let a = 1.0 - (-dt / 3.0).exp();
        self.agc_ms += (block_ms - self.agc_ms) * a;
        let rms = self.agc_ms.sqrt();
        let want = if rms > 1e-5 { (AGC_TARGET / rms).clamp(AGC_MIN, AGC_MAX) } else { 1.0 };
        self.agc_gain.next(want);

        self.telemetry_blocks += 1;
        if self.telemetry_blocks * CONTROL_BLOCK >= (self.sr / 30.0) as usize {
            self.telemetry_blocks = 0;
            let t = &self.telemetry;
            t.peak_l.store(self.peak.0.to_bits(), Ordering::Relaxed);
            t.peak_r.store(self.peak.1.to_bits(), Ordering::Relaxed);
            self.peak = (0.0, 0.0);
            t.active_events.store(self.scene.active_events() as u32, Ordering::Relaxed);
            t.events_total.store(self.scene.triggered, Ordering::Relaxed);
            t.last_event.store(self.scene.last_triggered.map_or(0, |p| p as u32 + 1), Ordering::Relaxed);
            for (a, v) in t.params.iter().zip(self.ctx.values.iter()) {
                a.store(v.to_bits(), Ordering::Relaxed);
            }
            t.root_hz.store(self.root_hz.to_bits(), Ordering::Relaxed);
            let n = self.band_n.max(1) as f32;
            for i in 0..3 {
                t.bands[i].store((self.band_acc[i] / n).sqrt().to_bits(), Ordering::Relaxed);
            }
            self.band_acc = [0.0; 3];
            self.band_n = 0;
        }
    }

    #[inline]
    fn frame(&mut self) -> (f32, f32) {
        if self.counter == 0 {
            self.control();
        }
        self.counter = (self.counter + 1) % CONTROL_BLOCK;
        let c = &self.ctx;
        let space = c.p(Param::Space);
        let tf = c.p(Param::TapeFeedback);
        // Bloom (FDN → tape) shrinks as tape feedback grows so the combined
        // tape ⇄ FDN loop gain stays < 1 (headroom instead of living on tanh).
        let bloom = c.p(Param::Bloom) * 0.35 * (1.0 - 0.6 * tf);
        let tape_len = 3.0 + 9.0 * (1.0 - c.p(Param::Density));
        let synth = self.levels[1].value * self.gates[0].value;
        let samples = self.levels[2].value * self.gates[1].value;
        let master = self.levels[0].value;

        // Synth path is skipped entirely once faded out (samples-only mode saves CPU).
        let synth_on = synth > 1e-4 || self.mode != Mode::Samples;
        let (vl, vr, tl, tr) = if synth_on {
            let (d, p, m, n) = (self.drone.tick(), self.pad.tick(self.sr), self.modal.tick(), self.noise.tick());
            let vl = d.0 + p.0 + m.0 + n.0;
            let vr = d.1 + p.1 + m.1 + n.1;
            // Tape loop with FDN "bloom" cross-feedback (previous FDN sample → tape).
            let (tl, tr) = self.tape.tick(vl, vr, bloom * self.fdn_prev.0, bloom * self.fdn_prev.1, tape_len);
            (vl, vr, tl, tr)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        let bus_l = (vl * (1.0 - 0.35 * tf) + tl * 0.7 * tf) * synth;
        let bus_r = (vr * (1.0 - 0.35 * tf) + tr * 0.7 * tf) * synth;

        let (sdl, sdr, ssl, ssr) = self.scene.tick();
        let send = 0.25 + 0.5 * space;
        let (wl, wr) = self.fdn.tick(bus_l * send + ssl * samples, bus_r * send + ssr * samples);
        self.fdn_prev = (wl, wr);
        let wet = 0.35 + 0.65 * space;
        let dry = 1.0 - 0.4 * space;

        let pre_l = bus_l * dry + sdl * samples + wl * wet;
        let pre_r = bus_r * dry + sdr * samples + wr * wet;
        self.agc_acc += 0.5 * (pre_l * pre_l + pre_r * pre_r);
        let g = self.agc_gain.value * master;
        let (l, r) = (pre_l * g, pre_r * g);
        let mut out = [0.0f32; 2];
        self.limiter.tick(&[l, r], &mut out);
        let ol = if out[0].is_finite() { out[0].clamp(-1.0, 1.0) } else { 0.0 };
        let or = if out[1].is_finite() { out[1].clamp(-1.0, 1.0) } else { 0.0 };
        self.peak = (self.peak.0.max(ol.abs()), self.peak.1.max(or.abs()));
        let mono = 0.5 * (ol + or);
        let low = self.band_lp[0].tick(mono);
        let below_high = self.band_lp[1].tick(mono);
        let (mid, high) = (below_high - low, mono - below_high);
        self.band_acc[0] += low * low;
        self.band_acc[1] += mid * mid;
        self.band_acc[2] += high * high;
        self.band_n += 1;
        (ol, or)
    }

    /// Render interleaved stereo into `out` (len must be even).
    pub fn render(&mut self, out: &mut [f32]) {
        for f in out.chunks_exact_mut(2) {
            let (l, r) = self.frame();
            f[0] = l;
            f[1] = r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_secs(m: &mut Mixer, secs: f32) -> Vec<f32> {
        let mut buf = vec![0.0; (m.sr * secs) as usize * 2];
        m.render(&mut buf);
        buf
    }

    #[test]
    fn offline_render_is_finite_bounded_and_not_silent() {
        let mut m = Mixer::new(Library::default(), 48_000.0, 42);
        let buf = render_secs(&mut m, 10.0);
        assert!(buf.iter().all(|v| v.is_finite()));
        let peak = buf.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(peak <= 1.0);
        let rms = (buf.iter().map(|v| v * v).sum::<f32>() / buf.len() as f32).sqrt();
        assert!(rms > 1e-3, "rms {rms}");
        let dc = buf.iter().sum::<f32>() / buf.len() as f32;
        assert!(dc.abs() < 0.01, "dc {dc}");
    }

    /// Checks the *pre-AGC/pre-limiter* level, so a runaway feedback loop
    /// can't hide behind the output clamp.
    #[test]
    fn every_mood_and_extreme_params_stay_stable() {
        for i in 0..builtin_moods().len() {
            let mut m = Mixer::new(Library::default(), 48_000.0, i as u64);
            let mut w = [0.0; MAX_MOODS];
            w[i] = 1.0;
            m.handle(Command::SetMoodWeights(w));
            for p in Param::ALL {
                m.handle(Command::SetParam { param: p, value: Some(1.0) });
            }
            // 60 s: level must plateau (no slow runaway) and keep headroom.
            let mut trace = Vec::with_capacity(600);
            for _ in 0..600 {
                let buf = render_secs(&mut m, 0.1);
                assert!(buf.iter().all(|v| v.is_finite()), "mood {i}");
                trace.push(m.agc_ms.sqrt());
            }
            if std::env::var("VIBE_TRACE").is_ok() {
                eprintln!(
                    "mood {i}: {:?}",
                    trace.iter().step_by(50).map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>()
                );
            }
            let worst = trace.iter().copied().fold(0.0f32, f32::max);
            let mid = trace[200..400].iter().copied().fold(0.0f32, f32::max);
            let late = trace[400..].iter().copied().fold(0.0f32, f32::max);
            assert!(late < mid * 1.3 + 0.02, "mood {i}: still growing {mid} -> {late}");
            assert!(worst < 0.5, "mood {i}: pre-limiter rms {worst}");
        }
    }

    fn zero_crossings(buf: &[f32]) -> usize {
        buf.chunks_exact(2)
            .map(|f| f[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| w[0].signum() != w[1].signum())
            .count()
    }

    fn solo(param: Param, brightness: f32) -> Vec<f32> {
        let mut m = Mixer::new(Library::default(), 48_000.0, 5);
        for p in [Param::Drone, Param::Pad, Param::Modal, Param::NoiseBed] {
            m.handle(Command::SetParam { param: p, value: Some(if p == param { 1.0 } else { 0.0 }) });
        }
        m.handle(Command::SetParam { param: Param::Brightness, value: Some(brightness) });
        m.handle(Command::SetAnimate { depth: 0.0, rate: 0.0 });
        render_secs(&mut m, 3.0);
        render_secs(&mut m, 4.0)
    }

    /// Controllability: brightness must audibly change the timbre
    /// (also guards the input order of fundsp moog()/bandpass()).
    #[test]
    fn brightness_controls_timbre() {
        for voice in [Param::Drone, Param::NoiseBed] {
            let dark = zero_crossings(&solo(voice, 0.1));
            let bright = zero_crossings(&solo(voice, 0.9));
            assert!(bright as f32 > dark as f32 * 1.5, "{voice:?}: dark {dark} bright {bright}");
        }
    }

    #[test]
    fn same_seed_is_reproducible() {
        let a = render_secs(&mut Mixer::new(Library::default(), 48_000.0, 9), 2.0);
        let b = render_secs(&mut Mixer::new(Library::default(), 48_000.0, 9), 2.0);
        assert_eq!(a, b);
    }

    fn bed_lib() -> Library {
        let mut d = Vec::new();
        let mut x: u32 = 7;
        for _ in 0..(20 * 48_000) {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let v = (x as f32 / u32::MAX as f32 - 0.5) * 0.3;
            d.push(v);
            d.push(v);
        }
        let mut l = Library::default();
        l.push_primitive(
            "rain",
            "rain",
            crate::library::Kind::Bed,
            0.0,
            &[],
            &[],
            &[TimeOfDay::Any],
            vec![crate::samples::SampleBuf::from_interleaved(d, 48_000.0)],
        );
        l
    }

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|v| v * v).sum::<f32>() / buf.len().max(1) as f32).sqrt()
    }

    #[test]
    fn samples_mode_silences_synth_keeps_beds() {
        // no samples active → samples mode must go silent
        let mut m = Mixer::new(Library::default(), 48_000.0, 3);
        m.handle(Command::SetMode(Mode::Samples));
        render_secs(&mut m, 6.0);
        assert!(rms(&render_secs(&mut m, 2.0)) < 1e-3);
        // with a bed active it plays
        let mut m = Mixer::new(bed_lib(), 48_000.0, 3);
        m.handle(Command::SetMode(Mode::Samples));
        m.handle(Command::SetActivity { category: 0, value: 0.8 });
        render_secs(&mut m, 8.0);
        assert!(rms(&render_secs(&mut m, 2.0)) > 1e-2);
    }

    #[test]
    fn synth_mode_mutes_samples() {
        let mut full = Mixer::new(bed_lib(), 48_000.0, 4);
        let mut synth = Mixer::new(bed_lib(), 48_000.0, 4);
        for m in [&mut full, &mut synth] {
            m.handle(Command::SetActivity { category: 0, value: 1.0 });
            m.handle(Command::SetLevel { bus: Bus::Synth, value: 0.0 });
        }
        synth.handle(Command::SetMode(Mode::Synth));
        render_secs(&mut full, 8.0);
        render_secs(&mut synth, 8.0);
        assert!(rms(&render_secs(&mut full, 2.0)) > 1e-2);
        assert!(rms(&render_secs(&mut synth, 2.0)) < 1e-3);
    }

    #[test]
    fn variety_changes_key_over_time() {
        // low sample rate: this test is about control logic, not audio quality
        let mut m = Mixer::new(Library::default(), 8_000.0, 6);
        m.handle(Command::SetVariety(1.0));
        let home = m.root_hz;
        let mut roots = std::collections::BTreeSet::new();
        for _ in 0..(15 * 60) {
            render_secs(&mut m, 1.0);
            roots.insert((m.root_hz / home * 1000.0).round() as i64);
        }
        assert!(roots.len() >= 2, "no key change in 15 min: {roots:?}");
        let mut flat = Mixer::new(Library::default(), 8_000.0, 6);
        flat.handle(Command::SetVariety(0.0));
        render_secs(&mut flat, 400.0);
        assert!((flat.root_hz - home).abs() < 1e-3);
    }

    #[test]
    fn master_zero_silences() {
        let mut m = Mixer::new(Library::default(), 48_000.0, 1);
        m.handle(Command::SetLevel { bus: Bus::Master, value: 0.0 });
        render_secs(&mut m, 2.0);
        let buf = render_secs(&mut m, 1.0);
        assert!(buf.iter().all(|v| v.abs() < 1e-3));
    }
}

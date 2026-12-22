//! Synthesized voices. spec://vibe#voices
//!
//! Each voice is updated at control rate (`control`) and rendered per sample
//! (`tick`). All allocation happens in constructors.

use crate::dsp::{pan_gains, RandomWalk, Resonator};
use crate::params::{Param, Scale, PARAM_COUNT};
use fundsp::prelude32::{bandpass, brown, moog, pink, saw, sine, AudioUnit};
use rand::rngs::SmallRng;
use rand::Rng;
use std::f32::consts::{PI, TAU};

/// Control-rate context shared by all voices.
#[derive(Clone, Copy, Debug)]
pub struct ControlCtx {
    pub sr: f32,
    /// Seconds per control block.
    pub dt: f32,
    pub values: [f32; PARAM_COUNT],
    pub root_hz: f32,
    pub scale: Scale,
}

impl ControlCtx {
    #[inline]
    pub fn p(&self, p: Param) -> f32 {
        self.values[p.idx()]
    }
}

fn unit(mut u: Box<dyn AudioUnit>, sr: f32, hash: u64) -> Box<dyn AudioUnit> {
    u.set_sample_rate(sr as f64);
    u.set_hash(hash);
    u.allocate();
    u
}

#[inline]
fn tick1(u: &mut dyn AudioUnit, input: &[f32]) -> f32 {
    let mut out = [0.0f32; 1];
    u.tick(input, &mut out);
    out[0]
}

#[inline]
fn bipolar(rng: &mut SmallRng) -> f32 {
    rng.gen_range(-1.0f32..1.0)
}

// ───────────────────────────── Drone ─────────────────────────────

/// Detuned saw pair + sub sine through stereo Moog ladders (fundsp).
pub struct Drone {
    osc: [Box<dyn AudioUnit>; 3],
    filt: [Box<dyn AudioUnit>; 2],
    freq: f32,
    detune: RandomWalk,
    sweep: RandomWalk,
    f: [f32; 3],
    cutoff: f32,
    q: f32,
    drive: f32,
    level: f32,
}

impl Drone {
    pub fn new(sr: f32, seed: u64) -> Self {
        Self {
            osc: [
                unit(Box::new(saw()), sr, seed),
                unit(Box::new(saw()), sr, seed ^ 1),
                unit(Box::new(sine()), sr, seed ^ 2),
            ],
            filt: [unit(Box::new(moog()), sr, seed ^ 3), unit(Box::new(moog()), sr, seed ^ 4)],
            freq: 0.0,
            detune: RandomWalk::default(),
            sweep: RandomWalk::default(),
            f: [110.0; 3],
            cutoff: 400.0,
            q: 0.2,
            drive: 1.0,
            level: 0.0,
        }
    }

    pub fn control(&mut self, c: &ControlCtx, rng: &mut SmallRng) {
        // Slow glide to the new root (tape-like pitch drift on mood change).
        let target = if c.root_hz > 100.0 { c.root_hz * 0.5 } else { c.root_hz };
        if self.freq <= 0.0 {
            self.freq = target;
        }
        self.freq += (target - self.freq) * (c.dt / 6.0).min(1.0);
        let d = self.detune.step(bipolar(rng), 0.15, c.dt);
        let s = self.sweep.step(bipolar(rng), 0.08 + 0.2 * c.p(Param::Density), c.dt);
        self.f = [self.freq, self.freq * (1.0 + 0.005 + 0.004 * d), self.freq * 0.5];
        let b = c.p(Param::Brightness);
        self.cutoff = ((90.0 + b * b * 2600.0) * (1.0 + 0.45 * s)).max(40.0);
        self.q = 0.05 + c.p(Param::Warmth) * 0.5;
        self.drive = 1.0 + 3.0 * c.p(Param::Warmth);
        self.level = c.p(Param::Drone) * 0.18;
    }

    #[inline]
    pub fn tick(&mut self) -> (f32, f32) {
        if self.level < 1e-4 {
            return (0.0, 0.0);
        }
        let a = tick1(self.osc[0].as_mut(), &[self.f[0]]);
        let b = tick1(self.osc[1].as_mut(), &[self.f[1]]);
        let sub = tick1(self.osc[2].as_mut(), &[self.f[2]]);
        let l_in = a + 0.6 * b + 0.9 * sub;
        let r_in = b + 0.6 * a + 0.9 * sub;
        let l = tick1(self.filt[0].as_mut(), &[l_in * 0.4, self.cutoff, self.q]);
        let r = tick1(self.filt[1].as_mut(), &[r_in * 0.4, self.cutoff * 1.03, self.q]);
        let norm = 1.0 / self.drive.tanh();
        ((l * self.drive).tanh() * norm * self.level, (r * self.drive).tanh() * norm * self.level)
    }
}

// ───────────────────────────── Pad (Eno loops) ─────────────────────────────

const PAD_SLOTS: usize = 6;

#[derive(Clone, Copy, Debug, Default)]
struct PadSlot {
    period: f32,
    t: f32,
    dur: f32,
    freq: f32,
    phase: f32,
    amp: f32,
    pan: (f32, f32),
    active: bool,
}

/// Brian Eno-style incommensurable loops: every slot has its own period,
/// re-picks a scale note when its cycle restarts.
pub struct Pad {
    slots: [PadSlot; PAD_SLOTS],
    h2: f32,
    h3: f32,
    level: f32,
}

impl Pad {
    pub fn new(rng: &mut SmallRng) -> Self {
        let mut slots = [PadSlot::default(); PAD_SLOTS];
        for s in &mut slots {
            // Short, staggered first cycles so notes start within seconds;
            // after that each slot runs on its own long period.
            s.period = rng.gen_range(0.2..10.0);
            s.t = 0.0;
            s.active = false;
        }
        Self { slots, h2: 0.0, h3: 0.0, level: 0.0 }
    }

    pub fn control(&mut self, c: &ControlCtx, rng: &mut SmallRng) {
        let density = c.p(Param::Density);
        let steps = c.scale.steps().len();
        for s in &mut self.slots {
            if s.t >= s.period {
                s.t -= s.period;
                s.period = rng.gen_range(18.0..70.0) * (1.4 - 0.8 * density);
                s.dur = s.period * rng.gen_range(0.45..0.85);
                s.active = rng.gen::<f32>() < 0.35 + 0.6 * density;
                let degree = steps + rng.gen_range(0..steps * 2);
                s.freq = c.scale.degree_hz(c.root_hz, degree).min(c.sr * 0.2);
                s.amp = rng.gen_range(0.5..1.0);
                s.pan = pan_gains(rng.gen_range(-0.85..0.85));
            }
        }
        let b = c.p(Param::Brightness);
        self.h2 = 0.35 * b;
        self.h3 = 0.18 * b * b;
        self.level = c.p(Param::Pad) * 0.16;
    }

    #[inline]
    pub fn tick(&mut self, sr: f32) -> (f32, f32) {
        if self.level < 1e-4 {
            return (0.0, 0.0);
        }
        let dt = 1.0 / sr;
        let (mut l, mut r) = (0.0, 0.0);
        for s in &mut self.slots {
            s.t += dt;
            if !s.active || s.t >= s.dur {
                continue;
            }
            let x = (s.t / s.dur).clamp(0.0, 1.0);
            let env = (PI * x).sin().powi(2) * s.amp;
            s.phase = (s.phase + s.freq * dt).fract();
            let p = s.phase * TAU;
            let v = (p.sin() + self.h2 * (2.0 * p).sin() + self.h3 * (3.0 * p).sin()) * env;
            l += v * s.pan.0;
            r += v * s.pan.1;
        }
        (l * self.level, r * self.level)
    }
}

// ───────────────────────────── Modal (Rings-like) ─────────────────────────────

const MODES: usize = 5;
const STRIKES: usize = 3;
const BELL: [f32; MODES] = [1.0, 2.756, 5.404, 8.933, 13.344];
const HARMONIC: [f32; MODES] = [1.0, 2.0, 3.0, 4.0, 5.02];

#[derive(Clone, Debug, Default)]
struct Strike {
    modes: [Resonator; MODES],
    amps: [f32; MODES],
    exc: f32,
    exc_decay: f32,
    pan: (f32, f32),
    gain: f32,
}

/// Noise-excited modal resonator bank (bells, glass, wood).
pub struct Modal {
    strikes: Vec<Strike>,
    next: usize,
    level: f32,
    noise: u32,
}

impl Modal {
    pub fn new(seed: u64) -> Self {
        Self { strikes: vec![Strike::default(); STRIKES], next: 0, level: 0.0, noise: (seed as u32) | 1 }
    }

    pub fn control(&mut self, c: &ControlCtx, rng: &mut SmallRng) {
        self.level = c.p(Param::Modal) * 0.25;
        let rate = 0.04 + 0.32 * c.p(Param::Density);
        if self.level < 1e-4 || rng.gen::<f32>() >= rate * c.dt {
            return;
        }
        let steps = c.scale.steps().len();
        let degree = steps * 2 + rng.gen_range(0..steps * 2);
        let f0 = c.scale.degree_hz(c.root_hz, degree);
        let ratios = if rng.gen::<f32>() < c.p(Param::Warmth) { HARMONIC } else { BELL };
        let t60 = 1.5 + 9.0 * c.p(Param::Decay);
        let b = c.p(Param::Brightness);
        let s = &mut self.strikes[self.next];
        self.next = (self.next + 1) % STRIKES;
        for k in 0..MODES {
            s.modes[k].tune(f0 * ratios[k], t60 / (1.0 + 0.8 * k as f32), c.sr);
            s.amps[k] = (0.35 + 0.65 * b).powi(k as i32) / (1.0 + k as f32 * 0.3);
        }
        // harder strike (shorter burst) when brighter: 20 ms → 3 ms
        let burst_s = 0.02 - 0.017 * b;
        s.exc_decay = (-1.0 / (burst_s * c.sr)).exp();
        // noise burst energy grows with length → normalize amplitude by √samples
        s.exc = 1.0 / (burst_s * c.sr).sqrt();
        s.pan = pan_gains(rng.gen_range(-0.8..0.8));
        s.gain = rng.gen_range(0.5..1.0);
    }

    #[inline]
    fn white(&mut self) -> f32 {
        // xorshift32: deterministic, allocation-free
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    #[inline]
    pub fn tick(&mut self) -> (f32, f32) {
        if self.level < 1e-4 {
            return (0.0, 0.0);
        }
        let (mut l, mut r) = (0.0, 0.0);
        for i in 0..STRIKES {
            let n = self.white();
            let s = &mut self.strikes[i];
            let x = n * s.exc;
            s.exc *= s.exc_decay;
            let mut v = 0.0;
            for k in 0..MODES {
                v += s.modes[k].tick(x) * s.amps[k];
            }
            v *= s.gain;
            l += v * s.pan.0;
            r += v * s.pan.1;
        }
        (l * self.level, r * self.level)
    }
}

// ───────────────────────────── Noise bed ─────────────────────────────

/// Pink/brown noise through wandering band-pass filters (wind, surf, breath).
pub struct NoiseBed {
    pink: [Box<dyn AudioUnit>; 2],
    brown: [Box<dyn AudioUnit>; 2],
    bp: [Box<dyn AudioUnit>; 2],
    walk_f: [RandomWalk; 2],
    gust: RandomWalk,
    center: [f32; 2],
    color: f32,
    gain: f32,
    level: f32,
}

impl NoiseBed {
    pub fn new(sr: f32, seed: u64) -> Self {
        Self {
            pink: [unit(Box::new(pink()), sr, seed ^ 11), unit(Box::new(pink()), sr, seed ^ 12)],
            brown: [unit(Box::new(brown()), sr, seed ^ 13), unit(Box::new(brown()), sr, seed ^ 14)],
            bp: [unit(Box::new(bandpass()), sr, seed ^ 15), unit(Box::new(bandpass()), sr, seed ^ 16)],
            walk_f: Default::default(),
            gust: RandomWalk::default(),
            center: [500.0; 2],
            color: 0.5,
            gain: 0.0,
            level: 0.0,
        }
    }

    pub fn control(&mut self, c: &ControlCtx, rng: &mut SmallRng) {
        let b = c.p(Param::Brightness);
        for i in 0..2 {
            let w = self.walk_f[i].step(bipolar(rng), 0.12, c.dt);
            self.center[i] = 140.0 * (2.0f32).powf(b * 3.5 + w * 1.3);
        }
        let g = self.gust.step(bipolar(rng), 0.2, c.dt);
        self.gain = 0.55 + 0.45 * g;
        self.color = c.p(Param::NoiseColor);
        self.level = c.p(Param::NoiseBed) * 1.9;
    }

    #[inline]
    pub fn tick(&mut self) -> (f32, f32) {
        if self.level < 1e-4 {
            return (0.0, 0.0);
        }
        let mut out = [0.0f32; 2];
        for (i, o) in out.iter_mut().enumerate() {
            let p = tick1(self.pink[i].as_mut(), &[]);
            let br = tick1(self.brown[i].as_mut(), &[]);
            let x = (1.0 - self.color) * p + self.color * br;
            *o = tick1(self.bp[i].as_mut(), &[x, self.center[i], 0.7]);
        }
        let g = self.gain * self.level;
        (out[0] * g, out[1] * g)
    }
}

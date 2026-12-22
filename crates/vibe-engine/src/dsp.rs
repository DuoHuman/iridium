//! Hand-written DSP blocks with live-controllable feedback. spec://vibe#audio-graph
//!
//! Stability is by construction: FDN line gains are < 1 with an orthogonal
//! (Householder) matrix; the tape loop saturates (tanh) its write path, so
//! all feedback loops are bounded no matter the parameters.

use std::f32::consts::{PI, TAU};

/// One-pole exponential smoother (parameter glide).
#[derive(Clone, Debug)]
pub struct Smoother {
    pub value: f32,
    coef: f32,
}

impl Smoother {
    /// `tau_s`: time constant in seconds, `rate`: update rate in Hz.
    pub fn new(value: f32, tau_s: f32, rate: f32) -> Self {
        let mut s = Self { value, coef: 0.0 };
        s.set_time(tau_s, rate);
        s
    }
    pub fn set_time(&mut self, tau_s: f32, rate: f32) {
        self.coef = if tau_s <= 0.0 { 1.0 } else { 1.0 - (-1.0 / (tau_s * rate)).exp() };
    }
    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        self.value += (target - self.value) * self.coef;
        self.value
    }
}

/// One-pole lowpass.
#[derive(Clone, Debug, Default)]
pub struct OnePole {
    z: f32,
    a: f32,
}

impl OnePole {
    pub fn set_cutoff(&mut self, hz: f32, sr: f32) {
        let hz = hz.clamp(10.0, sr * 0.45);
        self.a = 1.0 - (-TAU * hz / sr).exp();
    }
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        self.z += (x - self.z) * self.a;
        self.z
    }
}

/// DC blocker.
#[derive(Clone, Debug, Default)]
pub struct DcBlock {
    x1: f32,
    y1: f32,
}

impl DcBlock {
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = x - self.x1 + 0.9995 * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
}

/// Cheap bounded saturator (|y| < 1).
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    x.tanh()
}

/// Bounded random walk with mean reversion ("animate"). Output in -1..1.
///
/// Ornstein–Uhlenbeck process (stationary std ≈ 0.5 for any `rate`) followed
/// by a one-pole smoother; `rate` (≈ 1/seconds) only sets how fast it wanders.
#[derive(Clone, Debug, Default)]
pub struct RandomWalk {
    pub value: f32,
    raw: f32,
}

impl RandomWalk {
    /// `noise` is a uniform random in -1..1 (variance 1/3), `rate` ≥ 0, `dt` seconds.
    #[inline]
    pub fn step(&mut self, noise: f32, rate: f32, dt: f32) -> f32 {
        let theta = rate.max(0.005) * 0.5;
        let sigma = (2.0 * theta).sqrt() * 0.5;
        self.raw += -self.raw * theta * dt + sigma * (3.0 * dt).sqrt() * noise;
        self.raw = self.raw.clamp(-1.0, 1.0);
        let smooth = 1.0 - (-dt * rate.max(0.005) * 4.0).exp();
        self.value += (self.raw - self.value) * smooth;
        self.value
    }
}

/// Fractional delay line (linear interpolation).
#[derive(Clone, Debug)]
pub struct DelayLine {
    buf: Vec<f32>,
    w: usize,
}

impl DelayLine {
    pub fn new(max_samples: usize) -> Self {
        Self { buf: vec![0.0; max_samples.max(4)], w: 0 }
    }
    #[inline]
    pub fn write(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.w = (self.w + 1) % self.buf.len();
    }
    /// Read `delay` samples behind the last written sample.
    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let d = delay.clamp(1.0, (len - 2) as f32);
        let pos = self.w as f32 - d;
        let pos = if pos < 0.0 { pos + len as f32 } else { pos };
        let i = pos as usize % len;
        let j = (i + 1) % len;
        let frac = pos - pos.floor();
        self.buf[i] + (self.buf[j] - self.buf[i]) * frac
    }
    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
    }
}

const FDN_N: usize = 8;
/// Mutually prime-ish base lengths in ms.
const FDN_BASE_MS: [f32; FDN_N] = [29.7, 37.1, 41.1, 43.7, 53.0, 59.9, 67.7, 73.1];
const FDN_MAX_SCALE: f32 = 2.6;

/// 8-line feedback delay network reverb, Householder mixing, per-line damping,
/// slow random-ish modulation of delay lengths. All controls are live.
#[derive(Clone, Debug)]
pub struct Fdn {
    sr: f32,
    lines: Vec<DelayLine>,
    damp: [OnePole; FDN_N],
    lfo_phase: [f32; FDN_N],
    lfo_rate: [f32; FDN_N],
    gains: [f32; FDN_N],
    lens: [f32; FDN_N],
    /// Energy normalization of the input: long tails would otherwise pile up
    /// (+12 dB at RT60 = 30 s). ≈ sqrt(1 - g²), scaled, ≤ 1.
    in_gain: f32,
    dc_l: DcBlock,
    dc_r: DcBlock,
}

impl Fdn {
    pub fn new(sr: f32) -> Self {
        let max = (FDN_BASE_MS[FDN_N - 1] * FDN_MAX_SCALE * 0.001 * sr) as usize + 64;
        let mut f = Self {
            sr,
            lines: (0..FDN_N).map(|_| DelayLine::new(max)).collect(),
            damp: Default::default(),
            lfo_phase: [0.0; FDN_N],
            lfo_rate: [0.0; FDN_N],
            gains: [0.0; FDN_N],
            lens: [0.0; FDN_N],
            in_gain: 1.0,
            dc_l: DcBlock::default(),
            dc_r: DcBlock::default(),
        };
        for i in 0..FDN_N {
            f.lfo_phase[i] = i as f32 * 0.77;
            f.lfo_rate[i] = 0.07 + 0.031 * i as f32;
        }
        f.set_params(0.5, 0.5, 0.5);
        f
    }

    /// `space` 0..1 → size, `decay` 0..1 → RT60 1.2..30 s, `brightness` 0..1 → damping.
    pub fn set_params(&mut self, space: f32, decay: f32, brightness: f32) {
        let scale = 0.45 + space.clamp(0.0, 1.0) * (FDN_MAX_SCALE - 0.45 - 0.05);
        let rt60 = 1.2 * (25.0f32).powf(decay.clamp(0.0, 1.0));
        let cutoff = 1200.0 * (10.0f32).powf(brightness.clamp(0.0, 1.0));
        for i in 0..FDN_N {
            let len = FDN_BASE_MS[i] * scale * 0.001 * self.sr;
            self.lens[i] = len;
            // g = 10^(-3 * len / (rt60 * sr))
            self.gains[i] = (10.0f32).powf(-3.0 * len / (rt60 * self.sr)).min(0.9995);
            self.damp[i].set_cutoff(cutoff, self.sr);
        }
        let g_mean = self.gains.iter().sum::<f32>() / FDN_N as f32;
        self.in_gain = ((1.0 - g_mean * g_mean).max(0.0).sqrt() * 1.5).min(1.0);
    }

    #[inline]
    pub fn tick(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let mut x = [0.0f32; FDN_N];
        let mut sum = 0.0;
        for i in 0..FDN_N {
            self.lfo_phase[i] += self.lfo_rate[i] / self.sr;
            if self.lfo_phase[i] >= 1.0 {
                self.lfo_phase[i] -= 1.0;
            }
            let modulation = (self.lfo_phase[i] * TAU).sin() * 0.0009 * self.sr; // ±0.9 ms
            let v = self.lines[i].read(self.lens[i] + modulation);
            x[i] = self.damp[i].tick(v) * self.gains[i];
            sum += x[i];
        }
        let (mut out_l, mut out_r) = (0.0, 0.0);
        let k = 2.0 / FDN_N as f32;
        for i in 0..FDN_N {
            let sign = if i % 4 < 2 { 1.0 } else { -1.0 };
            if i % 2 == 0 {
                out_l += x[i] * sign;
            } else {
                out_r += x[i] * sign;
            }
            let input = if i % 2 == 0 { in_l } else { in_r } * sign * self.in_gain;
            let fb = x[i] - k * sum; // Householder reflection
            let w = fb + input;
            self.lines[i].write(if w.is_finite() { w } else { 0.0 });
        }
        (self.dc_l.tick(out_l * 0.5), self.dc_r.tick(out_r * 0.5))
    }
}

/// Stereo tape loop: long delay with saturating feedback, lowpass, wow & flutter.
/// The two heads use incommensurable lengths so the loop never lines up exactly.
#[derive(Clone, Debug)]
pub struct TapeLoop {
    sr: f32,
    l: DelayLine,
    r: DelayLine,
    lp_l: OnePole,
    lp_r: OnePole,
    dc_l: DcBlock,
    dc_r: DcBlock,
    len: Smoother,
    wow_phase: f32,
    flutter_phase: f32,
    pub feedback: f32,
    pub wow: f32,
}

pub const TAPE_MAX_S: f32 = 14.0;

impl TapeLoop {
    pub fn new(sr: f32) -> Self {
        let max = (TAPE_MAX_S * 1.4 * sr) as usize + 64;
        let mut t = Self {
            sr,
            l: DelayLine::new(max),
            r: DelayLine::new(max),
            lp_l: OnePole::default(),
            lp_r: OnePole::default(),
            dc_l: DcBlock::default(),
            dc_r: DcBlock::default(),
            len: Smoother::new(6.0 * sr, 12.0, sr),
            wow_phase: 0.0,
            flutter_phase: 0.0,
            feedback: 0.5,
            wow: 0.2,
        };
        t.set_tone(0.5);
        t
    }

    pub fn set_tone(&mut self, brightness: f32) {
        let hz = 1500.0 * (8.0f32).powf(brightness.clamp(0.0, 1.0));
        self.lp_l.set_cutoff(hz, self.sr);
        self.lp_r.set_cutoff(hz * 0.9, self.sr);
    }

    /// Returns the tape output; `extra` is injected into the loop (e.g. FDN bloom).
    #[inline]
    pub fn tick(&mut self, in_l: f32, in_r: f32, extra_l: f32, extra_r: f32, len_s: f32) -> (f32, f32) {
        let len = self.len.next(len_s.clamp(1.0, TAPE_MAX_S) * self.sr);
        self.wow_phase = (self.wow_phase + 0.31 / self.sr).fract();
        self.flutter_phase = (self.flutter_phase + 5.7 / self.sr).fract();
        let wobble =
            ((self.wow_phase * TAU).sin() * 0.004 + (self.flutter_phase * TAU).sin() * 0.0004) * self.wow * self.sr;
        let rl = self.l.read(len + wobble);
        let rr = self.r.read(len * 1.37 + wobble * 0.8);
        let fb = self.feedback.clamp(0.0, 0.98);
        // DC-block *before* the saturator so the written signal is strictly |x| < 1.
        let wl = soft_clip(self.dc_l.tick(in_l + fb * self.lp_l.tick(rl) + extra_l));
        let wr = soft_clip(self.dc_r.tick(in_r + fb * self.lp_r.tick(rr) + extra_r));
        self.l.write(wl);
        self.r.write(wr);
        (rl, rr)
    }
}

/// Equal-power crossfade gains for progress `t` in 0..1 → (out, in).
#[inline]
pub fn equal_power(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0) * PI * 0.5;
    (t.cos(), t.sin())
}

/// Constant-power pan, `pan` in -1..1 → (l, r).
#[inline]
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let t = (pan.clamp(-1.0, 1.0) + 1.0) * 0.25 * PI;
    (t.cos(), t.sin())
}

/// Two-pole resonator with explicit T60 decay; unit-amplitude impulse response.
#[derive(Clone, Debug, Default)]
pub struct Resonator {
    b0: f32,
    a1: f32,
    a2: f32,
    y1: f32,
    y2: f32,
}

impl Resonator {
    pub fn tune(&mut self, hz: f32, t60_s: f32, sr: f32) {
        let hz = hz.clamp(20.0, sr * 0.45);
        let r = (-6.9078 / (t60_s.max(0.01) * sr)).exp(); // ln(1000)
        let w = TAU * hz / sr;
        self.a1 = 2.0 * r * w.cos();
        self.a2 = -r * r;
        // impulse response = r^n · sin((n+1)w) → unit amplitude, independent of decay
        self.b0 = w.sin();
    }
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.a1 * self.y1 + self.a2 * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_power_keeps_energy() {
        for i in 0..=20 {
            let (a, b) = equal_power(i as f32 / 20.0);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn fdn_is_stable_at_extremes() {
        let sr = 48_000.0;
        let mut f = Fdn::new(sr);
        f.set_params(1.0, 1.0, 1.0);
        let mut peak = 0.0f32;
        for n in 0..(sr as usize * 20) {
            let x = if n < 4800 { 0.5 } else { 0.0 };
            let (l, r) = f.tick(x, -x);
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs()).max(r.abs());
        }
        assert!(peak < 4.0, "peak {peak}");
    }

    #[test]
    fn fdn_tail_decays() {
        let sr = 48_000.0;
        let mut f = Fdn::new(sr);
        f.set_params(0.3, 0.0, 0.5); // RT60 ≈ 1.2 s
        for n in 0..4800 {
            f.tick(if n % 7 == 0 { 0.5 } else { 0.0 }, 0.0);
        }
        let mut late = 0.0f32;
        for n in 0..(sr as usize * 6) {
            let (l, r) = f.tick(0.0, 0.0);
            if n > sr as usize * 5 {
                late = late.max(l.abs()).max(r.abs());
            }
        }
        assert!(late < 1e-3, "late {late}");
    }

    #[test]
    fn tape_loop_bounded_with_max_feedback() {
        let sr = 48_000.0;
        let mut t = TapeLoop::new(sr);
        t.feedback = 1.0; // clamped to 0.98
        t.wow = 1.0;
        for n in 0..(sr as usize * 20) {
            let x = ((n as f32) * 0.01).sin();
            let (l, r) = t.tick(x, x, x, x, 1.5);
            assert!(l.abs() <= 1.0 + 1e-3 && r.abs() <= 1.0 + 1e-3);
        }
    }

    #[test]
    fn random_walk_wanders_with_bounded_spread() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::SmallRng::seed_from_u64(11);
        let dt = 64.0 / 48_000.0;
        for rate in [0.05f32, 0.15, 1.0] {
            let mut w = RandomWalk::default();
            let steps = (600.0 / dt) as usize; // 10 minutes
            let (mut sum, mut sq, mut lo, mut hi) = (0.0f64, 0.0f64, 0.0f32, 0.0f32);
            for _ in 0..steps {
                let v = w.step(rng.gen_range(-1.0..1.0), rate, dt);
                sum += v as f64;
                sq += (v * v) as f64;
                lo = lo.min(v);
                hi = hi.max(v);
            }
            let mean = sum / steps as f64;
            let std = (sq / steps as f64 - mean * mean).sqrt();
            assert!((0.15..0.7).contains(&std), "rate {rate}: std {std}");
            assert!(lo >= -1.0 && hi <= 1.0 && hi - lo > 0.5, "rate {rate}: {lo}..{hi}");
        }
    }

    #[test]
    fn smoother_converges() {
        let mut s = Smoother::new(0.0, 0.1, 1000.0);
        for _ in 0..1000 {
            s.next(1.0);
        }
        assert!((s.value - 1.0).abs() < 1e-3);
    }
}

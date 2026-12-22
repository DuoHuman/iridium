//! Software-rendered ambient visualizer, driven by the live sound.
//! spec://vibe#gui-visualizer
//!
//! Low-res RGB buffer (upscaled smoothly by Slint). Layers: aurora curtains,
//! fireflies advected by a flow field, tide ribbons, ripples on sound events.
//! Colors = mood-weighted blend of per-mood palettes.

use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

pub const W: usize = 320;
pub const H: usize = 180;
const MAX_FIREFLIES: usize = 220;
const MAX_RIPPLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Mix,
    Aurora,
    Fireflies,
    Tide,
}

impl Style {
    pub const ALL: [Style; 4] = [Style::Mix, Style::Aurora, Style::Fireflies, Style::Tide];
    pub fn key(self) -> &'static str {
        match self {
            Style::Mix => "mix",
            Style::Aurora => "aurora",
            Style::Fireflies => "fireflies",
            Style::Tide => "tide",
        }
    }
    pub fn from_key(k: &str) -> Option<Style> {
        Style::ALL.into_iter().find(|s| s.key() == k)
    }
    /// (aurora, fireflies, tide) layer weights
    fn layers(self) -> [f32; 3] {
        match self {
            Style::Mix => [0.8, 0.8, 0.6],
            Style::Aurora => [1.0, 0.25, 0.0],
            Style::Fireflies => [0.15, 1.0, 0.0],
            Style::Tide => [0.2, 0.2, 1.0],
        }
    }
}

/// Per-mood (value, saturation) — moods shape brightness/saturation, hues
/// themselves drift freely (random, slowly shifting gradients).
const MOOD_LOOK: [(f32, f32); 6] = [
    (1.0, 0.60),  // calm
    (0.62, 0.70), // dark
    (0.90, 0.45), // frozen
    (1.0, 0.78),  // warm
    (1.10, 0.62), // ethereal
    (0.58, 0.66), // night
];

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Base hue of a world from its mood weights (calm green, dark blue, frozen
/// cyan, warm amber, ethereal violet, night indigo) — circular mean.
pub fn mood_hue(weights: &[f32]) -> f32 {
    const HUE: [f32; 6] = [0.38, 0.60, 0.52, 0.07, 0.76, 0.66];
    let (mut x, mut y) = (0.0f32, 0.0f32);
    for (w, h) in weights.iter().zip(HUE.iter()) {
        let a = h * std::f32::consts::TAU;
        x += w.max(0.0) * a.cos();
        y += w.max(0.0) * a.sin();
    }
    if x.abs() + y.abs() < 1e-6 {
        return HUE[0];
    }
    (y.atan2(x) / std::f32::consts::TAU).rem_euclid(1.0)
}

/// A still procedural cover for a world without artwork (worker thread).
pub fn cover_pixels(seed: u32, weights: &[f32], brightness: f32) -> SharedPixelBuffer<Rgb8Pixel> {
    let mut v = Visualizer::new(seed);
    v.set_base_hue(mood_hue(weights));
    let inp = VizInput {
        dt: 0.1,
        bands: [0.08, 0.05, 0.01],
        brightness,
        density: 0.5,
        wow: 0.3,
        bloom: 0.5,
        space: 0.6,
        moods: weights.to_vec(),
        events_total: 0,
        presence: 1.0,
    };
    let mut px = v.frame_pixels(&inp);
    for _ in 0..14 {
        px = v.frame_pixels(&inp);
    }
    px
}

/// What the visualizer listens to each frame.
#[derive(Clone, Debug, Default)]
pub struct VizInput {
    pub dt: f32,
    /// low / mid / high RMS
    pub bands: [f32; 3],
    pub brightness: f32,
    pub density: f32,
    pub wow: f32,
    pub bloom: f32,
    pub space: f32,
    /// mood weights (any scale)
    pub moods: Vec<f32>,
    pub events_total: u64,
    /// 1 = playing, ~0.4 = paused, ~0.15 = stopped
    pub presence: f32,
}

#[derive(Clone, Copy, Default)]
struct Firefly {
    x: f32,
    y: f32,
    phase: f32,
    speed: f32,
    size: f32,
}

#[derive(Clone, Copy, Default)]
struct Ripple {
    x: f32,
    y: f32,
    age: f32,
    life: f32,
}

pub struct Visualizer {
    pub style: Style,
    t: f32,
    seed: u32,
    level: [f32; 3],
    fade: f32,
    palette: [[f32; 3]; 3],
    /// two extra gradient colours for the background
    grad: [[f32; 3]; 2],
    hues: [f32; 4],
    hue_vel: [f32; 4],
    look: (f32, f32),
    flies: Vec<Firefly>,
    ripples: Vec<Ripple>,
    last_events: Option<u64>,
    buf: Vec<[f32; 3]>,
    /// previous output frame: blended in for a calm, flicker-free afterglow
    prev: Vec<[f32; 3]>,
    /// quarter-res noise grids (nebula, aurora centre line, aurora n2), (GW+1)×(GH+1)
    grid: [Vec<f32>; 3],
    tonemap: Vec<u8>,
}

const GW: usize = W / 4;
const GH: usize = H / 4;
const TM_SIZE: usize = 2048;
const TM_MAX: f32 = 8.0;

// ───────────── tiny deterministic noise ─────────────

#[inline]
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h =
        (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

#[inline]
fn vnoise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (xf, yf) = (x - xi, y - yi);
    let (u, v) = (xf * xf * (3.0 - 2.0 * xf), yf * yf * (3.0 - 2.0 * yf));
    let (xi, yi) = (xi as i32, yi as i32);
    let a = hash(xi, yi, seed);
    let b = hash(xi + 1, yi, seed);
    let c = hash(xi, yi + 1, seed);
    let d = hash(xi + 1, yi + 1, seed);
    a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v
}

#[inline]
fn fbm(x: f32, y: f32, seed: u32) -> f32 {
    0.5 * vnoise(x, y, seed) + 0.3 * vnoise(x * 2.03, y * 2.03, seed ^ 7) + 0.2 * vnoise(x * 4.1, y * 4.1, seed ^ 13)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

impl Visualizer {
    pub fn new(seed: u32) -> Self {
        let mut v = Self {
            style: Style::Mix,
            t: 0.0,
            seed,
            level: [0.0; 3],
            fade: 0.0,
            palette: [[0.0; 3]; 3],
            grad: [[0.0; 3]; 2],
            hues: [0.0; 4],
            hue_vel: [0.0; 4],
            look: (1.0, 0.6),
            flies: Vec::with_capacity(MAX_FIREFLIES),
            ripples: Vec::with_capacity(MAX_RIPPLES),
            last_events: None,
            buf: vec![[0.0; 3]; W * H],
            prev: vec![[0.0; 3]; W * H],
            grid: [vec![0.0; (GW + 1) * (GH + 1)], vec![0.0; (GW + 1) * (GH + 1)], vec![0.0; (GW + 1) * (GH + 1)]],
            tonemap: (0..TM_SIZE)
                .map(|i| {
                    let c = i as f32 / (TM_SIZE - 1) as f32 * TM_MAX;
                    ((c / (1.0 + c)).powf(0.85) * 255.0).clamp(0.0, 255.0) as u8
                })
                .collect(),
        };
        for i in 0..MAX_FIREFLIES {
            let r = |k: u32| hash(i as i32, k as i32, seed);
            v.flies.push(Firefly {
                x: r(1) * W as f32,
                y: r(2) * H as f32,
                phase: r(3) * std::f32::consts::TAU,
                speed: 0.5 + r(4),
                size: 0.8 + r(5) * 1.6,
            });
        }
        // random starting hues, spread around the wheel
        let base = v.rand();
        for k in 0..4 {
            v.hues[k] = base + k as f32 * 0.21 + v.rand() * 0.12;
        }
        v
    }

    fn rand(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Re-centre the drifting hues on a world's base hue (its personal palette).
    pub fn set_base_hue(&mut self, h: f32) {
        for k in 0..4 {
            self.hues[k] = h + (k as f32 - 1.5) * 0.06;
            self.hue_vel[k] = 0.0;
        }
    }

    /// Advance state and render one frame.
    pub fn frame(&mut self, inp: &VizInput) -> Image {
        Image::from_rgb8(self.frame_pixels(inp))
    }

    /// Like [`frame`](Self::frame) but returns the pixels (thread-safe; covers
    /// are rendered off the UI thread).
    pub fn frame_pixels(&mut self, inp: &VizInput) -> SharedPixelBuffer<Rgb8Pixel> {
        self.update(inp);
        self.render(inp);
        let mut px = SharedPixelBuffer::<Rgb8Pixel>::new(W as u32, H as u32);
        let lut = &self.tonemap;
        let scale = (TM_SIZE - 1) as f32 / TM_MAX;
        let tm = |c: f32| lut[((c.max(0.0) * scale) as usize).min(TM_SIZE - 1)];
        // temporal smoothing (afterglow): ~110 ms at 30 fps
        const KEEP: f32 = 0.7;
        for (p, b) in self.prev.iter_mut().zip(self.buf.iter()) {
            for k in 0..3 {
                p[k] = p[k] * KEEP + b[k] * (1.0 - KEEP);
            }
        }
        for (dst, src) in px.make_mut_slice().iter_mut().zip(self.prev.iter()) {
            // filmic-ish tonemap via LUT
            *dst = Rgb8Pixel { r: tm(src[0]), g: tm(src[1]), b: tm(src[2]) };
        }
        px
    }

    fn update(&mut self, inp: &VizInput) {
        let dt = inp.dt.clamp(0.0, 0.1);
        // calm, steady flow; sound only breathes into brightness, not into speed
        self.t += dt * (0.45 + 0.5 * inp.wow);
        // band followers: slow attack and slower release ("breathing")
        for i in 0..3 {
            let target = (inp.bands[i] * [6.0, 9.0, 25.0][i]).min(1.5);
            let k = if target > self.level[i] { 2.0 } else { 0.5 };
            self.level[i] += (target - self.level[i]) * (k * dt).min(1.0);
        }
        let want = inp.presence.clamp(0.0, 1.0);
        self.fade += (want - self.fade) * (1.5 * dt).min(1.0);

        // mood → brightness/saturation look
        let sum: f32 = inp.moods.iter().take(MOOD_LOOK.len()).map(|w| w.max(0.0)).sum();
        if sum > 0.0 {
            let (mut val, mut sat) = (0.0, 0.0);
            for (w, (v, s)) in inp.moods.iter().zip(MOOD_LOOK.iter()) {
                let w = w.max(0.0) / sum;
                val += v * w;
                sat += s * w;
            }
            let k = (0.6 * dt).min(1.0);
            self.look.0 += (val - self.look.0) * k;
            self.look.1 += (sat - self.look.1) * k;
        }
        // hues drift: slow rotation (~2–3 min per cycle) + per-hue wandering
        let speed = 0.003 + 0.004 * inp.wow;
        for k in 0..4 {
            let n = self.rand() * 2.0 - 1.0;
            self.hue_vel[k] = (self.hue_vel[k] + n * 0.006 * dt.sqrt()).clamp(-0.006, 0.006) * (1.0 - 0.1 * dt);
            self.hues[k] += (speed + self.hue_vel[k]) * dt;
        }
        let (val, sat) = self.look;
        let [h0, h1, h2, h3] = self.hues;
        self.palette = [hsv(h0, sat, 0.10 * val), hsv(h1, sat, 0.55 * val), hsv(h2, sat * 0.45, 1.0)];
        self.grad = [hsv(h3, sat, 0.30 * val), hsv(h0 + 0.5, sat * 0.9, 0.22 * val)];

        // ripples on new sound events
        if let Some(last) = self.last_events {
            let new = inp.events_total.saturating_sub(last).min(3);
            for _ in 0..new {
                if self.ripples.len() < MAX_RIPPLES {
                    let (x, y) = (self.rand() * 0.8 + 0.1, self.rand() * 0.4 + 0.45);
                    self.ripples.push(Ripple { x, y, age: 0.0, life: 7.0 + 4.0 * inp.space });
                }
            }
        }
        self.last_events = Some(inp.events_total);
        for r in &mut self.ripples {
            r.age += dt;
        }
        self.ripples.retain(|r| r.age < r.life);

        // fireflies follow a slowly turning flow field
        let t = self.t;
        let seed = self.seed;
        let energy = 0.4 + self.level[1];
        for f in &mut self.flies {
            let a = fbm(f.x * 0.012, f.y * 0.012 + t * 0.03, seed ^ 99) * std::f32::consts::TAU * 2.0;
            f.x += a.cos() * f.speed * energy * 5.0 * dt;
            f.y += a.sin() * f.speed * energy * 5.0 * dt - 1.0 * dt;
            f.phase += dt * (0.35 + 0.6 * f.speed);
            if f.x < 0.0 {
                f.x += W as f32;
            }
            if f.x >= W as f32 {
                f.x -= W as f32;
            }
            if f.y < 0.0 {
                f.y += H as f32;
            }
            if f.y >= H as f32 {
                f.y -= H as f32;
            }
        }
    }

    fn render(&mut self, inp: &VizInput) {
        let [deep, mid, hi] = self.palette;
        let [g0, g1] = self.grad;
        let [la, lf, lt] = self.style.layers();
        let (low, midb, high) = (self.level[0], self.level[1], self.level[2]);
        let t = self.t;
        let seed = self.seed & 0xffff_0000 | 0x51;
        let bright = 0.55 + 0.9 * inp.brightness;
        let fade = self.fade;

        // 1) noise on a quarter-res grid (the expensive part), bilinear later
        for gy in 0..=GH {
            let v = gy as f32 / GH as f32;
            for gx in 0..=GW {
                let u = gx as f32 / GW as f32;
                let i = gy * (GW + 1) + gx;
                self.grid[0][i] = fbm(u * 2.2 + t * 0.035, v * 1.6 - t * 0.025, seed);
                if la > 0.0 {
                    let n1 = fbm(u * 1.6 + t * 0.06, v * 1.1 - t * 0.035, seed ^ 3);
                    self.grid[1][i] = 0.32 + 0.12 * (u * 3.0 + t * 0.12 + n1 * 2.0).sin();
                    self.grid[2][i] = fbm(u * 3.2 + n1 * 2.2, v * 2.0 + t * 0.08, seed ^ 5);
                }
            }
        }
        // 2) per-column ribbon heights
        let mut ribbons = vec![[0.0f32; 5]; W];
        if lt > 0.0 {
            for (x, col) in ribbons.iter_mut().enumerate() {
                let u = x as f32 / W as f32;
                for (i, yk) in col.iter_mut().enumerate() {
                    let fi = i as f32;
                    *yk = 0.55
                        + fi * 0.09
                        + (0.03 + 0.08 * low) * (u * (4.0 + fi * 1.7) + t * (0.4 + fi * 0.1) + fi).sin()
                        + 0.02 * (u * 13.0 - t * 0.9 + fi * 2.0).sin() * (0.3 + midb);
                }
            }
        }
        let rib_col: [[f32; 3]; 5] = [0, 1, 2, 3, 4].map(|i| lerp3(mid, hi, 0.5 + 0.1 * i as f32));
        let aspect = W as f32 / H as f32;
        let ripples = self.ripples.clone();
        // rays ≈ x^(2+k), k from brightness (avoids powf per pixel)
        let exponent_k = (1.0 - 1.4 * inp.brightness).clamp(0.0, 1.0);
        let curtain_w = 1.0 / (0.02 + 0.05 * inp.space);
        let gw = GW as f32 / W as f32;
        let gh = GH as f32 / H as f32;
        let grid = &self.grid;
        let buf = &mut self.buf;

        for y in 0..H {
            let v = y as f32 / H as f32;
            let gyf = y as f32 * gh;
            let gy0 = (gyf as usize).min(GH - 1);
            let fy = gyf - gy0 as f32;
            let vy = v - 0.5;
            for x in 0..W {
                let u = x as f32 / W as f32;
                let gxf = x as f32 * gw;
                let gx0 = (gxf as usize).min(GW - 1);
                let fx = gxf - gx0 as f32;
                let i00 = gy0 * (GW + 1) + gx0;
                let sample = |g: &Vec<f32>| {
                    let a = g[i00] + (g[i00 + 1] - g[i00]) * fx;
                    let b = g[i00 + GW + 1] + (g[i00 + GW + 2] - g[i00 + GW + 1]) * fx;
                    a + (b - a) * fy
                };
                let neb = sample(&grid[0]);
                // multi-colour gradient: deep → g0 across, g1 rising from below, nebula tint
                let bg = lerp3(lerp3(deep, g0, u), g1, v * 0.75);
                let mut c = lerp3(bg, mid, neb * 0.45);

                if la > 0.0 {
                    let centre = sample(&grid[1]);
                    let n2 = sample(&grid[2]);
                    let dv = v - centre;
                    let q = dv * dv * curtain_w;
                    if q < 6.0 {
                        let curtain = (-q).exp();
                        let xr = (n2 * 1.3).min(1.6);
                        let rays = xr * xr * (1.0 - exponent_k + exponent_k * xr);
                        let g = curtain * rays * (0.6 + 1.6 * low) * la * bright;
                        let col = lerp3(mid, hi, (n2 * 1.2).min(1.0));
                        for k in 0..3 {
                            c[k] += col[k] * g;
                        }
                    }
                }

                if lt > 0.0 {
                    let col_y = &ribbons[x];
                    for i in 0..5 {
                        let d = v - col_y[i];
                        if d.abs() < 0.05 {
                            let g = (-(d * d) * 4000.0).exp()
                                * (0.25 + 0.75 * midb)
                                * lt
                                * bright
                                * (1.0 - i as f32 * 0.12);
                            for k in 0..3 {
                                c[k] += rib_col[i][k] * g;
                            }
                        }
                        // soft fill under each ribbon
                        if d > 0.0 {
                            for k in 0..3 {
                                c[k] += deep[k] * 0.06 * lt;
                            }
                        }
                    }
                }

                for r in &ripples {
                    let p = r.age / r.life;
                    let dx = (u - r.x) * aspect;
                    let dy = v - r.y;
                    let d = (dx * dx + dy * dy).sqrt() - p * 0.45;
                    if d.abs() < 0.06 {
                        let g = (-(d * d) * 1500.0).exp() * (1.0 - p) * (1.0 - p) * 0.55 * bright;
                        for k in 0..3 {
                            c[k] += hi[k] * g;
                        }
                    }
                }

                // vignette
                let vx = u - 0.5;
                let vig = (1.0 - (vx * vx + vy * vy) * 1.1).max(0.0) * fade;
                for ch in c.iter_mut() {
                    *ch *= vig;
                }
                buf[y * W + x] = c;
            }
        }

        // fireflies: additive gaussian splats
        if lf > 0.0 {
            let count = ((0.15 + 0.85 * inp.density) * MAX_FIREFLIES as f32) as usize;
            for f in self.flies.iter().take(count) {
                let tw = 0.5 + 0.5 * f.phase.sin();
                let g = tw * tw * (0.35 + 1.4 * high + 0.4 * inp.bloom) * lf * fade * bright;
                if g < 0.02 {
                    continue;
                }
                let r = f.size * (1.0 + inp.bloom);
                let ri = r.ceil() as i32 + 1;
                let (cx, cy) = (f.x as i32, f.y as i32);
                for yy in (cy - ri).max(0)..(cy + ri + 1).min(H as i32) {
                    for xx in (cx - ri).max(0)..(cx + ri + 1).min(W as i32) {
                        let dx = xx as f32 - f.x;
                        let dy = yy as f32 - f.y;
                        let w = (-(dx * dx + dy * dy) / (r * r * 0.5)).exp() * g;
                        let px = &mut self.buf[yy as usize * W + xx as usize];
                        for k in 0..3 {
                            px[k] += hi[k] * w * 1.4;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(playing: bool, events: u64) -> VizInput {
        let presence = if playing { 1.0 } else { 0.15 };
        VizInput {
            dt: 1.0 / 30.0,
            bands: [0.1, 0.05, 0.01],
            brightness: 0.5,
            density: 0.5,
            wow: 0.3,
            bloom: 0.2,
            space: 0.6,
            moods: vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.5],
            events_total: events,
            presence,
        }
    }

    fn mean_luma(v: &Visualizer) -> f32 {
        v.buf.iter().map(|c| c[0] + c[1] + c[2]).sum::<f32>() / v.buf.len() as f32
    }

    #[test]
    fn renders_finite_and_reacts_to_playing() {
        let mut v = Visualizer::new(1);
        for _ in 0..90 {
            v.frame(&input(true, 0));
        }
        assert!(v.buf.iter().all(|c| c.iter().all(|x| x.is_finite() && *x >= 0.0)));
        let on = mean_luma(&v);
        for _ in 0..150 {
            v.frame(&input(false, 0));
        }
        let off = mean_luma(&v);
        assert!(on > 0.02 && off < on * 0.5, "on {on} off {off}");
    }

    /// Frame budget: the visualizer runs on the UI thread at ~30 fps.
    #[test]
    fn mood_hue_follows_dominant_mood() {
        assert!((mood_hue(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]) - 0.38).abs() < 1e-4);
        assert!((mood_hue(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]) - 0.07).abs() < 1e-4);
        assert_eq!(mood_hue(&[0.0; 6]), 0.38);
        let c = cover_pixels(3, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.5);
        assert_eq!((c.width(), c.height()), (W as u32, H as u32));
        assert!(c.as_slice().iter().any(|p| p.r as u32 + p.g as u32 + p.b as u32 > 60), "not black");
    }

    #[test]
    fn frame_fits_budget() {
        let mut v = Visualizer::new(3);
        v.frame(&input(true, 0));
        let n = 60;
        let start = std::time::Instant::now();
        for i in 0..n {
            v.frame(&input(true, i / 10));
        }
        let ms = start.elapsed().as_secs_f32() * 1000.0 / n as f32;
        eprintln!("viz frame: {ms:.2} ms");
        // generous bound (tests run in parallel); release target is < 8 ms
        let limit = if cfg!(debug_assertions) { 80.0 } else { 16.0 };
        assert!(ms < limit, "{ms} ms per frame");
    }

    #[test]
    fn colours_drift_over_time() {
        let mut v = Visualizer::new(4);
        v.frame(&input(true, 0));
        let h0 = v.hues;
        for _ in 0..(30 * 120) {
            v.update(&input(true, 0)); // two minutes, no rendering needed
        }
        let moved = v.hues.iter().zip(h0.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(moved > 0.1, "hues moved only {moved}");
    }

    #[test]
    fn events_spawn_ripples_and_styles_parse() {
        let mut v = Visualizer::new(2);
        v.frame(&input(true, 5));
        v.frame(&input(true, 7));
        assert_eq!(v.ripples.len(), 2);
        for s in Style::ALL {
            assert_eq!(Style::from_key(s.key()), Some(s));
        }
    }
}

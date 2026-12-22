//! Living scene overlay for worlds with a cover image. spec://vibe#gui-redesign
//!
//! A transparent RGBA particle layer drawn over the cover: rain streaks, snow,
//! embers, fireflies, pollen. Every layer is driven by the world's *configured*
//! sound weights (a source at 0 never shows), wind tilts and speeds it up.
//! Thunder events give a soft, slow brightening (no strobe). Also builds the
//! static drifting-mist texture once. Slint-free except for the pixel types.

use slint::{Rgba8Pixel, SharedPixelBuffer};

pub const SW: usize = 640;
pub const SH: usize = 360;

/// What the scene listens to.
#[derive(Clone, Debug, Default)]
pub struct SceneInput {
    pub dt: f32,
    pub rain: f32,
    pub snow: f32,
    pub fire: f32,
    pub wind: f32,
    /// night/dusk creatures (fireflies)
    pub fireflies: f32,
    /// daytime motes (insects, birds, countryside)
    pub pollen: f32,
    /// a thunder event just happened
    pub thunder: bool,
    /// 0..1: playing = 1, fades to 0 on pause/stop
    pub presence: f32,
    pub reduced_motion: bool,
    /// drifting mist: opacity 0..1 and horizontal phase 0..1
    pub mist: f32,
    pub mist_shift: f32,
    /// 0..1: free-floating sparks tinted with the cover's palette
    pub sparkle: f32,
}

#[derive(Clone, Copy, Default)]
struct P {
    x: f32,
    y: f32,
    v: f32,
    phase: f32,
    size: f32,
}

pub struct Scene {
    rng: u32,
    rain: Vec<P>,
    snow: Vec<P>,
    embers: Vec<P>,
    flies: Vec<P>,
    motes: Vec<P>,
    t: f32,
    /// soft thunder glow 0..1
    pub flash: f32,
    /// smoothed layer amounts
    amt: [f32; 5],
    wind: f32,
    mist: SharedPixelBuffer<Rgba8Pixel>,
    /// wandering sparks in the cover's dominant colours
    sparks: Vec<Spark>,
    sparkle: f32,
    palette: Vec<[u8; 3]>,
}

/// A spark wanders on a slowly turning heading and fades in and out.
#[derive(Clone, Copy, Default)]
struct Spark {
    x: f32,
    y: f32,
    heading: f32,
    turn: f32,
    speed: f32,
    size: f32,
    life: f32,
    span: f32,
    color: usize,
}

const SPARKS: usize = 64;
/// Used until a cover palette is known: soft warm white and pale green.
const DEFAULT_PALETTE: [[u8; 3]; 3] = [[255, 240, 210], [200, 235, 190], [190, 215, 240]];

const MAX: [usize; 5] = [700, 420, 70, 36, 50];

impl Scene {
    pub fn new(seed: u32) -> Self {
        let mut s = Self {
            rng: seed | 1,
            rain: Vec::new(),
            snow: Vec::new(),
            embers: Vec::new(),
            flies: Vec::new(),
            motes: Vec::new(),
            t: 0.0,
            flash: 0.0,
            amt: [0.0; 5],
            wind: 0.0,
            mist: mist_texture(seed ^ 0x6d15),
            sparks: Vec::new(),
            sparkle: 0.0,
            palette: DEFAULT_PALETTE.to_vec(),
        };
        s.sparks = (0..SPARKS).map(|_| s.new_spark(true)).collect();
        for (k, n) in MAX.iter().enumerate() {
            let v: Vec<P> = (0..*n).map(|_| s.spawn(k, true)).collect();
            *s.layer(k) = v;
        }
        s
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Tint the sparks with these colours (from palette_from_rgb).
    pub fn set_palette(&mut self, colors: Vec<[u8; 3]>) {
        self.palette = if colors.is_empty() { DEFAULT_PALETTE.to_vec() } else { colors };
        let n = self.palette.len();
        for s in &mut self.sparks {
            s.color %= n;
        }
    }

    fn new_spark(&mut self, anywhere: bool) -> Spark {
        let n = self.palette.len().max(1);
        let span = 6.0 + 10.0 * self.rand();
        Spark {
            x: self.rand() * SW as f32,
            y: SH as f32 * (0.08 + 0.88 * self.rand()),
            heading: self.rand() * std::f32::consts::TAU,
            turn: (self.rand() - 0.5) * 0.8,
            speed: 6.0 + 14.0 * self.rand(),
            size: 0.9 + 1.6 * self.rand(),
            life: if anywhere { self.rand() * span } else { 0.0 },
            span,
            color: (self.rand() * n as f32) as usize % n,
        }
    }

    fn layer(&mut self, k: usize) -> &mut Vec<P> {
        match k {
            0 => &mut self.rain,
            1 => &mut self.snow,
            2 => &mut self.embers,
            3 => &mut self.flies,
            _ => &mut self.motes,
        }
    }

    fn spawn(&mut self, k: usize, anywhere: bool) -> P {
        let (w, h) = (SW as f32, SH as f32);
        let x = self.rand() * w * 1.2 - w * 0.1;
        let y = if anywhere { self.rand() * h } else { -10.0 };
        let (r1, r2) = (self.rand(), self.rand());
        match k {
            0 => P { x, y, v: 420.0 + 260.0 * r1, phase: r2, size: 8.0 + 9.0 * r2 },
            1 => P { x, y, v: 28.0 + 40.0 * r1, phase: r2 * std::f32::consts::TAU, size: 0.7 + 1.3 * r2 },
            2 => {
                let ex = w * (0.42 + 0.16 * r1);
                let ey = if anywhere { h * (0.55 + 0.45 * self.rand()) } else { h * (0.92 + 0.06 * r2) };
                P {
                    x: ex,
                    y: ey,
                    v: 20.0 + 35.0 * r2,
                    phase: self.rand() * std::f32::consts::TAU,
                    size: 0.8 + 0.9 * self.rand(),
                }
            }
            3 => P {
                x: self.rand() * w,
                y: h * (0.45 + 0.5 * r1),
                v: 4.0 + 6.0 * r2,
                phase: self.rand() * std::f32::consts::TAU,
                size: 1.6 + self.rand(),
            },
            _ => P {
                x: self.rand() * w,
                y: h * (0.2 + 0.7 * r1),
                v: 3.0 + 5.0 * r2,
                phase: self.rand() * std::f32::consts::TAU,
                size: 0.6 + 0.6 * self.rand(),
            },
        }
    }

    /// Advance and draw one RGBA frame.
    pub fn frame(&mut self, inp: &SceneInput) -> SharedPixelBuffer<Rgba8Pixel> {
        let dt = inp.dt.clamp(0.0, 0.1);
        self.t += dt;
        // smooth amounts: τ ≈ 1.5 s (1 - e^(-dt/τ))
        let k = 1.0 - (-dt / 1.5).exp();
        let want = [inp.rain, inp.snow, inp.fire, inp.fireflies, inp.pollen];
        for (i, (amt, want)) in self.amt.iter_mut().zip(want).enumerate() {
            // reduced motion keeps only a calm rain layer
            let w = if inp.reduced_motion && i != 0 { 0.0 } else { want.clamp(0.0, 1.0) * inp.presence };
            *amt += (w - *amt) * k;
        }
        self.wind += (inp.wind.clamp(0.0, 1.0) - self.wind) * k;
        let want_sparkle = if inp.reduced_motion { 0.0 } else { inp.sparkle.clamp(0.0, 1.0) * inp.presence };
        self.sparkle += (want_sparkle - self.sparkle) * k;
        if inp.thunder && !inp.reduced_motion {
            self.flash = self.flash.max(1.0);
        }
        // slow glow decay (~2 s), never a hard strobe
        self.flash *= (-dt / 0.9).exp();

        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(SW as u32, SH as u32);
        let px = buf.make_mut_slice();
        // mist is baked into this one layer (no extra translucent layers in the UI)
        if inp.mist > 0.01 {
            let (mw, mh) = (self.mist.width() as usize, self.mist.height() as usize);
            let m = self.mist.as_slice();
            let y0 = SH / 4;
            let a = (inp.mist.clamp(0.0, 1.0) * 256.0) as u32;
            let shift = (inp.mist_shift.rem_euclid(1.0) * mw as f32) as usize;
            for y in y0..SH {
                let my = ((y - y0) * mh / (SH - y0)).min(mh - 1);
                let row = &m[my * mw..(my + 1) * mw];
                let out = &mut px[y * SW..(y + 1) * SW];
                for (x, o) in out.iter_mut().enumerate() {
                    let s = row[(x * mw / SW + shift) % mw];
                    let f = |c: u8| ((c as u32 * a) >> 8) as u8;
                    *o = Rgba8Pixel { r: f(s.r), g: f(s.g), b: f(s.b), a: f(s.a) };
                }
            }
        }
        let (w, h) = (SW as f32, SH as f32);
        let wind = self.wind;
        let calm = if inp.reduced_motion { 0.35 } else { 1.0 };
        let t = self.t;

        // rain: thin slanted streaks
        let n = (self.amt[0] * MAX[0] as f32) as usize;
        let slant = 0.12 + 0.45 * wind;
        for i in 0..MAX[0] {
            let mut p = self.rain[i];
            p.y += p.v * dt * calm;
            p.x += p.v * slant * dt * calm;
            if p.y > h + 20.0 || p.x > w + 20.0 {
                p = self.spawn(0, false);
            }
            self.rain[i] = p;
            if i < n {
                let a = 0.16 + 0.22 * p.phase;
                line(px, p.x, p.y, p.x - p.size * slant, p.y - p.size, [205, 218, 232], a);
            }
        }
        // snow: drifting flakes
        let n = (self.amt[1] * MAX[1] as f32) as usize;
        for i in 0..MAX[1] {
            let mut p = self.snow[i];
            p.y += p.v * dt * calm;
            p.x += ((t * 0.7 + p.phase).sin() * 12.0 + wind * 90.0) * dt * calm;
            if p.y > h + 4.0 || p.x > w + 8.0 {
                p = self.spawn(1, false);
            }
            self.snow[i] = p;
            if i < n {
                dot(px, p.x, p.y, p.size, [236, 242, 246], 0.75);
            }
        }
        // embers: rise from the fire, flicker, fade with height
        let n = (self.amt[2] * MAX[2] as f32) as usize;
        for i in 0..MAX[2] {
            let mut p = self.embers[i];
            p.y -= p.v * dt * calm;
            p.x += ((t * 1.3 + p.phase).sin() * 10.0 + wind * 25.0) * dt * calm;
            if p.y < h * 0.35 {
                p = self.spawn(2, false);
            }
            self.embers[i] = p;
            if i < n {
                let life = ((p.y - h * 0.35) / (h * 0.6)).clamp(0.0, 1.0);
                let flick = 0.6 + 0.4 * (t * 9.0 + p.phase * 3.0).sin();
                dot(px, p.x, p.y, p.size, [255, 170, 90], life * flick);
            }
        }
        // fireflies: slow wander, slow blink
        let n = (self.amt[3] * MAX[3] as f32) as usize;
        for i in 0..MAX[3] {
            let mut p = self.flies[i];
            p.x += (t * 0.3 + p.phase).cos() * p.v * dt * calm;
            p.y += (t * 0.23 + p.phase * 1.7).sin() * p.v * 0.6 * dt * calm;
            self.flies[i] = p;
            if i < n {
                let blink = ((t * 0.8 + p.phase).sin() * 0.5 + 0.5).powi(3);
                glow(px, p.x, p.y, p.size * 2.2, [200, 235, 140], blink * 0.85);
            }
        }
        // pollen / dust motes in daylight
        let n = (self.amt[4] * MAX[4] as f32) as usize;
        for i in 0..MAX[4] {
            let mut p = self.motes[i];
            p.x += ((t * 0.2 + p.phase).cos() * p.v + wind * 20.0) * dt * calm;
            p.y += (t * 0.15 + p.phase).sin() * p.v * 0.5 * dt * calm;
            if p.x > w + 4.0 {
                p.x -= w + 8.0;
            }
            self.motes[i] = p;
            if i < n {
                dot(px, p.x, p.y, p.size, [255, 244, 214], 0.45);
            }
        }
        // sparks: random wandering glows in the cover's own colours
        let n = (self.sparkle * SPARKS as f32) as usize;
        for i in 0..SPARKS {
            let mut s = self.sparks[i];
            s.life += dt;
            // the heading drifts randomly, so paths curl instead of going straight
            s.turn = (s.turn + (self.rand() - 0.5) * 1.2 * dt).clamp(-0.9, 0.9);
            s.heading += s.turn * dt;
            s.x += (s.heading.cos() * s.speed + wind * 18.0) * dt * calm;
            s.y += (s.heading.sin() * s.speed * 0.7 - 2.0) * dt * calm;
            let out = s.x < -12.0 || s.x > w + 12.0 || s.y < -12.0 || s.y > h + 12.0;
            if s.life > s.span || out {
                s = self.new_spark(false);
            }
            self.sparks[i] = s;
            if i < n {
                // fade in, hold, fade out; a gentle shimmer on top
                let f = s.life / s.span;
                let env = (f * 4.0).min(1.0) * ((1.0 - f) * 3.0).min(1.0);
                let shimmer = 0.75 + 0.25 * (t * 2.3 + s.heading * 3.0).sin();
                let c = self.palette.get(s.color).copied().unwrap_or([255, 240, 210]);
                glow(px, s.x, s.y, s.size * 1.6, c, env * shimmer * 0.7);
                dot(px, s.x, s.y, s.size * 0.5, [255, 255, 255], env * 0.35);
            }
        }
        buf
    }
}

#[inline]
fn blend(px: &mut [Rgba8Pixel], x: i32, y: i32, c: [u8; 3], a: f32) {
    if x < 0 || y < 0 || x >= SW as i32 || y >= SH as i32 || a <= 0.0 {
        return;
    }
    let p = &mut px[y as usize * SW + x as usize];
    // premultiplied-alpha "over" onto a transparent layer
    let a = a.min(1.0);
    let inv = 1.0 - a;
    p.r = (c[0] as f32 * a + p.r as f32 * inv) as u8;
    p.g = (c[1] as f32 * a + p.g as f32 * inv) as u8;
    p.b = (c[2] as f32 * a + p.b as f32 * inv) as u8;
    p.a = (255.0 * a + p.a as f32 * inv) as u8;
}

fn line(px: &mut [Rgba8Pixel], x0: f32, y0: f32, x1: f32, y1: f32, c: [u8; 3], a: f32) {
    let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as i32).max(1);
    for s in 0..=steps {
        let f = s as f32 / steps as f32;
        // tail fades out
        blend(px, (x0 + (x1 - x0) * f) as i32, (y0 + (y1 - y0) * f) as i32, c, a * (1.0 - f * 0.8));
    }
}

fn dot(px: &mut [Rgba8Pixel], x: f32, y: f32, r: f32, c: [u8; 3], a: f32) {
    let ri = r.ceil() as i32;
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            let k = (1.0 - d / (r + 0.5)).clamp(0.0, 1.0);
            blend(px, x as i32 + dx, y as i32 + dy, c, a * k);
        }
    }
}

fn glow(px: &mut [Rgba8Pixel], x: f32, y: f32, r: f32, c: [u8; 3], a: f32) {
    let ri = (r * 2.0).ceil() as i32;
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d2 = (dx * dx + dy * dy) as f32 / (r * r);
            blend(px, x as i32 + dx, y as i32 + dy, c, a * (-d2).exp());
        }
    }
}

/// Dominant colours of a cover for its sparks: vivid, light hues weighted by
/// how much of the picture they cover, lifted so they glow over the image.
/// `rgb` is packed RGB (`w * h * 3` bytes).
pub fn palette_from_rgb(rgb: &[u8], w: usize, h: usize) -> Vec<[u8; 3]> {
    const BINS: usize = 12;
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Vec::new();
    }
    let mut weight = [0f32; BINS];
    let mut sum = [[0f32; 3]; BINS];
    let (sx, sy) = ((w / 96).max(1), (h / 54).max(1));
    for y in (0..h).step_by(sy) {
        for x in (0..w).step_by(sx) {
            let i = (y * w + x) * 3;
            let (r, g, b) = (rgb[i] as f32 / 255.0, rgb[i + 1] as f32 / 255.0, rgb[i + 2] as f32 / 255.0);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
            // ignore near-black and grey pixels: they make dull sparks
            if max < 0.18 || sat < 0.12 {
                continue;
            }
            let d = max - min;
            let hue = if d <= f32::EPSILON {
                0.0
            } else if max == r {
                ((g - b) / d).rem_euclid(6.0)
            } else if max == g {
                (b - r) / d + 2.0
            } else {
                (r - g) / d + 4.0
            } / 6.0;
            let bin = ((hue * BINS as f32) as usize).min(BINS - 1);
            let wgt = sat * max * max;
            weight[bin] += wgt;
            for (s, c) in sum[bin].iter_mut().zip([r, g, b]) {
                *s += c * wgt;
            }
        }
    }
    let mut order: Vec<usize> = (0..BINS).filter(|&b| weight[b] > 0.0).collect();
    order.sort_by(|a, b| weight[*b].total_cmp(&weight[*a]));
    let total: f32 = weight.iter().sum();
    order
        .into_iter()
        .take(3)
        .filter(|&b| weight[b] >= total * 0.06)
        .map(|b| {
            let c = sum[b].map(|s| s / weight[b]);
            // lift to a light, glowing tint of the same hue
            let max = c[0].max(c[1]).max(c[2]).max(1e-3);
            c.map(|v| ((v / max * 0.75 + 0.25) * 255.0).round().clamp(0.0, 255.0) as u8)
        })
        .collect()
}

/// Horizontally tileable soft mist (built once).
pub fn mist_texture(seed: u32) -> SharedPixelBuffer<Rgba8Pixel> {
    const MW: usize = 512;
    const MH: usize = 256;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(MW as u32, MH as u32);
    let px = buf.make_mut_slice();
    let hash = |x: i32, y: i32, o: u32| {
        let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ seed ^ o;
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        (h ^ (h >> 16)) as f32 / u32::MAX as f32
    };
    // value noise, periodic in x with period `per` cells
    let noise = |x: f32, y: f32, per: i32, o: u32| {
        let (xi, yi) = (x.floor() as i32, y.floor() as i32);
        let (fx, fy) = (x - xi as f32, y - yi as f32);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let at = |a: i32, b: i32| hash(a.rem_euclid(per), b, o);
        let a = at(xi, yi) + (at(xi + 1, yi) - at(xi, yi)) * s(fx);
        let b = at(xi, yi + 1) + (at(xi + 1, yi + 1) - at(xi, yi + 1)) * s(fx);
        a + (b - a) * s(fy)
    };
    for y in 0..MH {
        for x in 0..MW {
            let (u, v) = (x as f32 / MW as f32, y as f32 / MH as f32);
            let n = 0.55 * noise(u * 4.0, v * 2.0, 4, 1)
                + 0.3 * noise(u * 8.0, v * 4.0, 8, 2)
                + 0.15 * noise(u * 16.0, v * 8.0, 16, 3);
            // denser towards the lower middle band
            let band = (1.0 - ((v - 0.62) / 0.38).powi(2)).clamp(0.0, 1.0);
            let a = ((n - 0.35) * 1.6).clamp(0.0, 1.0) * band;
            let a8 = (a * 200.0) as u8;
            // premultiplied soft white
            let c = (a * 214.0) as u8;
            px[y * MW + x] = Rgba8Pixel { r: c, g: c.saturating_add(4).min(a8), b: c.saturating_add(6).min(a8), a: a8 };
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(b: &SharedPixelBuffer<Rgba8Pixel>) -> usize {
        b.as_slice().iter().filter(|p| p.a > 8).count()
    }

    #[test]
    fn silent_sources_draw_nothing() {
        let mut s = Scene::new(7);
        let inp = SceneInput { dt: 0.033, presence: 1.0, ..Default::default() };
        for _ in 0..60 {
            s.frame(&inp);
        }
        assert_eq!(coverage(&s.frame(&inp)), 0, "no configured source → empty layer");
    }

    #[test]
    fn rain_shows_and_fades_on_pause() {
        let mut s = Scene::new(7);
        let mut inp = SceneInput { dt: 0.033, rain: 0.8, presence: 1.0, ..Default::default() };
        for _ in 0..150 {
            s.frame(&inp);
        }
        let on = coverage(&s.frame(&inp));
        assert!(on > 1000, "rain visible: {on}");
        inp.presence = 0.0;
        for _ in 0..300 {
            s.frame(&inp);
        }
        assert!(coverage(&s.frame(&inp)) < on / 20, "fades out on pause");
    }

    #[test]
    fn thunder_glow_is_soft_and_reduced_motion_disables_it() {
        let mut s = Scene::new(1);
        let mut inp = SceneInput { dt: 0.033, thunder: true, presence: 1.0, ..Default::default() };
        s.frame(&inp);
        inp.thunder = false;
        let first = s.flash;
        s.frame(&inp);
        assert!(s.flash < first && s.flash > first * 0.9, "decays slowly, no strobe");
        let mut r = Scene::new(1);
        r.frame(&SceneInput { thunder: true, reduced_motion: true, dt: 0.033, presence: 1.0, ..Default::default() });
        assert_eq!(r.flash, 0.0);
    }

    #[test]
    fn frame_is_cheap() {
        let mut s = Scene::new(3);
        let inp = SceneInput {
            dt: 0.033,
            rain: 1.0,
            snow: 1.0,
            fire: 1.0,
            fireflies: 1.0,
            pollen: 1.0,
            presence: 1.0,
            ..Default::default()
        };
        for _ in 0..100 {
            s.frame(&inp);
        }
        let t = std::time::Instant::now();
        for _ in 0..30 {
            s.frame(&inp);
        }
        let ms = t.elapsed().as_secs_f32() * 1000.0 / 30.0;
        eprintln!("scene frame: {ms:.2} ms");
        assert!(ms < 8.0, "{ms} ms per frame");
    }

    #[test]
    fn palette_follows_the_cover() {
        // a warm orange picture with some green
        let (w, h) = (64, 36);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for i in 0..w * h {
            let c = if i % 4 == 0 { [40, 160, 60] } else { [230, 120, 30] };
            rgb.extend_from_slice(&c);
        }
        let p = palette_from_rgb(&rgb, w, h);
        assert!(!p.is_empty() && p.len() <= 3);
        assert!(p[0][0] > p[0][2], "dominant colour is warm: {:?}", p[0]);
        assert!(p.iter().any(|c| c[1] > c[0]), "the green accent is kept: {p:?}");
        // grey / black pictures give no palette (the default is used)
        assert!(palette_from_rgb(&vec![20u8; w * h * 3], w, h).is_empty());
    }

    #[test]
    fn sparks_show_with_the_palette_and_respect_reduced_motion() {
        let mut s = Scene::new(9);
        s.set_palette(vec![[255, 120, 40]]);
        let mut inp = SceneInput { dt: 0.033, sparkle: 1.0, presence: 1.0, ..Default::default() };
        for _ in 0..120 {
            s.frame(&inp);
        }
        let f = s.frame(&inp);
        assert!(coverage(&f) > 100, "sparks visible");
        assert!(f.as_slice().iter().any(|p| p.a > 30 && p.r > p.b), "tinted by the palette");
        inp.reduced_motion = true;
        for _ in 0..300 {
            s.frame(&inp);
        }
        assert!(coverage(&s.frame(&inp)) < 20, "reduced motion: no sparks");
    }

    #[test]
    fn mist_tiles_horizontally() {
        let m = mist_texture(5);
        let w = m.width() as usize;
        let s = m.as_slice();
        let mut diff = 0i32;
        for y in 0..m.height() as usize {
            diff = diff.max((s[y * w].a as i32 - s[y * w + w - 1].a as i32).abs());
        }
        assert!(diff < 24, "seam {diff}");
        assert!(s.iter().any(|p| p.a > 40));
    }
}

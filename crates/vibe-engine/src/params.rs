//! Moods and macro parameters. spec://vibe#moods

/// What is audible. spec://vibe#modes
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Synth ambient + samples.
    #[default]
    Full,
    /// Only the generated/recorded sound primitives (synth voices off, CPU saved).
    Samples,
    /// Only the synthesized ambient.
    Synth,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Full, Mode::Samples, Mode::Synth];
    pub fn key(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Samples => "samples",
            Mode::Synth => "synth",
        }
    }
    pub fn from_key(k: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.key() == k)
    }
    /// (synth gate, samples gate)
    pub fn gates(self) -> (f32, f32) {
        match self {
            Mode::Full => (1.0, 1.0),
            Mode::Samples => (0.0, 1.0),
            Mode::Synth => (1.0, 0.0),
        }
    }
}

/// Continuous macro parameters, all normalized 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Param {
    Brightness = 0,
    Density,
    Warmth,
    Space,
    Decay,
    TapeFeedback,
    TapeWow,
    NoiseColor,
    Bloom,
    Drone,
    Pad,
    Modal,
    NoiseBed,
}

pub const PARAM_COUNT: usize = 13;

impl Param {
    pub const ALL: [Param; PARAM_COUNT] = [
        Param::Brightness,
        Param::Density,
        Param::Warmth,
        Param::Space,
        Param::Decay,
        Param::TapeFeedback,
        Param::TapeWow,
        Param::NoiseColor,
        Param::Bloom,
        Param::Drone,
        Param::Pad,
        Param::Modal,
        Param::NoiseBed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Param::Brightness => "brightness",
            Param::Density => "density",
            Param::Warmth => "warmth",
            Param::Space => "space",
            Param::Decay => "decay",
            Param::TapeFeedback => "tape",
            Param::TapeWow => "wow",
            Param::NoiseColor => "noise_color",
            Param::Bloom => "bloom",
            Param::Drone => "drone",
            Param::Pad => "pad",
            Param::Modal => "modal",
            Param::NoiseBed => "noise_bed",
        }
    }

    pub fn from_key(key: &str) -> Option<Param> {
        Param::ALL.into_iter().find(|p| p.key() == key)
    }

    pub fn idx(self) -> usize {
        self as usize
    }
}

/// Musical scale as semitone offsets from the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    MajorPentatonic,
    MinorPentatonic,
    Ionian,
    Dorian,
    Aeolian,
    Lydian,
    Phrygian,
}

impl Scale {
    pub fn steps(self) -> &'static [u8] {
        match self {
            Scale::MajorPentatonic => &[0, 2, 4, 7, 9],
            Scale::MinorPentatonic => &[0, 3, 5, 7, 10],
            Scale::Ionian => &[0, 2, 4, 5, 7, 9, 11],
            Scale::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Scale::Aeolian => &[0, 2, 3, 5, 7, 8, 10],
            Scale::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            Scale::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
        }
    }

    /// Frequency of scale degree `degree` (may exceed the scale length → next octaves).
    pub fn degree_hz(self, root_hz: f32, degree: usize) -> f32 {
        let steps = self.steps();
        let octave = degree / steps.len();
        let semis = steps[degree % steps.len()] as f32 + 12.0 * octave as f32;
        root_hz * (semis / 12.0).exp2()
    }
}

/// A mood: a named point in parameter space.
#[derive(Clone, Debug, PartialEq)]
pub struct Mood {
    pub key: &'static str,
    pub root_hz: f32,
    pub scale: Scale,
    pub values: [f32; PARAM_COUNT],
}

/// Built-in moods. Order is the mood index used by [`MoodWeights`].
pub fn builtin_moods() -> Vec<Mood> {
    // brightness, density, warmth, space, decay, tape, wow, noise_color, bloom, drone, pad, modal, noise_bed
    vec![
        Mood {
            key: "calm",
            root_hz: 110.0,
            scale: Scale::MajorPentatonic,
            values: [0.45, 0.35, 0.30, 0.60, 0.60, 0.50, 0.20, 0.60, 0.10, 0.50, 0.80, 0.20, 0.20],
        },
        Mood {
            key: "dark",
            root_hz: 73.42,
            scale: Scale::Phrygian,
            values: [0.20, 0.25, 0.60, 0.80, 0.85, 0.70, 0.35, 0.90, 0.25, 0.90, 0.40, 0.15, 0.35],
        },
        Mood {
            key: "frozen",
            root_hz: 82.41,
            scale: Scale::Lydian,
            values: [0.75, 0.20, 0.10, 0.95, 0.95, 0.40, 0.10, 0.20, 0.35, 0.30, 0.50, 0.60, 0.50],
        },
        Mood {
            key: "warm",
            root_hz: 87.31,
            scale: Scale::Ionian,
            values: [0.40, 0.45, 0.80, 0.45, 0.50, 0.60, 0.50, 0.70, 0.10, 0.60, 0.70, 0.30, 0.15],
        },
        Mood {
            key: "ethereal",
            root_hz: 130.81,
            scale: Scale::Lydian,
            values: [0.85, 0.40, 0.20, 1.00, 1.00, 0.80, 0.25, 0.40, 0.40, 0.20, 0.90, 0.40, 0.10],
        },
        Mood {
            key: "night",
            root_hz: 61.74,
            scale: Scale::MinorPentatonic,
            values: [0.25, 0.20, 0.50, 0.70, 0.75, 0.55, 0.30, 0.85, 0.20, 0.70, 0.50, 0.25, 0.45],
        },
    ]
}

pub const MAX_MOODS: usize = 8;

/// Mood mix weights (index = position in [`builtin_moods`]). Need not be normalized.
pub type MoodWeights = [f32; MAX_MOODS];

/// Result of blending moods.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blended {
    pub root_hz: f32,
    pub scale: Scale,
    pub values: [f32; PARAM_COUNT],
}

/// Weighted interpolation of continuous params; discrete ones (root, scale)
/// come from the heaviest mood. Returns `None` if all weights are ≤ 0.
pub fn blend(moods: &[Mood], weights: &MoodWeights) -> Option<Blended> {
    let mut total = 0.0;
    let mut values = [0.0f32; PARAM_COUNT];
    let mut best: Option<(usize, f32)> = None;
    for (i, mood) in moods.iter().enumerate().take(MAX_MOODS) {
        let w = weights[i].max(0.0);
        if w <= 0.0 {
            continue;
        }
        total += w;
        for (acc, v) in values.iter_mut().zip(mood.values.iter()) {
            *acc += w * v;
        }
        if best.map_or(true, |(_, bw)| w > bw) {
            best = Some((i, w));
        }
    }
    let (best_i, _) = best?;
    for v in &mut values {
        *v /= total;
    }
    Some(Blended { root_hz: moods[best_i].root_hz, scale: moods[best_i].scale, values })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_interpolates_and_normalizes() {
        let moods = builtin_moods();
        let mut w = [0.0; MAX_MOODS];
        w[0] = 3.0;
        w[1] = 1.0;
        let b = blend(&moods, &w).unwrap();
        for p in Param::ALL {
            let expect = 0.75 * moods[0].values[p.idx()] + 0.25 * moods[1].values[p.idx()];
            assert!((b.values[p.idx()] - expect).abs() < 1e-6, "{p:?}");
        }
        assert_eq!(b.scale, moods[0].scale);
        assert_eq!(b.root_hz, moods[0].root_hz);
    }

    #[test]
    fn blend_discrete_follows_heaviest() {
        let moods = builtin_moods();
        let mut w = [0.0; MAX_MOODS];
        w[0] = 0.4;
        w[2] = 0.6;
        let b = blend(&moods, &w).unwrap();
        assert_eq!(b.scale, moods[2].scale);
    }

    #[test]
    fn blend_empty_is_none() {
        assert!(blend(&builtin_moods(), &[0.0; MAX_MOODS]).is_none());
        assert!(blend(&builtin_moods(), &[-1.0; MAX_MOODS]).is_none());
    }

    #[test]
    fn param_keys_roundtrip_and_moods_in_range() {
        for p in Param::ALL {
            assert_eq!(Param::from_key(p.key()), Some(p));
        }
        for m in builtin_moods() {
            assert!(m.values.iter().all(|v| (0.0..=1.0).contains(v)), "{}", m.key);
        }
        assert!(builtin_moods().len() <= MAX_MOODS);
    }

    #[test]
    fn scale_degrees_wrap_octaves() {
        let s = Scale::MajorPentatonic;
        assert!((s.degree_hz(100.0, 5) - 200.0).abs() < 1e-3);
        assert!((s.degree_hz(100.0, 0) - 100.0).abs() < 1e-6);
    }
}

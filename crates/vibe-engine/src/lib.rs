//! DH Vibe engine: infinite generative ambient soundscapes.
//!
//! Synth voices blended by moods → tape loop ⇄ FDN feedback network, mixed
//! with sample beds and stochastic events. See `docs/specs/vibe.md`.

pub mod dsp;
pub mod engine;
pub mod error;
pub mod i18n;
pub mod library;
pub mod mixer;
pub mod packs;
pub mod params;
pub mod presets;
pub mod resources;
pub mod respack;
pub mod samples;
pub mod scene;
pub mod voices;
pub mod wav;

pub use engine::{default_device_name, output_devices, Engine};
pub use error::VibeError;
pub use library::{
    decode_buckets, scan_user_dirs, user_dirs_signature, AudioSource, Bucket, Kind, Library, Manifest, SoundLookup,
    TimeOfDay, UserLoadStats, USER_PREFIX,
};
pub use mixer::{Bus, Command, Mixer, Telemetry};
pub use packs::PackFile;
pub use params::{builtin_moods, Mode, Mood, MoodWeights, Param, MAX_MOODS};
pub use presets::{generate, AutoEvolve, Director, GenOptions, Preset, PresetFile, Target};
pub use resources::{PackOrigin, ResourceSet};
pub use respack::{PackKind, ResPack, RespackError};

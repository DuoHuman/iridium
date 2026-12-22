//! Realtime output via cpal (WASAPI on Windows). spec://vibe#threads, spec://vibe#audio-device
//!
//! The [`Mixer`] lives inside the audio callback; UI talks to it only via a
//! lock-free SPSC queue of `Copy` commands and reads lock-free [`Telemetry`].
//!
//! Device handling: follow the system default device (or a preferred one when
//! it is present), and reopen the stream when it fails or the target device
//! changes. A reopen builds a fresh `Mixer` (the sample rate may differ), so
//! the caller must resend its full state — [`Engine::maintain`] says when.

use crate::error::VibeError;
use crate::library::Library;
use crate::mixer::{Command, Mixer, Telemetry};
use crate::params::Mood;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

pub struct Engine {
    stream: Option<cpal::Stream>,
    tx: rtrb::Producer<Command>,
    telemetry: Arc<Telemetry>,
    failed: Arc<AtomicBool>,
    library: Library,
    seed: u64,
    preferred: Option<String>,
    last_check: Instant,
    pub sample_rate: u32,
    pub device_name: String,
    pub categories: Vec<String>,
    pub primitives: Vec<(String, usize, crate::library::Kind)>,
    pub moods: Vec<Mood>,
}

/// Names of all output devices (for a device picker).
pub fn output_devices() -> Vec<String> {
    cpal::default_host().output_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

pub fn default_device_name() -> Option<String> {
    cpal::default_host().default_output_device().and_then(|d| d.name().ok())
}

impl Engine {
    /// Open the default output device and start playing.
    pub fn start(library: Library, seed: u64) -> Result<Self, VibeError> {
        Self::start_with(library, seed, None)
    }

    /// `preferred`: device name to use when present; otherwise follow the default.
    pub fn start_with(library: Library, seed: u64, preferred: Option<String>) -> Result<Self, VibeError> {
        let categories = library.categories.clone();
        let primitives = library.primitives.iter().map(|p| (p.id.clone(), p.category, p.kind)).collect();
        let moods = crate::params::builtin_moods();
        let (tx, _rx) = rtrb::RingBuffer::<Command>::new(1);
        let mut e = Self {
            stream: None,
            tx,
            telemetry: Arc::new(Telemetry::default()),
            failed: Arc::new(AtomicBool::new(false)),
            library,
            seed,
            preferred,
            last_check: Instant::now(),
            sample_rate: 0,
            device_name: String::new(),
            categories,
            primitives,
            moods,
        };
        e.open()?;
        Ok(e)
    }

    fn pick_device(&self) -> Result<cpal::Device, VibeError> {
        let host = cpal::default_host();
        if let Some(want) = &self.preferred {
            if let Ok(mut devs) = host.output_devices() {
                if let Some(d) = devs.find(|d| d.name().ok().as_deref() == Some(want.as_str())) {
                    return Ok(d);
                }
            }
            warn!(device = %want, "preferred audio device not present; using default");
        }
        host.default_output_device().ok_or_else(|| VibeError::Audio("no default output device".into()))
    }

    fn open(&mut self) -> Result<(), VibeError> {
        self.stream = None; // drop the old stream first
        let device = self.pick_device()?;
        let supported = device.default_output_config().map_err(|e| VibeError::Audio(e.to_string()))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let sr = config.sample_rate.0;
        let channels = config.channels as usize;
        let name = device.name().unwrap_or_default();
        info!(device = %name, sr, channels, ?format, "audio output");

        let mixer = Mixer::new(self.library.clone(), sr as f32, self.seed);
        let telemetry = mixer.telemetry();
        let (tx, rx) = rtrb::RingBuffer::<Command>::new(1024);
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, channels, mixer, rx, failed.clone()),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, channels, mixer, rx, failed.clone()),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, channels, mixer, rx, failed.clone()),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, channels, mixer, rx, failed.clone()),
            other => return Err(VibeError::Audio(format!("unsupported sample format {other:?}"))),
        }?;
        stream.play().map_err(|e| VibeError::Audio(e.to_string()))?;
        self.stream = Some(stream);
        self.tx = tx;
        self.telemetry = telemetry;
        self.failed = failed;
        self.sample_rate = sr;
        self.device_name = name;
        Ok(())
    }

    /// Which device the engine should be on right now.
    fn wanted_device(&self) -> Option<String> {
        if let Some(want) = &self.preferred {
            if output_devices().iter().any(|d| d == want) {
                return Some(want.clone());
            }
        }
        default_device_name()
    }

    /// Call ~1×/s from the UI thread. Reopens the stream when it failed or the
    /// target device changed. Returns `true` after a reopen: resend full state.
    pub fn maintain(&mut self) -> bool {
        let failed = self.failed.load(Ordering::Relaxed) || self.stream.is_none();
        let period = if failed { Duration::from_millis(1500) } else { Duration::from_secs(2) };
        if self.last_check.elapsed() < period {
            return false;
        }
        self.last_check = Instant::now();
        let switch = match self.wanted_device() {
            Some(w) => w != self.device_name,
            None => false,
        };
        if !failed && !switch {
            return false;
        }
        info!(failed, switch, from = %self.device_name, "reopening audio output");
        match self.open() {
            Ok(()) => true,
            Err(e) => {
                warn!(%e, "audio reopen failed; will retry");
                self.stream = None;
                false
            }
        }
    }

    /// Swap the sound library (e.g. user folders finished loading). Reopens
    /// the stream with a fresh mixer → caller must resend full state.
    pub fn replace_library(&mut self, library: Library) -> Result<(), VibeError> {
        self.categories = library.categories.clone();
        self.primitives = library.primitives.iter().map(|p| (p.id.clone(), p.category, p.kind)).collect();
        self.library = library;
        self.open()
    }

    /// Change the preferred device (`None` = follow the system default).
    /// Returns `true` if the stream was reopened (resend full state).
    pub fn set_preferred(&mut self, preferred: Option<String>) -> bool {
        self.preferred = preferred;
        self.last_check = Instant::now() - Duration::from_secs(10);
        let target = self.wanted_device();
        if target.as_deref() == Some(self.device_name.as_str()) && self.stream.is_some() {
            return false;
        }
        match self.open() {
            Ok(()) => true,
            Err(e) => {
                warn!(%e, "audio reopen failed");
                false
            }
        }
    }

    pub fn is_running(&self) -> bool {
        self.stream.is_some() && !self.failed.load(Ordering::Relaxed)
    }

    pub fn send(&mut self, cmd: Command) -> Result<(), VibeError> {
        self.tx.push(cmd).map_err(|_| VibeError::QueueFull)
    }

    pub fn telemetry(&self) -> &Telemetry {
        &self.telemetry
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    mut mixer: Mixer,
    mut rx: rtrb::Consumer<Command>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, VibeError>
where
    T: SizedSample + FromSample<f32>,
{
    // Scratch buffer sized once; grows only if the host suddenly asks for a
    // bigger block than ever before.
    let mut scratch = vec![0.0f32; 8192];
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                while let Ok(cmd) = rx.pop() {
                    mixer.handle(cmd);
                }
                let frames = data.len() / channels.max(1);
                if scratch.len() < frames * 2 {
                    scratch.resize(frames * 2, 0.0);
                }
                let buf = &mut scratch[..frames * 2];
                mixer.render(buf);
                for (frame, lr) in data.chunks_mut(channels.max(1)).zip(buf.chunks_exact(2)) {
                    match frame.len() {
                        1 => frame[0] = T::from_sample(0.5 * (lr[0] + lr[1])),
                        _ => {
                            frame[0] = T::from_sample(lr[0]);
                            frame[1] = T::from_sample(lr[1]);
                            for s in frame.iter_mut().skip(2) {
                                *s = T::from_sample(0.0f32);
                            }
                        }
                    }
                }
            },
            move |e| {
                error!(%e, "audio stream error");
                failed.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| VibeError::Audio(e.to_string()))
}

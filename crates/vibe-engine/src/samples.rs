//! Sample decoding + loudness normalization. spec://vibe#primitives, spec://vibe#elevenlabs

use crate::error::VibeError;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Decoded audio: interleaved 16-bit, mono or stereo (half the memory of
/// f32 — user sound folders can hold an hour of audio).
#[derive(Clone, Debug)]
pub struct SampleBuf {
    data: Arc<[i16]>,
    channels: usize,
    pub sr: f32,
    pub frames: usize,
    /// Gain applied by normalization, dB (for diagnostics).
    pub norm_db: f32,
}

const I16_SCALE: f32 = 1.0 / 32768.0;

fn to_i16(v: f32) -> i16 {
    (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16
}

impl SampleBuf {
    #[inline]
    fn frame(&self, i: usize) -> (f32, f32) {
        let d = &self.data;
        if self.channels == 1 {
            let v = d[i] as f32 * I16_SCALE;
            (v, v)
        } else {
            (d[i * 2] as f32 * I16_SCALE, d[i * 2 + 1] as f32 * I16_SCALE)
        }
    }

    /// Linear-interpolated stereo read at fractional frame `pos` (wraps).
    #[inline]
    pub fn read_wrap(&self, pos: f64) -> (f32, f32) {
        let n = self.frames;
        if n == 0 {
            return (0.0, 0.0);
        }
        let i = (pos.floor() as usize) % n;
        let j = (i + 1) % n;
        let f = (pos - pos.floor()) as f32;
        let (l0, r0) = self.frame(i);
        let (l1, r1) = self.frame(j);
        (l0 + (l1 - l0) * f, r0 + (r1 - r0) * f)
    }

    /// Non-wrapping read; `None` past the end.
    #[inline]
    pub fn read_once(&self, pos: f64) -> Option<(f32, f32)> {
        if pos < 0.0 || pos as usize + 1 >= self.frames {
            return None;
        }
        Some(self.read_wrap(pos))
    }

    pub fn duration_s(&self) -> f32 {
        self.frames as f32 / self.sr
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Bytes held by the sample data.
    pub fn memory_bytes(&self) -> usize {
        self.data.len() * 2
    }

    /// Serialize the decoded samples (local cache, spec://vibe#resource-packs):
    /// `channels u8, sr f32, norm_db f32`, then i16 LE samples.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + self.data.len() * 2);
        out.push(self.channels as u8);
        out.extend_from_slice(&self.sr.to_le_bytes());
        out.extend_from_slice(&self.norm_db.to_le_bytes());
        for v in self.data.iter() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Length of [`SampleBuf::to_bytes`] without serializing.
    pub fn byte_len(&self) -> usize {
        9 + self.data.len() * 2
    }

    /// Inverse of [`SampleBuf::to_bytes`]; `None` on malformed input.
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let channels = *b.first()? as usize;
        if !(channels == 1 || channels == 2) || b.len() < 9 || !(b.len() - 9).is_multiple_of(2 * channels) {
            return None;
        }
        let sr = f32::from_le_bytes(b.get(1..5)?.try_into().ok()?);
        let norm_db = f32::from_le_bytes(b.get(5..9)?.try_into().ok()?);
        if !(sr.is_finite() && sr > 0.0 && norm_db.is_finite()) {
            return None;
        }
        let data: Vec<i16> = b[9..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        let frames = data.len() / channels;
        Some(Self { data: data.into(), channels, sr, frames, norm_db })
    }

    /// From interleaved stereo f32.
    pub fn from_interleaved(data: Vec<f32>, sr: f32) -> Self {
        let frames = data.len() / 2;
        let data: Vec<i16> = data.into_iter().map(to_i16).collect();
        Self { data: data.into(), channels: 2, sr, frames, norm_db: 0.0 }
    }

    /// From interleaved stereo f32, stored as mono (L+R)/2.
    pub fn from_interleaved_to_mono(data: Vec<f32>, sr: f32) -> Self {
        let mono: Vec<i16> = data.chunks_exact(2).map(|f| to_i16(0.5 * (f[0] + f[1]))).collect();
        let frames = mono.len();
        Self { data: mono.into(), channels: 1, sr, frames, norm_db: 0.0 }
    }
}

/// How to normalize a sample.
#[derive(Clone, Copy, Debug)]
pub enum Normalize {
    /// Beds: RMS → target dBFS. Gain may exceed the peak-safe gain by at most
    /// `peak_headroom_db`; peaks above `peak_ceiling_db` are then soft-limited
    /// (crackly material like campfire would otherwise stay ~20 dB too quiet).
    Rms { target_db: f32, peak_ceiling_db: f32, peak_headroom_db: f32 },
    /// Events: peak → target dBFS.
    Peak { target_db: f32 },
}

fn db_to_lin(db: f32) -> f32 {
    (10.0f32).powf(db / 20.0)
}

pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

/// Compute normalization gain (linear) for interleaved data.
pub fn normalization_gain(data: &[f32], mode: Normalize) -> f32 {
    if data.is_empty() {
        return 1.0;
    }
    let peak = data.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if peak <= 1e-7 {
        return 1.0;
    }
    match mode {
        Normalize::Peak { target_db } => db_to_lin(target_db) / peak,
        Normalize::Rms { target_db, peak_ceiling_db, peak_headroom_db } => {
            let rms = (data.iter().map(|v| v * v).sum::<f32>() / data.len() as f32).sqrt();
            let g_rms = db_to_lin(target_db) / rms.max(1e-9);
            let g_peak = db_to_lin(peak_ceiling_db + peak_headroom_db.max(0.0)) / peak;
            g_rms.min(g_peak)
        }
    }
}

pub fn normalize(buf: &mut Vec<f32>, mode: Normalize) -> f32 {
    let g = normalization_gain(buf, mode);
    buf.iter_mut().for_each(|v| *v *= g);
    if let Normalize::Rms { peak_ceiling_db, .. } = mode {
        soft_limit(buf, db_to_lin(peak_ceiling_db));
    }
    lin_to_db(g)
}

/// Transparent below `knee` = ceiling/2, smooth tanh compression above it;
/// output never exceeds `ceiling`.
pub fn soft_limit(buf: &mut [f32], ceiling: f32) {
    let knee = ceiling * 0.5;
    let room = ceiling - knee;
    for v in buf.iter_mut() {
        let a = v.abs();
        if a > knee {
            *v = v.signum() * (knee + room * ((a - knee) / room).tanh());
        }
    }
}

/// Decode any symphonia-supported file into interleaved stereo f32.
pub fn decode_file(path: &Path) -> Result<(Vec<f32>, f32), VibeError> {
    decode_file_max(path, f32::INFINITY)
}

/// Like [`decode_file`] but stops after `max_secs` of audio.
pub fn decode_file_max(path: &Path, max_secs: f32) -> Result<(Vec<f32>, f32), VibeError> {
    let label = path.display().to_string();
    let file = File::open(path).map_err(|e| VibeError::Decode { path: label.clone(), msg: e.to_string() })?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    decode_stream(mss, path.extension().and_then(|e| e.to_str()), &label, max_secs)
}

/// Decode an in-memory file (e.g. a resource-pack entry). `ext` is a format
/// hint ("mp3", "wav", …); `label` names the source in errors.
/// spec://vibe#resource-packs
pub fn decode_bytes_max(
    bytes: Vec<u8>,
    ext: Option<&str>,
    label: &str,
    max_secs: f32,
) -> Result<(Vec<f32>, f32), VibeError> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    decode_stream(mss, ext, label, max_secs)
}

fn decode_stream(
    mss: MediaSourceStream,
    ext: Option<&str>,
    label: &str,
    max_secs: f32,
) -> Result<(Vec<f32>, f32), VibeError> {
    let err = |m: String| VibeError::Decode { path: label.to_string(), msg: m };
    let mut hint = Hint::new();
    if let Some(ext) = ext {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            // gapless: drop MP3 encoder delay/padding so loops don't get a gap
            &FormatOptions { enable_gapless: true, ..Default::default() },
            &MetadataOptions::default(),
        )
        .map_err(|e| err(e.to_string()))?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| err("no default track".into()))?;
    let track_id = track.id;
    let sr = track.codec_params.sample_rate.ok_or_else(|| err("unknown sample rate".into()))? as f32;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| err(e.to_string()))?;

    let mut out = Vec::<f32>::new();
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    let max_values = if max_secs.is_finite() { (max_secs.max(0.1) * sr) as usize * 2 } else { usize::MAX };
    loop {
        if out.len() >= max_values {
            out.truncate(max_values);
            break;
        }
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(err(e.to_string())),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue, // skip corrupt frame
            Err(e) => return Err(err(e.to_string())),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let sb = match &mut sbuf {
            Some(sb) if sb.capacity() >= decoded.capacity() * channels => sb,
            _ => sbuf.insert(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec)),
        };
        sb.copy_interleaved_ref(decoded);
        let s = sb.samples();
        for frame in s.chunks(channels) {
            let l = frame[0];
            let r = if channels > 1 { frame[1] } else { l };
            out.push(l);
            out.push(r);
        }
    }
    if out.is_empty() {
        return Err(err("no audio decoded".into()));
    }
    Ok((out, sr))
}

/// Cut `secs` from both ends of interleaved stereo (keeps at least half the file).
pub fn trim_edges(data: &mut Vec<f32>, sr: f32, secs: f32) {
    let frames = data.len() / 2;
    let cut = ((secs * sr) as usize).min(frames / 4);
    if cut == 0 {
        return;
    }
    data.truncate((frames - cut) * 2);
    data.drain(..cut * 2);
}

/// Decode, optionally trim edges (beds), normalize.
pub fn load(path: &Path, mode: Normalize, trim_s: f32) -> Result<SampleBuf, VibeError> {
    load_ext(path, mode, trim_s, f32::INFINITY, false)
}

/// Full control: cap length to `max_secs`, store as mono when `mono`.
pub fn load_ext(path: &Path, mode: Normalize, trim_s: f32, max_secs: f32, mono: bool) -> Result<SampleBuf, VibeError> {
    let (data, sr) = decode_file_max(path, max_secs)?;
    Ok(prepare(data, sr, mode, trim_s, mono))
}

/// Trim, normalize and store already decoded interleaved stereo.
pub fn prepare(mut data: Vec<f32>, sr: f32, mode: Normalize, trim_s: f32, mono: bool) -> SampleBuf {
    trim_edges(&mut data, sr, trim_s);
    let norm_db = normalize(&mut data, mode);
    let mut b =
        if mono { SampleBuf::from_interleaved_to_mono(data, sr) } else { SampleBuf::from_interleaved(data, sr) };
    b.norm_db = norm_db;
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_normalization_respects_peak_ceiling() {
        // quiet signal with one spike: RMS gain would clip, ceiling must win
        let mut d = vec![0.001f32; 2000];
        d[10] = 0.05;
        let g =
            normalization_gain(&d, Normalize::Rms { target_db: -20.0, peak_ceiling_db: -1.0, peak_headroom_db: 0.0 });
        assert!(0.05 * g <= db_to_lin(-1.0) + 1e-6);
    }

    #[test]
    fn crackly_bed_gets_louder_but_never_exceeds_ceiling() {
        // campfire-like: quiet bed + sharp crackles 20 dB above RMS
        let mut d: Vec<f32> = (0..20_000).map(|i| ((i as f32) * 0.37).sin() * 0.005).collect();
        for i in (0..20_000).step_by(997) {
            d[i] = 0.9;
        }
        let mode = Normalize::Rms { target_db: -24.0, peak_ceiling_db: -3.0, peak_headroom_db: 12.0 };
        let strict =
            normalization_gain(&d, Normalize::Rms { target_db: -24.0, peak_ceiling_db: -3.0, peak_headroom_db: 0.0 });
        let db = normalize(&mut d, mode);
        assert!(db > lin_to_db(strict) + 6.0, "only {db} dB");
        let peak = d.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak <= db_to_lin(-3.0) + 1e-6, "peak {peak}");
    }

    #[test]
    fn peak_normalization_hits_target() {
        let d = vec![0.25f32, -0.5, 0.1, 0.0];
        let g = normalization_gain(&d, Normalize::Peak { target_db: -6.0 });
        assert!((0.5 * g - db_to_lin(-6.0)).abs() < 1e-6);
    }

    #[test]
    fn trim_edges_cuts_both_ends() {
        let mut d: Vec<f32> = (0..200).map(|i| (i / 2) as f32).collect(); // 100 frames
        trim_edges(&mut d, 100.0, 0.1); // 10 frames each side
        assert_eq!(d.len(), 160);
        assert_eq!(d[0], 10.0);
        assert_eq!(*d.last().unwrap(), 89.0);
    }

    #[test]
    fn decode_from_bytes_matches_file_and_raw_roundtrip() {
        let path = std::env::temp_dir().join(format!("vibe_bytes_{}.wav", std::process::id()));
        let d: Vec<f32> = (0..1600).map(|i| ((i / 2) as f32 * 0.1).sin() * 0.4).collect();
        crate::wav::write_f32_stereo(&path, 8000, &d).unwrap();
        let (a, sr_a) = decode_file_max(&path, f32::INFINITY).unwrap();
        let (b, sr_b) = decode_bytes_max(std::fs::read(&path).unwrap(), Some("wav"), "mem", f32::INFINITY).unwrap();
        assert_eq!((a.len(), sr_a), (b.len(), sr_b));
        assert!(decode_bytes_max(vec![1, 2, 3], Some("mp3"), "junk", 1.0).is_err());
        let buf = prepare(b, sr_b, Normalize::Peak { target_db: -6.0 }, 0.0, true);
        let back = SampleBuf::from_bytes(&buf.to_bytes()).unwrap();
        assert_eq!((back.frames, back.channels(), back.sr), (buf.frames, 1, buf.sr));
        assert_eq!(back.read_wrap(10.0), buf.read_wrap(10.0));
        assert!(SampleBuf::from_bytes(&[2, 0, 0]).is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_wrap_interpolates_and_wraps() {
        let b = SampleBuf::from_interleaved(vec![0.0, 0.0, 1.0, -1.0], 48_000.0);
        let (l, r) = b.read_wrap(0.5);
        assert!((l - 0.5).abs() < 1e-3 && (r + 0.5).abs() < 1e-3);
        let (l, _) = b.read_wrap(1.5); // between last and first frame
        assert!((l - 0.5).abs() < 1e-3);
        let m = SampleBuf::from_interleaved_to_mono(vec![0.2, 0.4, -0.2, -0.4], 48_000.0);
        assert_eq!(m.channels(), 1);
        let (l, r) = m.read_wrap(0.0);
        assert!((l - 0.3).abs() < 1e-3 && (r - 0.3).abs() < 1e-3);
        assert_eq!(m.memory_bytes(), 4);
        assert!(b.read_once(1.0).is_none());
    }
}

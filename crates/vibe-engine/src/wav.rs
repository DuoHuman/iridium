//! Minimal 32-bit float WAV writer (offline renders for listening/tests).
use std::io::Write;
use std::path::Path;

pub fn write_f32_stereo(path: &Path, sr: u32, interleaved: &[f32]) -> std::io::Result<()> {
    let data_len = (interleaved.len() * 4) as u32;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&3u16.to_le_bytes())?; // IEEE float
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * 8).to_le_bytes())?;
    f.write_all(&8u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    for s in interleaved {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()
}

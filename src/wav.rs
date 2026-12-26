//! 16-bit PCM WAV files: writing them with the plain 44-byte header, and reading the format and
//! samples back from any chunk order.

/// A sample from -1 to 1 as 16 bits, rounded to the nearest step.
pub fn rounded(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// A sample from -1 to 1 as 16 bits, cut toward zero (the agreement recordings' and the 48 kHz
/// clips' way, kept so their bytes stay the same).
pub fn truncated(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0) as i16
}

/// A 16-bit PCM WAV: the 44-byte header, then `samples` (interleaved when `channels` > 1).
pub fn pcm16(rate: u32, channels: u16, samples: impl IntoIterator<Item = i16>) -> Vec<u8> {
    let mut out = vec![0u8; 44];
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    let data_len = (out.len() - 44) as u32;
    let block = channels * 2;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // PCM
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * block as u32).to_le_bytes()); // bytes per second
    h.extend_from_slice(&block.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes()); // bits
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    out[..44].copy_from_slice(&h);
    out
}

/// Mono samples from -1 to 1 as a rounded 16-bit WAV at `rate`.
pub fn mono16(rate: u32, samples: &[f32]) -> Vec<u8> {
    pcm16(rate, 1, samples.iter().map(|&s| rounded(s)))
}

/// What a WAV's `fmt ` chunk says, and its `data` chunk's bytes.
pub struct Wav<'a> {
    pub channels: u16,
    pub rate: u32,
    pub bits: u16,
    pub data: &'a [u8],
}

/// Reads a WAV's format and samples, walking its chunks. Without a `fmt ` chunk before the data,
/// it's taken as 16 kHz mono 16-bit. Err says what's wrong.
pub fn parse(b: &[u8]) -> Result<Wav<'_>, &'static str> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file");
    }
    let (mut pos, mut channels, mut rate, mut bits) = (12usize, 1u16, 16_000u32, 16u16);
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes([b[pos + 4], b[pos + 5], b[pos + 6], b[pos + 7]]) as usize;
        let body = &b[pos + 8..(pos + 8).saturating_add(len).min(b.len())];
        if id == b"fmt " {
            if body.len() < 16 {
                return Err("WAV format chunk is too short");
            }
            channels = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            return Ok(Wav { channels, rate, bits, data: body });
        }
        pos = pos.saturating_add(8 + len + (len & 1));
    }
    Err("WAV has no data chunk")
}

impl Wav<'_> {
    /// The 16-bit samples as numbers from -1 to 1, interleaved as stored.
    pub fn samples(&self) -> Vec<f32> {
        self.data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
    }

    /// The 16-bit samples with the channels averaged into one.
    pub fn mono(&self) -> Vec<f32> {
        let ch = self.channels.max(1) as usize;
        self.data
            .chunks_exact(2 * ch)
            .map(|f| f.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0).sum::<f32>() / ch as f32)
            .collect()
    }
}

/// Whether `wav` is 16-bit PCM at `rate` with `channels`, its samples right after a 44-byte
/// header, holding at most `max_bytes` of them.
pub fn plain_header(wav: &[u8], rate: u32, channels: u16, max_bytes: usize) -> bool {
    wav.len() > 44
        && &wav[0..4] == b"RIFF"
        && &wav[8..12] == b"WAVE"
        && &wav[36..40] == b"data"
        && u16::from_le_bytes([wav[20], wav[21]]) == 1
        && u16::from_le_bytes([wav[22], wav[23]]) == channels
        && u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]) == rate
        && u16::from_le_bytes([wav[34], wav[35]]) == 16
        && wav.len() - 44 <= max_bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header every writer used to build by hand, byte for byte.
    fn old_header(rate: u32, channels: u16, data_len: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b
    }

    fn sample() -> Vec<f32> {
        (0..4000).map(|i| (i as f32 * 0.013).sin() * 1.2 - 0.05).collect()
    }

    /// The agreement recordings (uploaded and stored) keep their exact bytes: header, then each
    /// sample cut toward zero.
    #[test]
    fn agreement_recording_bytes_unchanged() {
        let pcm = sample();
        let mut old = old_header(16_000, 1, (pcm.len() * 2) as u32);
        for s in &pcm {
            old.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        assert_eq!(crate::agreement::wav_16k(&pcm), old);
    }

    /// The rounded mono writer (hearing clips, sleep and training recordings) keeps its bytes.
    #[test]
    fn rounded_mono_bytes_unchanged() {
        let pcm = sample();
        let mut old = old_header(16_000, 1, (pcm.len() * 2) as u32);
        for s in &pcm {
            old.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        }
        assert_eq!(mono16(16_000, &pcm), old);
    }

    #[test]
    fn parses_what_it_writes() {
        let w = pcm16(22_050, 2, [1000i16, -1000, 2000, -2000]);
        assert!(plain_header(&w, 22_050, 2, 8));
        let p = parse(&w).unwrap();
        assert_eq!((p.channels, p.rate, p.bits, p.data.len()), (2, 22_050, 16, 8));
        assert_eq!(p.mono(), vec![0.0, 0.0]);
        assert_eq!(p.samples().len(), 4);
        assert!(parse(b"RIFF\0\0\0\0WAVE").is_err());
        assert!(parse(b"nope").is_err());
    }
}

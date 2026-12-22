//! MP3, FLAC, Ogg Vorbis and WAV, decoded by Panoram itself (symphonia). These formats are free
//! to use; the licensed ones go to the system's decoder (decode.rs).

use super::decode::{Decoder, Info, Packet};
use anyhow::{anyhow, Context, Result};
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

pub struct Free {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    track: u32,
    info: Info,
    time_base: Option<symphonia::core::units::TimeBase>,
}

pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let file = std::fs::File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let probed = symphonia::default::get_probe()
        .format(&Hint::new(), mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .context("not a sound file Panoram can read")?;
    let format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(|| anyhow!("no sound in it"))?;
    let params = track.codec_params.clone();
    let decoder = symphonia::default::get_codecs().make(&params, &DecoderOptions::default()).context("a sound format Panoram can't decode")?;
    let rate = params.sample_rate.ok_or_else(|| anyhow!("no sample rate"))?;
    let channels = params.channels.map(|c| c.count() as u16).unwrap_or(2).max(1);
    let duration = match (params.n_frames, params.time_base) {
        (Some(n), Some(tb)) => {
            let t = tb.calc_time(n);
            t.seconds as f64 + t.frac
        }
        (Some(n), None) => n as f64 / rate as f64,
        _ => 0.0,
    };
    let id = track.id;
    Ok(Box::new(Free { format, decoder, track: id, info: Info { audio: Some((rate, channels)), video: None, duration }, time_base: params.time_base }))
}

impl Decoder for Free {
    fn info(&self) -> &Info {
        &self.info
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(SymError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let at = match self.time_base {
                Some(tb) => {
                    let t = tb.calc_time(packet.ts());
                    t.seconds as f64 + t.frac
                }
                None => packet.ts() as f64 / self.info.audio.map_or(1, |a| a.0) as f64,
            };
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    if buf.frames() == 0 {
                        continue;
                    }
                    let mut out = SampleBuffer::<f32>::new(buf.capacity() as u64, *buf.spec());
                    out.copy_interleaved_ref(buf);
                    return Ok(Some(Packet::Audio { at, samples: out.samples().to_vec() }));
                }
                // A damaged packet is skipped, as players do.
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        let secs = secs.max(0.0);
        self.format.seek(SeekMode::Coarse, SeekTo::Time { time: Time::new(secs.trunc() as u64, secs.fract()), track_id: Some(self.track) })?;
        self.decoder.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-second 440 Hz WAV, written here so the test needs no file.
    fn wav(path: &Path, rate: u32, channels: u16) {
        let n = rate as usize;
        let mut data = Vec::with_capacity(n * channels as usize * 2);
        for i in 0..n {
            let v = ((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 12000.0) as i16;
            for _ in 0..channels {
                data.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut f = Vec::new();
        f.extend_from_slice(b"RIFF");
        f.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        f.extend_from_slice(b"WAVEfmt ");
        f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&rate.to_le_bytes());
        f.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        f.extend_from_slice(&(channels * 2).to_le_bytes());
        f.extend_from_slice(&16u16.to_le_bytes());
        f.extend_from_slice(b"data");
        f.extend_from_slice(&(data.len() as u32).to_le_bytes());
        f.extend_from_slice(&data);
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn decodes_a_wav_and_seeks() {
        let dir = std::env::temp_dir().join(format!("panoram-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("tone.wav");
        wav(&p, 22050, 2);
        let mut d = super::super::decode::open(&p).unwrap();
        assert_eq!(d.info().audio, Some((22050, 2)));
        assert!((d.info().duration - 1.0).abs() < 0.01, "{}", d.info().duration);
        let mut total = 0;
        let mut loud = 0.0f32;
        while let Some(Packet::Audio { samples, .. }) = d.next().unwrap() {
            total += samples.len();
            loud = samples.iter().fold(loud, |m, s| m.max(s.abs()));
        }
        assert_eq!(total, 22050 * 2);
        assert!(loud > 0.3 && loud < 0.4, "{loud}");
        d.seek(0.5).unwrap();
        let Some(Packet::Audio { at, .. }) = d.next().unwrap() else { panic!("nothing after the seek") };
        assert!((0.4..=0.5).contains(&at), "{at}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

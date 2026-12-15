//! Tier 2 "Ears" (audio half): an always-on microphone listener. A simple energy-based voice
//! activity detector cuts speech into utterances, and local Whisper transcribes each one. Silence
//! costs nothing; only finished utterances move on to the router.

use crate::config::models_dir;
use crate::meter::{self, VoiceMeter};
use crate::ui_state::UiHandle;
use crate::whisper::{self, Stt};
use anyhow::{anyhow, bail, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const FRAME_MS: usize = 30;
const START_FRAMES: usize = 3; // ~90 ms of voice to open an utterance
const END_SILENCE_FRAMES: usize = 25; // ~750 ms of silence closes it
const PREROLL_MS: usize = 300;
const MIN_UTTERANCE_MS: usize = 400;
const MAX_UTTERANCE_S: usize = 15;

pub fn spawn(
    running: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    out: Sender<String>,
    ui: UiHandle,
    voice: Arc<VoiceMeter>,
) {
    std::thread::Builder::new()
        .name("ears".into())
        .spawn(move || {
            if let Err(e) = run(&running, &muted, &out, &ui, &voice) {
                ui.log(format!("Ears stopped: {e:#}"));
                ui.status("Microphone/speech error — see log");
            }
        })
        .expect("spawn ears thread");
}

fn run(
    running: &AtomicBool,
    muted: &AtomicBool,
    out: &Sender<String>,
    ui: &UiHandle,
    voice: &VoiceMeter,
) -> Result<()> {
    let dir = models_dir().join("whisper-base.en");
    whisper::ensure_model(&dir, ui)?;
    if !running.load(Ordering::Relaxed) {
        return Ok(());
    }
    ui.status("Loading speech model…");
    let mut stt = Stt::load(&dir)?;

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow!("no microphone found"))?;
    let supported = device.default_input_config()?;
    let format = supported.sample_format();
    let config = supported.config();
    let channels = config.channels as usize;
    let rate = config.sample_rate as usize;
    let (tx, rx) = crossbeam_channel::unbounded::<Vec<f32>>();

    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.clone(),
            move |d: &[f32], _: &_| {
                let _ = tx.send(to_mono(d.iter().copied(), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.clone(),
            move |d: &[i16], _: &_| {
                let _ = tx.send(to_mono(d.iter().map(|&s| s as f32 / 32768.0), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_input_stream(
            config.clone(),
            move |d: &[u16], _: &_| {
                let _ = tx.send(to_mono(d.iter().map(|&s| (s as f32 - 32768.0) / 32768.0), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        other => bail!("unsupported microphone sample format {other:?}"),
    };
    stream.play()?;
    ui.log(format!("Ears: listening on the default microphone ({rate} Hz). Speech is transcribed locally."));
    ui.status("Listening");

    vad_loop(&rx, rate, running, muted, voice, |utterance| {
        let pcm16 = resample_to_16k(&utterance, rate);
        ui.status("Transcribing…");
        match stt.transcribe(&pcm16) {
            Ok(text) if !whisper::is_hallucination(&text) => {
                let _ = out.send(text);
            }
            Ok(_) => {}
            Err(e) => ui.log(format!("Ears: transcription error: {e:#}")),
        }
        ui.status("Listening");
    });
    drop(stream);
    Ok(())
}

fn to_mono(samples: impl Iterator<Item = f32>, channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return samples.collect();
    }
    let all: Vec<f32> = samples.collect();
    all.chunks(channels)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect()
}

/// Energy-based voice activity detection with an adaptive noise floor.
fn vad_loop(
    rx: &Receiver<Vec<f32>>,
    rate: usize,
    running: &AtomicBool,
    muted: &AtomicBool,
    voice: &VoiceMeter,
    mut on_utterance: impl FnMut(Vec<f32>),
) {
    let frame_len = rate * FRAME_MS / 1000;
    let preroll_len = rate * PREROLL_MS / 1000;
    let mut pending: Vec<f32> = Vec::new();
    let mut preroll: VecDeque<f32> = VecDeque::with_capacity(preroll_len + frame_len);
    let mut speech: Vec<f32> = Vec::new();
    let mut in_speech = false;
    let mut voiced_run = 0usize;
    let mut silent_run = 0usize;
    let mut noise = 0.004f32;
    let mut pitch = 0.4f32;

    while running.load(Ordering::Relaxed) {
        let chunk = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if muted.load(Ordering::Relaxed) {
            // The assistant is talking: don't transcribe our own voice.
            voice.set(0.0, pitch, false);
            pending.clear();
            preroll.clear();
            speech.clear();
            in_speech = false;
            voiced_run = 0;
            continue;
        }
        pending.extend_from_slice(&chunk);
        while pending.len() >= frame_len {
            let frame: Vec<f32> = pending.drain(..frame_len).collect();
            let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame_len as f32).sqrt();
            let threshold = (noise * 3.0).max(0.008);
            let voiced = rms > threshold;
            if voiced {
                if let Some(hz) = meter::estimate_pitch(&frame, rate) {
                    pitch = pitch * 0.6 + meter::pitch_norm(hz) * 0.4;
                }
            }
            voice.set(meter::level_from_rms(rms, noise), pitch, voiced || in_speech);

            if !in_speech {
                if !voiced {
                    noise = (noise * 0.95 + rms * 0.05).clamp(0.0005, 0.05);
                }
                preroll.extend(frame.iter().copied());
                while preroll.len() > preroll_len {
                    preroll.pop_front();
                }
                voiced_run = if voiced { voiced_run + 1 } else { 0 };
                if voiced_run >= START_FRAMES {
                    in_speech = true;
                    silent_run = 0;
                    speech.clear();
                    speech.extend(preroll.drain(..));
                }
            } else {
                speech.extend_from_slice(&frame);
                silent_run = if voiced { 0 } else { silent_run + 1 };
                if silent_run >= END_SILENCE_FRAMES || speech.len() >= rate * MAX_UTTERANCE_S {
                    in_speech = false;
                    voiced_run = 0;
                    let utterance = std::mem::take(&mut speech);
                    if utterance.len() >= rate * MIN_UTTERANCE_MS / 1000 {
                        on_utterance(utterance);
                    }
                }
            }
        }
    }
}

fn resample_to_16k(input: &[f32], rate: usize) -> Vec<f32> {
    if rate == 16_000 || input.is_empty() {
        return input.to_vec();
    }
    let ratio = rate as f64 / 16_000.0;
    let out_len = (input.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            if ratio > 1.0 {
                // Downsampling: average each output sample's input window (a cheap low-pass
                // that avoids aliasing).
                let start = (i as f64 * ratio) as usize;
                let end = (((i + 1) as f64 * ratio) as usize).clamp(start + 1, input.len());
                let w = &input[start.min(input.len() - 1)..end];
                w.iter().sum::<f32>() / w.len() as f32
            } else {
                let pos = i as f64 * ratio;
                let idx = pos as usize;
                let frac = (pos - idx as f64) as f32;
                let a = input[idx.min(input.len() - 1)];
                let b = input[(idx + 1).min(input.len() - 1)];
                a + (b - a) * frac
            }
        })
        .collect()
}

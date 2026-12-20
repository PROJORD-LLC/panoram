//! `Panoram --voice-check <folder>`: real recordings through the real speech model and the same
//! code each step uses (terms, name, AI setup, training, commands). Each clip is named for what
//! was said ("call-me-jordan-2.wav"); the check says, for the step it belongs to, what Panoram
//! would do with it, and marks the ones it got wrong. Clips must be 16 kHz mono 16-bit WAVs.
//! The recordings stay on this computer, outside the repo.

use anyhow::Result;
use std::fmt::Write as _;

/// What a clip should come out as, at its step: (step, expected outcome).
fn expected(phrase: &str) -> Option<(&'static str, &'static str)> {
    Some(match phrase {
        "i-agree" => ("terms", "agree"),
        "i-dont-agree" => ("terms", "decline"),
        "can-you-repeat-that" => ("terms", "repeat"),
        "jordan" | "call-me-jordan" | "J-O-R-D-A-N" => ("name", "Jordan"),
        "no-its-jordy" => ("name check", "Instead(Jordy)"),
        "yes" => ("name check", "Yes"),
        "no" => ("name check", "No"),
        "skip" => ("name", "skip"),
        "change-my-last-name-to-lee" => ("any time", "Set(Lee, Last)"),
        "could-you-start-calling-me-sam" => ("any time", "Set(Sam, First)"),
        "whats-my-name" => ("any time", "What"),
        "this-computer" => ("AI setup", "Local"),
        "my-own-key" => ("AI setup", "OwnKey"),
        "openai" => ("AI setup", "Service(OpenAI)"),
        "actually-i-want-a-different-one" => ("AI setup", "other"),
        // At the key step, "done" means the key is copied.
        "ive-copied-my-key" | "done" => ("AI setup", "copied"),
        "nevermind" => ("AI setup", "cancel"),
        "nah-not-now" | "sure" => ("training", if phrase == "sure" { "Unclear" } else { "No" }),
        "stop-learning-from-me" => ("any time", "training leave"),
        "turn-off" => ("any time", "turn off"),
        "stop" => ("any time", "stop"),
        "open-chrome" => ("any time", "command"),
        p if p.starts_with("silence") => ("silence", "nothing"),
        _ => return None,
    })
}

/// What Panoram does with `text` at `step`.
fn outcome(step: &str, text: &str) -> String {
    use crate::{agreement, connect, profile, router, training_voice};
    match step {
        "terms" => {
            if agreement::is_clear_agreement(text) {
                "agree".into()
            } else if agreement::is_clear_decline(text) {
                "decline".into()
            } else if agreement::wants_notice_again(text) {
                "repeat".into()
            } else {
                "unclear".into()
            }
        }
        "name" => {
            if profile::is_skip(text) {
                "skip".into()
            } else {
                profile::heard_name(text).unwrap_or_else(|| "no name".into())
            }
        }
        "name check" => match profile::confirm(text, "Jordan") {
            profile::Confirm::Instead(n) => format!("Instead({n})"),
            c => format!("{c:?}"),
        },
        "AI setup" => {
            if connect::is_cancel(text) {
                "cancel".into()
            } else if connect::wants_other(text) {
                "other".into()
            } else if connect::says_copied(text) {
                "copied".into()
            } else if connect::says_done(text) {
                "done".into()
            } else {
                match connect::choice(text) {
                    Some(c) => format!("{c:?}"),
                    None => "unclear".into(),
                }
            }
        }
        "training" => format!("{:?}", training_voice::answer(text)),
        "any time" => {
            if router::is_turn_off(text) {
                "turn off".into()
            } else if router::is_stop_phrase(text) {
                "stop".into()
            } else if let Some(a) = profile::ask(text) {
                match a {
                    profile::Ask::Set(n, p) => format!("Set({n}, {p:?})"),
                    a => format!("{a:?}"),
                }
            } else if training_voice::ask(text).is_some_and(|a| matches!(a, training_voice::Ask::Leave)) {
                "training leave".into()
            } else if router::obvious_command(text).is_some() {
                "command".into()
            } else {
                "to the AI".into()
            }
        }
        "silence" => "heard something".into(),
        _ => "?".into(),
    }
}

/// The speech in a clip, as the microphone's voice detector would cut it (ears.rs): raised sound
/// against the clip's quiet, with a little before and after. None when it would never start.
const FRAME: usize = 320; // 20 ms at 16 kHz

fn frame_rms(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks(FRAME).map(|f| (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt()).collect()
}

/// The room's quiet level, from a recording of the room ("silence-….wav"), as ears.rs keeps it
/// while nobody talks. Clips are often trimmed close, so they can't show it themselves.
fn room_noise(clips: &[std::path::PathBuf]) -> f32 {
    let mut levels: Vec<f32> = clips
        .iter()
        .filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().starts_with("silence")))
        .filter_map(|p| crate::whisper::read_wav(p).ok())
        .flat_map(|pcm| frame_rms(&pcm))
        .collect();
    levels.sort_by(|a, b| a.total_cmp(b));
    levels.get(levels.len() / 2).copied().unwrap_or(0.002).clamp(0.0005, 0.05)
}

fn speech_only(pcm: &[f32], noise: f32) -> Option<&[f32]> {
    let rms = frame_rms(pcm);
    let start_at = (noise * 3.0).max(0.008);
    // Three raised frames in a row start speech, as in ears.rs.
    let first = (0..rms.len().saturating_sub(2)).find(|&i| rms[i..i + 3].iter().all(|r| *r > start_at))?;
    let keep_on = (noise * 1.8).max(0.005);
    let last = (first..rms.len()).rev().find(|&i| rms[i] > keep_on)?;
    let from = first.saturating_sub(15) * FRAME; // 300 ms before
    let to = ((last + 25) * FRAME).min(pcm.len()); // 500 ms after
    Some(&pcm[from..to])
}

pub fn run(folder: &str) -> Result<String> {
    let dir = crate::config::models_dir().join("whisper-base.en");
    let mut stt = crate::whisper::Stt::load(&dir)?;
    let mut clips: Vec<std::path::PathBuf> = std::fs::read_dir(folder)?
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    clips.sort();
    let noise = room_noise(&clips);
    let (mut right, mut total) = (0, 0);
    let mut out = String::new();
    for p in &clips {
        let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
        // "call-me-jordan-2" is another take of "call-me-jordan".
        let phrase = match stem.rsplit_once('-') {
            Some((head, n)) if n.chars().all(|c| c.is_ascii_digit()) && !head.ends_with("seconds") => head.to_string(),
            _ => stem.clone(),
        };
        let Some((step, want)) = expected(&phrase) else {
            let _ = writeln!(out, "  ?   {stem}: no expected answer for this phrase");
            continue;
        };
        let pcm = crate::whisper::read_wav(p)?;
        // As the app hears it: only the speech, and nothing Whisper rates as probably not speech.
        let (heard, got) = match speech_only(&pcm, noise) {
            None => (String::new(), "nothing".to_string()),
            Some(speech) => {
                // The words the app tells the speech model to expect at this step.
                let _hear = match step {
                    "terms" => Some(crate::whisper::hint(crate::agreement::HEAR)),
                    "name" => Some(crate::whisper::hint(crate::profile::hear(false))),
                    "name check" => Some(crate::whisper::hint(crate::profile::hear(true))),
                    "AI setup" => Some(crate::whisper::hint(crate::connect::HEAR)),
                    "training" => Some(crate::whisper::hint(crate::training_voice::HEAR)),
                    _ => None,
                };
                let _hear = if std::env::var_os("PANORAM_NO_HINTS").is_some() { None } else { _hear };
                let heard = stt.transcribe(speech)?;
                if std::env::var_os("PANORAM_VOICE_CHECK_DEBUG").is_some() {
                    eprintln!("{stem}: {:.2}s of speech, not-speech {:.2}, heard {heard:?}", speech.len() as f32 / 16000.0, stt.no_speech_prob());
                }
                if stt.no_speech_prob() >= crate::ears::NO_SPEECH_MAX || crate::whisper::is_hallucination(&heard) {
                    (heard, "nothing".to_string())
                } else {
                    let got = outcome(step, &heard);
                    (heard, got)
                }
            }
        };
        let ok = got == want;
        total += 1;
        right += ok as usize;
        let _ = writeln!(out, "{} {stem:<38} heard {:<40} {step}: {got}{}", if ok { " ok " } else { "MISS" }, format!("{heard:?}"), if ok { String::new() } else { format!(" (wanted {want})") });
    }
    let _ = writeln!(out, "\n{right} of {total} clips understood as intended.");
    Ok(out)
}

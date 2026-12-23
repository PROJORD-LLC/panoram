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
        "this-computer" => ("AI setup", "local"),
        "my-own-key" => ("AI setup", "own_ai"),
        "openai" => ("AI setup", "openai"),
        "actually-i-want-a-different-one" => ("AI setup", "other"),
        // At the key step, "done" means the key is copied.
        "ive-copied-my-key" => ("AI setup", "copied"),
        "done" => ("AI setup", "done"),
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
        "name check" => match profile::understood(text, "Jordan") {
            Some(profile::Confirm::Instead(n)) => format!("Instead({n})"),
            Some(c) => format!("{c:?}"),
            None => "skip".into(),
        },
        "AI setup" => connect::meant(text).unwrap_or("unclear").into(),
        "training" => match training_voice::answer(text) {
            training_voice::Answer::Unclear => match crate::understand::meant(crate::understand::Step::Training, text, None) {
                Some("decline") => "No".into(),
                Some(l) => l.into(),
                None => "Unclear".into(),
            },
            a => format!("{a:?}"),
        },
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
    let dir = crate::whisper::hearing_dir();
    let mut stt = crate::whisper::Stt::load(&dir)?;
    let _ = stt.set_language(crate::lang::default());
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

/// `Panoram --speech-filter-check <folder>...`: how the microphone's "was that speech?" filter
/// (ears.rs) judges recordings of speech and made-up noises (taps, thuds, clicks, hiss). Every
/// clip in a folder is speech; the noises are made here. Prints, for each, Whisper's words and
/// "no speech" rating, with and without its prompt, and the totals of speech thrown away and
/// noise let through.
pub fn filter_check(folders: &[String]) -> Result<String> {
    let dir = crate::whisper::hearing_dir();
    let mut stt = crate::whisper::Stt::load(&dir)?;
    let _ = stt.set_language(crate::lang::default());
    let mut out = String::new();
    // [now, before]: before is the "no speech" rating alone.
    let (mut speech_n, mut speech_lost) = (0, [0, 0]);
    let (mut noise_n, mut noise_kept) = (0, [0, 0]);
    let mut judge = |stt: &mut crate::whisper::Stt, name: &str, pcm: &[f32], noise: f32, is_speech: bool, out: &mut String| -> Result<()> {
        let Some(cut) = speech_only(pcm, noise) else {
            let _ = writeln!(out, "  -   {name}: never starts");
            return Ok(());
        };
        let heard = stt.transcribe(cut)?;
        let ns = stt.no_speech_prob();
        let sound = crate::ears::is_sound(stt, cut, &heard, ns);
        let plain = if ns >= crate::ears::NO_SPEECH_MAX && crate::whisper::from_prompt(&heard) {
            format!(" | plain {:?} {:.2}", stt.transcribe_plain(cut)?, stt.no_speech_prob())
        } else {
            String::new()
        };
        let words = !crate::whisper::is_hallucination(&heard) && !heard.trim().is_empty();
        let kept = [!sound && words, ns < crate::ears::NO_SPEECH_MAX && words];
        let ok = kept[0] == is_speech;
        for k in 0..2 {
            if is_speech {
                speech_lost[k] += (!kept[k]) as usize;
            } else {
                noise_kept[k] += kept[k] as usize;
            }
        }
        if is_speech {
            speech_n += 1;
        } else {
            noise_n += 1;
        }
        let was = if kept[1] == is_speech { "" } else { " (wrong before)" };
        let voiced = crate::ears::voiced_ms(cut);
        let _ = writeln!(out, "{} {} {name:<44} {heard:?} {ns:.2} voiced {voiced} ms{plain}{was}", if ok { " ok " } else { "MISS" }, if is_speech { "speech" } else { "noise " });
        Ok(())
    };
    for folder in folders {
        let mut clips: Vec<std::path::PathBuf> = std::fs::read_dir(folder)?
            .filter_map(|d| d.ok().map(|d| d.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "wav"))
            .collect();
        clips.sort();
        let noise = room_noise(&clips);
        // Harder takes of each clip too (PANORAM_FILTER_HARDER): quieter, over hiss, and with the
        // start of the first word cut off, as when the voice detector opens late.
        let harder = std::env::var_os("PANORAM_FILTER_HARDER").is_some();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0
        };
        for p in &clips {
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            if stem.starts_with("silence") {
                continue;
            }
            let pcm = crate::whisper::read_wav(p)?;
            judge(&mut stt, &stem, &pcm, noise, true, &mut out)?;
            if !harder {
                continue;
            }
            let quiet: Vec<f32> = pcm.iter().map(|x| x * 0.1).collect();
            judge(&mut stt, &format!("{stem} quiet"), &quiet, noise * 0.1, true, &mut out)?;
            let level = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
            let hiss: Vec<f32> = pcm.iter().map(|x| x + rnd() * level * 0.6).collect();
            judge(&mut stt, &format!("{stem} hiss"), &hiss, level * 0.35, true, &mut out)?;
            if let Some(cut) = speech_only(&pcm, noise) {
                let late = (voice_onset(cut) + 1600).min(cut.len());
                judge(&mut stt, &format!("{stem} late"), &cut[late..], noise, true, &mut out)?;
            }
        }
    }
    for (name, pcm) in noises() {
        judge(&mut stt, &name, &pcm, 0.002, false, &mut out)?;
    }
    let _ = writeln!(
        out,
        "\nBefore: speech thrown away {} of {speech_n}, noise let through {} of {noise_n}.\nNow:    speech thrown away {} of {speech_n}, noise let through {} of {noise_n}.",
        speech_lost[1], noise_kept[1], speech_lost[0], noise_kept[0]
    );
    Ok(out)
}

/// Where the first raised sound starts in a clip (16 kHz).
fn voice_onset(pcm16: &[f32]) -> usize {
    let rms = frame_rms(pcm16);
    let quiet = rms.iter().copied().fold(f32::MAX, f32::min);
    rms.iter().position(|r| *r > (quiet * 4.0).max(0.008)).unwrap_or(0) * FRAME
}

/// Made-up noises a microphone picks up, 16 kHz: taps, thuds, knocks, key clicks, hiss, a fan,
/// a rustle, a door. Several loudnesses and takes of each, from a fixed seed.
fn noises() -> Vec<(String, Vec<f32>)> {
    const R: f32 = 16_000.0;
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0
    };
    let mut out = Vec::new();
    for take in 0..4 {
        for (li, loud) in [0.05f32, 0.2, 0.6].iter().enumerate() {
            let len = (R * (0.8 + 0.1 * take as f32)) as usize;
            let room = |rnd: &mut dyn FnMut() -> f32| (0..len).map(|_| rnd() * 0.002).collect::<Vec<f32>>();
            let at = (R * 0.3) as usize;
            // A tap on the mic: a sharp click and a low ring that dies away.
            let mut tap = room(&mut rnd);
            let f = 90.0 + 40.0 * take as f32;
            for i in 0..(R * 0.25) as usize {
                let t = i as f32 / R;
                let click = if i < 40 { rnd() } else { 0.0 };
                tap[at + i] += loud * ((2.0 * std::f32::consts::PI * f * t).sin() * (-t * 25.0).exp() + click);
            }
            // Two taps.
            let mut taps = tap.clone();
            for i in 0..(R * 0.2) as usize {
                let t = i as f32 / R;
                taps[at + (R * 0.25) as usize + i] += loud * (2.0 * std::f32::consts::PI * f * 1.3 * t).sin() * (-t * 30.0).exp();
            }
            // A thud on the desk.
            let mut thud = room(&mut rnd);
            for i in 0..(R * 0.3) as usize {
                let t = i as f32 / R;
                thud[at + i] += loud * (2.0 * std::f32::consts::PI * 55.0 * t).sin() * (-t * 12.0).exp() + loud * 0.2 * rnd() * (-t * 60.0).exp();
            }
            // A knock: three short knocks.
            let mut knock = room(&mut rnd);
            for k in 0..3 {
                let s = at / 2 + k * (R * 0.15) as usize;
                for i in 0..(R * 0.05) as usize {
                    let t = i as f32 / R;
                    knock[s + i] += loud * ((2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.6 + rnd() * 0.4) * (-t * 80.0).exp();
                }
            }
            // Typing: clicks every ~90 ms.
            let mut keys = room(&mut rnd);
            let mut s = (R * 0.1) as usize;
            while s + 200 < len {
                for i in 0..120 {
                    keys[s + i] += loud * rnd() * (-(i as f32) / 25.0).exp();
                }
                s += (R * (0.07 + 0.05 * (rnd() + 1.0) / 2.0)) as usize;
            }
            // Hiss: white noise for half a second.
            let mut hiss = room(&mut rnd);
            for i in 0..(R * 0.5) as usize {
                hiss[at / 2 + i] += loud * 0.5 * rnd();
            }
            // A fan or breath: low-passed noise, swelling.
            let mut fan = room(&mut rnd);
            let mut y = 0.0f32;
            for i in 0..(len - at / 2) {
                y = y * 0.97 + rnd() * 0.03;
                let swell = (std::f32::consts::PI * i as f32 / (len - at / 2) as f32).sin();
                fan[at / 2 + i] += loud * 6.0 * y * swell;
            }
            // A rustle: noise in uneven bursts.
            let mut rustle = room(&mut rnd);
            let mut env = 0.0f32;
            for i in 0..(len - at / 2) {
                if i % 400 == 0 {
                    env = (rnd() + 1.0) / 2.0;
                }
                let hp = rnd();
                rustle[at / 2 + i] += loud * 0.4 * env * hp;
            }
            // A door: a burst, then a low slam.
            let mut door = room(&mut rnd);
            for i in 0..(R * 0.4) as usize {
                let t = i as f32 / R;
                door[at / 2 + i] += loud * (0.3 * rnd() * (-t * 20.0).exp() + (2.0 * std::f32::consts::PI * 70.0 * t).sin() * (-t * 8.0).exp());
            }
            for (kind, pcm) in [("tap", tap), ("two-taps", taps), ("thud", thud), ("knock", knock), ("typing", keys), ("hiss", hiss), ("fan", fan), ("rustle", rustle), ("door", door)] {
                out.push((format!("{kind}-{li}-{take}"), pcm.into_iter().map(|x| x.clamp(-1.0, 1.0)).collect()));
            }
        }
    }
    out
}

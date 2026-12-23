//! When Pano changes to the language a sentence was said in: Whisper at least [`SWITCH_AT`] sure
//! of it, and the sentence at least [`SWITCH_VOICED_MS`] long in voiced sound. Both measured on
//! labelled speech, tests/language/calibration.tsv: one row per clip and window, with the
//! language it was said in, its voiced length (ears.rs `voiced_ms`) and Whisper's probability
//! for each of Pano's languages.
//!
//! The clips are Pano's own voices (Kokoro) saying sentences whose language is known:
//! - `native`: each voice in its own language (each language's command hint and lines);
//! - `english`: the English voices in English;
//! - `accent`: every other language's voices saying the English sentences with English
//!   pronunciation in their voice: accented English, which must never change the language;
//! - `accent-strong`: the same sentences read by the voice's own language's spelling rules.
//!   That changes the words themselves ("Open Chrome" read as Italian), so Whisper hears that
//!   language, up to 0.999 sure: reported, not used;
//! - `short`: every voice saying words that are the same in every language ("okay", "Chrome",
//!   "YouTube"), labelled with the voice's language: such a reply keeps the conversation's
//!   language, so changing away from the voice's own is a mistake;
//! - `recorded`: with PANORAM_SPEECH_CLIPS set to the speech test set (a folder of WAVs and
//!   phrases.txt, docs/optimization-plan.md 1a: Windows' David and Zira), those clips, English.
//!
//! Each clip is heard on the trimmed window (the processor's) and the full 30-second one (the
//! graphics card's). A mistake is a clip whose likeliest language isn't the one it was said in.
//! [`SWITCH_AT`] is the lowest thousandth above every sentence's mistake (`accent`, `native`,
//! `english`, `recorded`). Short words are another matter: Whisper hears "Netflix" said by a
//! Spanish voice as English, 0.99 sure, so no probability tells them apart. [`SWITCH_VOICED_MS`]
//! is the shortest voiced length (in ears.rs's 30 ms frames) longer than every mistake left at
//! [`SWITCH_AT`], short words included. So no clip in the file (bar `accent-strong`) would change
//! the language wrongly.
//!
//! Remake the file (needs the models folder; the processor only):
//! PANORAM_SPEECH=engine-cpu cargo test --profile quick lang::calibration::measure -- --ignored --nocapture

use super::{LANGUAGES, SWITCH_AT, SWITCH_VOICED_MS};

const FILE: &str = "tests/language/calibration.tsv";

/// English sentences: typical commands (the speech test set's first ones) and questions.
const ENGLISH: &[&str] = &[
    "Open Chrome.",
    "Click the search bar, type YouTube and press Enter.",
    "Scroll down a little.",
    "Switch to Spotify.",
    "Close this tab.",
    "What's the weather like in Chicago tomorrow?",
    "Turn the volume down to thirty percent.",
    "Can you find me a cheap flight to Madrid next week?",
    "Read me the last email from my sister.",
    "Pause the music.",
    "Make the text on this page bigger.",
    "Who won the football game last night?",
];

/// Short words said the same way in every language.
const SHORT: &[&str] = &["Okay.", "Chrome.", "YouTube.", "Spotify.", "Netflix.", "WhatsApp.", "Pano.", "Google."];

/// A language's sentences: its command hint, then lines from its table of 3 to 14 words.
fn sentences(code: &str) -> Vec<String> {
    let lang = super::by_code(code).unwrap();
    if code == "en" {
        return ENGLISH.iter().map(|s| s.to_string()).collect();
    }
    let mut out: Vec<String> = lang
        .hint
        .split_inclusive(['.', '。', '।'])
        .map(|s| s.trim().to_string())
        .filter(|s| s.chars().count() > 3)
        .collect();
    for line in lang.text.lines() {
        let Some((en, to)) = line.split_once('\t') else { continue };
        let words = en.split_whitespace().count();
        if (3..=14).contains(&words) && !to.contains(['{', '\\', '"', '\u{201c}']) && !en.contains("Pano") {
            out.push(to.to_string());
        }
        if out.len() >= 16 {
            break;
        }
    }
    out
}

/// One row: the language it was said in, how it was made, its voiced length, each language's
/// probability.
struct Row {
    said: String,
    kind: String,
    voiced: usize,
    p: Vec<f32>,
}

/// The columns before the probabilities.
const FIRST: usize = 5;

fn read() -> Vec<Row> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let codes: Vec<&str> = LANGUAGES.iter().map(|l| l.code).collect();
    assert_eq!(&head[FIRST..FIRST + codes.len()], &codes[..], "the file's languages are Pano's, in order");
    lines
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Row {
                said: f[0].to_string(),
                kind: f[2].to_string(),
                voiced: f[4].parse().unwrap(),
                p: f[FIRST..FIRST + codes.len()].iter().map(|v| v.parse().unwrap()).collect(),
            }
        })
        .collect()
}

/// The likeliest language for a row and its probability, when it isn't the one said.
fn mistake(r: &Row) -> Option<(usize, f32)> {
    let (i, p) = r.p.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
    (LANGUAGES[i].code != r.said).then_some((i, p))
}

fn sentence(r: &Row) -> bool {
    ["accent", "native", "english", "recorded"].contains(&r.kind.as_str())
}

/// What the file gives: the lowest thousandth above every sentence's mistake, then the shortest
/// voiced length (30 ms steps) above every mistake left at that.
fn measured(rows: &[Row]) -> (f32, usize) {
    let worst = rows.iter().filter(|r| sentence(r)).filter_map(mistake).map(|(_, p)| p).fold(0f32, f32::max);
    let at = ((worst * 1000.0).floor() + 1.0) / 1000.0;
    let longest = rows
        .iter()
        .filter(|r| r.kind != "accent-strong")
        .filter(|r| mistake(r).is_some_and(|(_, p)| p >= at))
        .map(|r| r.voiced)
        .max()
        .unwrap_or(0);
    (at, longest + 30)
}

/// Whether a row would change the language to one it wasn't said in.
fn switches_wrongly(r: &Row, at: f32, voiced: usize) -> bool {
    mistake(r).is_some_and(|(_, p)| p >= at) && r.voiced >= voiced
}

#[test]
fn cut_off_is_measured() {
    let rows = read();
    assert!(rows.len() > 1000, "too few clips: {}", rows.len());
    let (at, voiced) = measured(&rows);
    // What it does to the rest, by kind: clips that would change the language to the one they
    // were said in, and wrongly.
    let report = |kind: &str| {
        let of: Vec<&Row> = rows.iter().filter(|r| r.kind == kind).collect();
        let right = of
            .iter()
            .filter(|r| mistake(r).is_none() && r.p.iter().copied().fold(0f32, f32::max) >= at && r.voiced >= voiced)
            .count();
        let wrong = of.iter().filter(|r| switches_wrongly(r, at, voiced)).count();
        format!("{kind}: {right} of {} heard in their own language, {wrong} in another", of.len())
    };
    println!("at {at} and {voiced} ms voiced");
    for kind in ["native", "english", "recorded", "accent", "accent-strong", "short"] {
        println!("  {}", report(kind));
    }
    assert_eq!((SWITCH_AT, SWITCH_VOICED_MS), (at, voiced), "lang::SWITCH_AT and SWITCH_VOICED_MS should be what {FILE} gives");
    // Accented English and short words never change the language.
    for r in rows.iter().filter(|r| r.kind != "accent-strong") {
        assert!(!switches_wrongly(r, SWITCH_AT, SWITCH_VOICED_MS), "{} ({}) would switch: {:?}", r.said, r.kind, r.p);
    }
}

/// Makes tests/language/calibration.tsv from Pano's voices and the multilingual speech model.
#[test]
#[ignore]
fn measure() {
    use std::fmt::Write as _;
    let model = crate::voices::Model::load(&crate::voices::dir()).unwrap();
    let dir = crate::config::models_dir().join(crate::whisper::DIR_MULTI);
    let mut stt = crate::whisper::Stt::load_with(&dir, crate::whisper::Runner::EngineCpu).unwrap();
    stt.set_language(LANGUAGES[0]).unwrap();
    for l in LANGUAGES.iter().skip(1) {
        model.add_language(l.code).unwrap();
    }
    let to16 = |s: crate::voices::Spoken| crate::ears::resample_to_16k(&s.samples, crate::neural::kokoro::RATE as usize);
    // (said in, voice, kind, words, sound)
    let mut clips: Vec<(String, String, &str, String, Vec<f32>)> = vec![];
    let mut skipped = 0;
    let voices: Vec<&crate::voices::VoiceInfo> = crate::voices::VOICES.iter().chain(crate::voices::OTHER_VOICES).collect();
    for v in &voices {
        let own = sentences(v.lang);
        for s in &own {
            match model.say(v.id, s, 1.0) {
                Ok(a) => clips.push((v.lang.into(), v.id.into(), if v.lang == "en" { "english" } else { "native" }, s.clone(), to16(a))),
                Err(_) => skipped += 1,
            }
        }
        for s in SHORT {
            match model.say(v.id, s, 1.0) {
                Ok(a) => clips.push((v.lang.into(), v.id.into(), "short", s.to_string(), to16(a))),
                Err(_) => skipped += 1,
            }
        }
        if v.lang == "en" {
            continue;
        }
        for s in ENGLISH {
            // English pronunciation in this voice, then this language's own rules reading it.
            let ps = model.phonemes("af_heart", s).unwrap();
            if let Ok(a) = model.say_phonemes(v.id, &ps, 1.0) {
                clips.push(("en".into(), v.id.into(), "accent", s.to_string(), to16(a)));
            }
            match model.say(v.id, s, 1.0) {
                Ok(a) => clips.push(("en".into(), v.id.into(), "accent-strong", s.to_string(), to16(a))),
                Err(_) => skipped += 1,
            }
        }
    }
    if let Ok(folder) = std::env::var("PANORAM_SPEECH_CLIPS") {
        let phrases = std::fs::read_to_string(std::path::Path::new(&folder).join("phrases.txt")).unwrap_or_default();
        let truth: std::collections::HashMap<&str, &str> = phrases.lines().filter_map(|l| l.split_once('\t')).collect();
        let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(|d| d.ok().map(|d| d.path())).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
        names.sort();
        for p in names {
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let words = stem.split(['_', ' ']).next().and_then(|id| truth.get(id)).copied().unwrap_or("");
            clips.push(("en".into(), stem.clone(), "recorded", words.to_string(), crate::whisper::read_wav(&p).unwrap()));
        }
    }
    let mut out = String::from("# Made by lang::calibration::measure; see src/lang/calibration.rs.\n");
    let _ = writeln!(out, "said\tvoice\tkind\twindow\tvoiced\t{}\twords", LANGUAGES.iter().map(|l| l.code).collect::<Vec<_>>().join("\t"));
    let t = std::time::Instant::now();
    let mut detections = 0u32;
    for (said, voice, kind, words, pcm) in &clips {
        for (window, full) in [("trimmed", false), ("full", true)] {
            let p = stt.languages_on(pcm, full).unwrap();
            detections += 1;
            let ps: Vec<String> = p.iter().map(|x| format!("{x:.5}")).collect();
            let _ = writeln!(out, "{said}\t{voice}\t{kind}\t{window}\t{}\t{}\t{}", crate::ears::voiced_ms(pcm), ps.join("\t"), words.replace(['\t', '\n'], " "));
        }
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, out).unwrap();
    let rows = read();
    println!(
        "{} clips ({skipped} couldn't be said), {detections} detections in {:.0} s; cut-off {:?}",
        clips.len(),
        t.elapsed().as_secs_f32(),
        measured(&rows)
    );
    let mut worst: Vec<(&Row, (usize, f32))> = rows.iter().filter_map(|r| mistake(r).map(|m| (r, m))).collect();
    worst.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
    for (r, (i, p)) in worst.iter().take(15) {
        println!("  {} ({}) heard as {} at {p:.4}", r.said, r.kind, LANGUAGES[*i].code);
    }
}

/// The speech test set's English clips (PANORAM_SPEECH_CLIPS) on base.en and on the multilingual
/// model hearing English: word errors and time each, then what detecting each sentence's
/// language adds to the multilingual model's time. The processor unless PANORAM_SPEECH says
/// otherwise.
///
/// PANORAM_SPEECH_CLIPS=<folder> cargo test --profile quick lang::calibration::english_models -- --ignored --nocapture
#[test]
#[ignore]
fn english_models() {
    let folder = std::env::var("PANORAM_SPEECH_CLIPS").expect("PANORAM_SPEECH_CLIPS");
    let runner = match std::env::var("PANORAM_SPEECH").as_deref() {
        Ok("engine") => crate::whisper::Runner::Engine,
        _ => crate::whisper::Runner::EngineCpu,
    };
    let phrases = std::fs::read_to_string(std::path::Path::new(&folder).join("phrases.txt")).unwrap();
    let truth: std::collections::HashMap<&str, &str> = phrases.lines().filter_map(|l| l.split_once('\t')).collect();
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(|d| d.ok().map(|d| d.path())).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
    names.sort();
    let clips: Vec<(String, Vec<f32>)> = names
        .iter()
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().split(['_', ' ']).next()?.to_string();
            Some((truth.get(id.as_str())?.to_string(), crate::whisper::read_wav(p).ok()?))
        })
        .collect();
    let models = crate::config::models_dir();
    let run = |stt: &mut crate::whisper::Stt, label: &str| {
        let _ = stt.transcribe(&clips[0].1);
        let (mut words, mut errors, mut ms) = (0, 0, 0f64);
        for (said, pcm) in &clips {
            let t = std::time::Instant::now();
            let heard = stt.transcribe(pcm).unwrap();
            ms += t.elapsed().as_secs_f64() * 1000.0;
            let (w, e) = crate::whisper::word_errors(said, &heard);
            words += w;
            errors += e;
            if e > 0 && std::env::var_os("PANORAM_SPEECH_ERRORS").is_some() {
                println!("  {label}: said {said:?}, heard {heard:?}");
            }
        }
        println!("{label}: {errors} word errors of {words} ({:.2}%), {:.1} ms a clip ({} clips)", errors as f64 * 100.0 / words as f64, ms / clips.len() as f64, clips.len());
    };
    let mut en = crate::whisper::Stt::load_with(&models.join(crate::whisper::DIR), runner).unwrap();
    run(&mut en, "base.en");
    drop(en);
    let mut multi = crate::whisper::Stt::load_with(&models.join(crate::whisper::DIR_MULTI), runner).unwrap();
    multi.set_language(LANGUAGES[0]).unwrap();
    super::follow(false);
    run(&mut multi, "base, told English");
    super::follow(true);
    run(&mut multi, "base, each sentence's language detected");
    super::follow(false);
}

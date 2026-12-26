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
    read_from(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE))
}

fn read_from(path: &std::path::Path) -> Vec<Row> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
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

/// lang::UNSURE_BELOW is what its comment says on the file: no English sentence said in English
/// is below it, and it holds most of the sentences in another language that detection got wrong.
#[test]
fn unsure_cut_off_is_measured() {
    use super::UNSURE_BELOW;
    let rows = read();
    let top = |r: &Row| r.p.iter().copied().fold(0f32, f32::max);
    let english = rows.iter().filter(|r| r.kind == "english");
    assert_eq!(english.filter(|r| mistake(r).is_none() && top(r) < UNSURE_BELOW).count(), 0);
    let native: Vec<&Row> = rows.iter().filter(|r| r.kind == "native").collect();
    let wrong: Vec<&&Row> = native.iter().filter(|r| mistake(r).is_some()).collect();
    let caught = wrong.iter().filter(|r| top(r) < UNSURE_BELOW).count();
    let right_below = native.iter().filter(|r| mistake(r).is_none() && top(r) < UNSURE_BELOW).count();
    assert_eq!((caught, wrong.len(), right_below), (44, 52, 26), "lang::UNSURE_BELOW's comment gives these");
}

/// Makes tests/language/calibration.tsv from Pano's voices and the multilingual speech model.
#[test]
#[ignore]
fn measure() {
    let dir = crate::config::models_dir().join(crate::whisper::DIR);
    let mut stt = crate::whisper::Stt::load_with(&dir, crate::whisper::Runner::EngineCpu).unwrap();
    stt.set_language(LANGUAGES[0]).unwrap();
    let (clips, skipped) = make_clips();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let t = std::time::Instant::now();
    let out = rows_for(&mut stt, &clips, &["trimmed", "full"]);
    std::fs::write(&path, out).unwrap();
    let rows = read();
    println!(
        "{} clips ({skipped} couldn't be said), {} detections in {:.0} s; cut-off {:?}",
        clips.len(),
        rows.len(),
        t.elapsed().as_secs_f32(),
        measured(&rows)
    );
    let mut worst: Vec<(&Row, (usize, f32))> = rows.iter().filter_map(|r| mistake(r).map(|m| (r, m))).collect();
    worst.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
    for (r, (i, p)) in worst.iter().take(15) {
        println!("  {} ({}) heard as {} at {p:.4}", r.said, r.kind, LANGUAGES[*i].code);
    }
}

/// A clip: the language it was said in, the voice, the kind, the words and the sound (16 kHz).
type Clip = (String, String, String, String, Vec<f32>);

/// The file's text for `clips` heard on each of `windows` ("trimmed", "full").
fn rows_for(stt: &mut crate::whisper::Stt, clips: &[Clip], windows: &[&str]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("# Made by lang::calibration::measure; see src/lang/calibration.rs.\n");
    let _ = writeln!(out, "said\tvoice\tkind\twindow\tvoiced\t{}\twords", LANGUAGES.iter().map(|l| l.code).collect::<Vec<_>>().join("\t"));
    for (said, voice, kind, words, pcm) in clips {
        for window in windows {
            let p = stt.languages_on(pcm, *window == "full").unwrap();
            let ps: Vec<String> = p.iter().map(|x| format!("{x:.5}")).collect();
            let _ = writeln!(out, "{said}\t{voice}\t{kind}\t{window}\t{}\t{}\t{}", crate::ears::voiced_ms(pcm), ps.join("\t"), words.replace(['\t', '\n'], " "));
        }
    }
    out
}

/// The clips the file is made from: Pano's voices saying each kind, then the speech test set
/// (PANORAM_SPEECH_CLIPS) when set. With PANORAM_LANG_CLIPS set to a folder, they're made once
/// and kept there (32-bit sound, so they're exactly the same each time).
fn make_clips() -> (Vec<Clip>, usize) {
    let kept = std::env::var_os("PANORAM_LANG_CLIPS").map(std::path::PathBuf::from);
    if let Some(index) = kept.as_ref().map(|k| k.join("index.tsv")).filter(|i| i.exists()) {
        let text = std::fs::read_to_string(&index).unwrap();
        let clips = text
            .lines()
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let raw = std::fs::read(index.parent().unwrap().join(f[4])).unwrap();
                let pcm = raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                (f[0].to_string(), f[1].to_string(), f[2].to_string(), f[3].to_string(), pcm)
            })
            .collect();
        return (clips, 0);
    }
    let model = crate::voices::Model::load(&crate::voices::dir()).unwrap();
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
    let clips: Vec<Clip> = clips.into_iter().map(|(a, b, k, w, s)| (a, b, k.to_string(), w, s)).collect();
    if let Some(dir) = kept {
        std::fs::create_dir_all(&dir).unwrap();
        let mut index = String::new();
        for (i, (said, voice, kind, words, pcm)) in clips.iter().enumerate() {
            let name = format!("{i:04}.f32");
            std::fs::write(dir.join(&name), pcm.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
            index.push_str(&format!("{said}\t{voice}\t{kind}\t{}\t{name}\n", words.replace(['\t', '\n'], " ")));
        }
        std::fs::write(dir.join("index.tsv"), index).unwrap();
    }
    (clips, skipped)
}

/// Speech model files compared (docs/optimization-plan.md, 1l): the multilingual model at half
/// precision and stored as whole numbers (neural/quant.rs). For each: file size, load time,
/// word errors and time a clip on the speech test set (told English, and detecting each
/// sentence's language), and language detection on this file's clips: mistakes, what the cut-off
/// in use does with them, and the cut-off they'd give. The processor (`PANORAM_SPEECH=engine` for
/// the graphics card).
///
/// PANORAM_SPEECH_CLIPS=<speech set> PANORAM_LANG_CLIPS=<folder> PANORAM_QUANT_OUT=<folder>
/// [PANORAM_QUANT=f16,q8_0,...] [PANORAM_QUANT_WINDOWS=trimmed] cargo test --profile quick
/// lang::calibration::quant_candidates -- --ignored --nocapture
#[test]
#[ignore]
fn quant_candidates() {
    use crate::neural::quant;
    use crate::whisper::{Runner, Stt};
    let runner = match std::env::var("PANORAM_SPEECH").as_deref() {
        Ok("engine") => Runner::Engine,
        _ => Runner::EngineCpu,
    };
    let list = std::env::var("PANORAM_QUANT").unwrap_or_else(|_| "f16,q8_0,q8_0+tokens,q8_0+tokens+positions,q6_0+tokens+positions,q5_1+tokens+positions,q5_0+tokens+positions,q4_1+tokens+positions,q4_0+tokens+positions".into());
    let windows_env = std::env::var("PANORAM_QUANT_WINDOWS").unwrap_or_else(|_| "trimmed,full".into());
    // "none": only the speech test set (for timing).
    let windows: Vec<&str> = windows_env.split(',').filter(|w| !w.is_empty() && *w != "none").collect();
    let out = std::path::PathBuf::from(std::env::var("PANORAM_QUANT_OUT").expect("PANORAM_QUANT_OUT"));
    let source = crate::config::models_dir().join(crate::whisper::DIR);
    let t = crate::neural::speech::Tensors::read(&source.join("model-f16.safetensors")).unwrap();
    // The speech test set.
    let folder = std::env::var("PANORAM_SPEECH_CLIPS").expect("PANORAM_SPEECH_CLIPS");
    let phrases = std::fs::read_to_string(std::path::Path::new(&folder).join("phrases.txt")).unwrap();
    let truth: std::collections::HashMap<&str, &str> = phrases.lines().filter_map(|l| l.split_once('\t')).collect();
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(|d| d.ok().map(|d| d.path())).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
    names.sort();
    let speech: Vec<(String, Vec<f32>)> = names
        .iter()
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().split(['_', ' ']).next()?.to_string();
            Some((truth.get(id.as_str())?.to_string(), crate::whisper::read_wav(p).ok()?))
        })
        .collect();
    let (clips, _) = make_clips();
    println!("{} speech clips, {} language clips, windows {windows:?}", speech.len(), clips.len());
    for kind in list.split(',') {
        let dir = out.join(kind.replace('+', "-"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["config.json", "tokenizer.json"] {
            std::fs::copy(source.join(f), dir.join(f)).unwrap();
        }
        let file = if kind == "f16" {
            let f = dir.join("model-f16.safetensors");
            t.write(&f).unwrap();
            f
        } else {
            let s = quant::Scheme::parse(kind).unwrap();
            let f = dir.join(crate::whisper::QUANT_FILE);
            quant::write(&t, &s, kind, &f).unwrap();
            f
        };
        let size = std::fs::metadata(&file).unwrap().len();
        let mut load_ms = f64::MAX;
        for _ in 0..3 {
            let at = std::time::Instant::now();
            drop(Stt::load_with(&dir, runner).unwrap());
            load_ms = load_ms.min(at.elapsed().as_secs_f64() * 1000.0);
        }
        let mut stt = Stt::load_with(&dir, runner).unwrap();
        stt.set_language(LANGUAGES[0]).unwrap();
        let wer = |stt: &mut Stt, label: &str| {
            let _ = stt.transcribe(&speech[0].1);
            let (mut words, mut errors, mut ms) = (0, 0, 0f64);
            for (said, pcm) in &speech {
                let at = std::time::Instant::now();
                let heard = stt.transcribe(pcm).unwrap();
                ms += at.elapsed().as_secs_f64() * 1000.0;
                let (w, e) = crate::whisper::word_errors(said, &heard);
                words += w;
                errors += e;
                if e > 0 {
                    println!("    {kind} {label}: said {said:?}, heard {heard:?}");
                }
            }
            format!("{errors}/{words} word errors {label}, {:.1} ms a clip", ms / speech.len() as f64)
        };
        super::follow(false);
        let told = wer(&mut stt, "told English");
        super::follow(true);
        let detected = wer(&mut stt, "detecting");
        super::follow(false);
        if windows.is_empty() {
            println!("{kind}: {:.1} MB, load {load_ms:.0} ms; {told}; {detected}", size as f64 / 1e6);
            continue;
        }
        let at = std::time::Instant::now();
        let text = rows_for(&mut stt, &clips, &windows);
        let detect_s = at.elapsed().as_secs_f32();
        let tsv = out.join(format!("{}.tsv", kind.replace('+', "-")));
        std::fs::write(&tsv, text).unwrap();
        let rows = read_from(&tsv);
        let mistakes = |pred: &dyn Fn(&Row) -> bool| rows.iter().filter(|r| pred(r)).filter(|r| mistake(r).is_some()).count();
        let sentences = rows.iter().filter(|r| sentence(r)).count();
        let right = ["native", "accent", "english", "recorded"]
            .iter()
            .map(|k| {
                let n = rows
                    .iter()
                    .filter(|r| r.kind == *k)
                    .filter(|r| mistake(r).is_none() && r.p.iter().copied().fold(0f32, f32::max) >= SWITCH_AT && r.voiced >= SWITCH_VOICED_MS)
                    .count();
                format!("{k} {n}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let wrong = rows.iter().filter(|r| r.kind != "accent-strong" && switches_wrongly(r, SWITCH_AT, SWITCH_VOICED_MS)).count();
        println!(
            "{kind}: {:.1} MB, load {load_ms:.0} ms; {told}; {detected}; detection: {} of {sentences} sentences' likeliest language wrong ({} counting short words), at the cut-off in use {right} change to their own language and {wrong} wrongly; own cut-off {:?}; {detect_s:.0} s",
            size as f64 / 1e6,
            mistakes(&|r| sentence(r)),
            mistakes(&|r| r.kind != "accent-strong"),
            measured(&rows)
        );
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
    let mut en = crate::whisper::Stt::load_with(&models.join(crate::whisper::OLD_DIR), runner).unwrap();
    run(&mut en, "base.en");
    drop(en);
    let mut multi = crate::whisper::Stt::load_with(&models.join(crate::whisper::DIR), runner).unwrap();
    multi.set_language(LANGUAGES[0]).unwrap();
    super::follow(false);
    run(&mut multi, "base, told English");
    super::follow(true);
    run(&mut multi, "base, each sentence's language detected");
    super::follow(false);
}

/// What hearing a sentence again in the next likeliest language does (lang::second_try, ears.rs):
/// on each clip whose detection is unsure (below UNSURE_BELOW, long enough), the clip heard in
/// the language it would be heard in and in the next likeliest, how often the clearer one is the
/// language it was said in, how often [`crate::ears::settled`] calls it settled, and the time it
/// adds. Also the owner's "tu hablo espanol" (Dec 25, 2026) in each Spanish voice. The graphics
/// card with PANORAM_SPEECH=engine, else the processor; PANORAM_LANG_CLIPS keeps the clips.
///
/// PANORAM_SPEECH=engine PANORAM_LANG_CLIPS=<folder> cargo test --profile quick
/// lang::calibration::second_try_measure -- --ignored --nocapture
#[test]
#[ignore]
fn second_try_measure() {
    use crate::whisper::{Runner, Stt};
    let runner = match std::env::var("PANORAM_SPEECH").as_deref() {
        Ok("engine") => Runner::Engine,
        _ => Runner::EngineCpu,
    };
    let dir = crate::config::models_dir().join(crate::whisper::DIR);
    let mut stt = Stt::load_with(&dir, runner).unwrap();
    stt.set_language(LANGUAGES[0]).unwrap();
    super::follow(true);
    let (mut clips, _) = make_clips();
    let model = crate::voices::Model::load(&crate::voices::dir()).unwrap();
    model.add_language("es").unwrap();
    for v in crate::voices::VOICES.iter().chain(crate::voices::OTHER_VOICES).filter(|v| v.lang == "es") {
        if let Ok(a) = model.say(v.id, "tu hablo espanol", 1.0) {
            let pcm = crate::ears::resample_to_16k(&a.samples, crate::neural::kokoro::RATE as usize);
            clips.push(("es".into(), v.id.into(), "owner".into(), "tu hablo espanol".into(), pcm));
        }
    }
    // (kind, tried, clearer is right, right and settled, wrong and settled, ms added)
    let mut by_kind: std::collections::BTreeMap<String, (usize, usize, usize, usize, usize, Vec<f32>)> = Default::default();
    let mut plain_ms = vec![];
    for (said, voice, kind, words, pcm) in clips.iter().filter(|c| c.2 != "accent-strong") {
        let t = std::time::Instant::now();
        let first = stt.transcribe(pcm).unwrap_or_default();
        plain_ms.push(t.elapsed().as_secs_f32() * 1000.0);
        let likely = stt.last_languages.clone();
        let used = stt.last_language;
        let Some(other) = super::second_try(&likely, used, &|| crate::ears::voiced_ms(pcm)) else { continue };
        let t = std::time::Instant::now();
        let (a, ca) = stt.transcribe_in(pcm, used).unwrap();
        let (b, cb) = stt.transcribe_in(pcm, other).unwrap();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let kept = if !b.trim().is_empty() && cb > ca { other } else { used };
        let right = kept.code == said;
        let settled = crate::ears::settled(&a, ca, &b, cb);
        let e = by_kind.entry(kind.clone()).or_default();
        e.0 += 1;
        e.1 += right as usize;
        e.2 += (right && settled) as usize;
        e.3 += (!right && settled) as usize;
        e.4 += (right && !settled) as usize;
        e.5.push(ms);
        if kind == "owner" || !right {
            println!("{kind} {voice} [{said}] \"{words}\": first \"{first}\"; {} {ca:.2} \"{a}\" / {} {cb:.2} \"{b}\"; kept {}{}", used.code, other.code, kept.code, if settled { ", settled" } else { "" });
        }
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    println!("a plain transcription: {:.0} ms on average over {} clips", mean(&plain_ms), plain_ms.len());
    for (kind, (n, right, right_settled, wrong_settled, right_unsettled, ms)) in &by_kind {
        println!(
            "{kind}: {n} heard again; the clearer was right in {right}; settled and right {right_settled}, settled and wrong {wrong_settled}, right but unsettled {right_unsettled}; {:.0} ms added on average",
            mean(ms)
        );
    }
}

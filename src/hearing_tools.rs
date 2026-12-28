//! Command-line tools for training and checking the speech model elsewhere (projord-ai's Hearing
//! job): Pano's voices saying lines, the speech model hearing a list of clips exactly as Panoram
//! hears speech, and a speech model's weights stored the way Panoram downloads them.
//!
//! - `Panoram --say-lines <list.tsv> <folder>`: each row `id<TAB>voice<TAB>speed<TAB>text` becomes
//!   `<folder>/<id>.wav` (16 kHz mono, 16-bit), said by that Kokoro voice at that speed. Rows already
//!   written are skipped, so a stopped run carries on. `--say-mixed` is the same, named so a caller
//!   can tell a build that also takes a mix of voices for the voice (`id*weight+id*weight`,
//!   voices::mix_of: projord-ai's wake word hears many speakers made this way).
//! - `Panoram --hear-list <list.tsv> <out.tsv>`: each row `id<TAB>wav path<TAB>language code` is
//!   transcribed by the speech model in PANORAM_SPEECH_DIR (or the one Pano hears with) as for
//!   someone whose Pano speaks that language, through [`Stt::transcribe`]; writes `id<TAB>heard text`.
//! - `Panoram --hear-words <list.tsv> <out.jsonl>`: each row `id<TAB>wav path<TAB>text` (16 kHz
//!   mono, English) is heard by the phone recognizer (phones/); each word's sounds, as the voice's
//!   phonemes with the guide's stress, are written beside the guide's own: one json line a clip,
//!   `{"id", "words": [[word, guide, heard or null], ...]}`. projord-ai's pronunciation card reads them.
//! - `Panoram --speech-quantize <weights.safetensors> <out.safetensors> [kind]`: the weights (32- or
//!   16-bit, Hugging Face's names) stored as `kind` (default q8_0+tokens, the speech model's
//!   download) by neural/quant.rs.

use crate::whisper::Stt;
use anyhow::{anyhow, bail, Context, Result};
use std::io::Write as _;
use std::path::Path;

/// How the speech model's download is stored: whole numbers of 8 bits with the token table too.
pub const DEFAULT_KIND: &str = "q8_0+tokens";

pub fn say_lines(list: &str, folder: &str) -> Result<String> {
    let text = std::fs::read_to_string(list).with_context(|| format!("read {list}"))?;
    let out = Path::new(folder);
    std::fs::create_dir_all(out)?;
    let model = crate::voice::model(&|s| eprintln!("{s}")).map_err(|e| anyhow!(e))?;
    let mut packs = std::collections::HashSet::new();
    let (mut made, mut kept, mut failed) = (0, 0, 0);
    for (n, row) in text.lines().enumerate() {
        let cols: Vec<&str> = row.splitn(4, '\t').collect();
        let [id, voice, speed, said] = cols[..] else { continue };
        let to = out.join(format!("{id}.wav"));
        if to.exists() {
            kept += 1;
            continue;
        }
        // A voice or a mix of voices (`id*weight+id*weight`); any other name is refused, never
        // said in the default voice.
        let mix = crate::voices::mix_of(voice);
        let ids: Vec<&str> = match &mix {
            Some(m) => m.iter().map(|(id, _)| *id).collect(),
            None if crate::voices::known(voice) => vec![voice],
            None => {
                eprintln!("{id}: no voice {voice}");
                failed += 1;
                continue;
            }
        };
        for v in ids {
            let lang = crate::voices::info(v).lang;
            if lang != "en" && packs.insert(lang) {
                crate::voices::ensure_pack(lang, &|s| eprintln!("{s}"))?;
            }
        }
        let speed: f32 = speed.parse().unwrap_or(1.0);
        let said_by = if mix.is_some() { model.say_mix(voice, said, speed) } else { model.say(voice, said, speed) };
        match said_by {
            Ok(spoken) => {
                let pcm = crate::ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize);
                crate::whisper::write_wav(&to, &pcm)?;
                made += 1;
            }
            Err(e) => {
                eprintln!("{id}: {e:#}");
                failed += 1;
            }
        }
        if n % 100 == 0 {
            eprintln!("said {n} lines");
        }
    }
    Ok(format!("said {made} lines, {kept} already there, {failed} failed"))
}

pub fn hear_list(list: &str, out: &str) -> Result<String> {
    let text = std::fs::read_to_string(list).with_context(|| format!("read {list}"))?;
    let dir = crate::whisper::hearing_dir();
    let mut stt = Stt::load(&dir)?;
    let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let mut n = 0;
    let at = std::time::Instant::now();
    for row in text.lines() {
        let cols: Vec<&str> = row.split('\t').collect();
        let [id, path, lang] = cols[..] else { continue };
        let lang = crate::lang::by_code(lang).ok_or_else(|| anyhow!("unknown language {lang}"))?;
        // As for someone whose Pano speaks that language: heard in it, with its own hint.
        crate::lang::set(lang.code);
        stt.set_language(lang)?;
        let pcm = crate::whisper::read_wav(Path::new(path)).with_context(|| format!("read {path}"))?;
        let heard = stt.transcribe(&pcm)?;
        writeln!(file, "{id}\t{}", heard.replace(['\t', '\n', '\r'], " "))?;
        n += 1;
        if n % 100 == 0 {
            eprintln!("heard {n} clips");
        }
    }
    file.flush()?;
    Ok(format!("heard {n} clips with {} ({}) in {:.0} s", dir.display(), stt.describe(), at.elapsed().as_secs_f32()))
}

pub fn hear_words(list: &str, out: &str) -> Result<String> {
    let text = std::fs::read_to_string(list).with_context(|| format!("read {list}"))?;
    // A computer that hasn't run Panoram yet (a training machine) fetches them as the app does.
    crate::phones::ensure(&crate::phones::dir())?;
    crate::voices::ensure(&crate::voices::dir(), &|_| {})?;
    let rec = crate::phones::recognizer()?;
    let voice = crate::voices::Model::load(&crate::voices::dir())?;
    let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let (mut n, mut audio_s) = (0usize, 0f32);
    let at = std::time::Instant::now();
    for row in text.lines() {
        let cols: Vec<&str> = row.split('\t').collect();
        let [id, path, said] = cols[..] else { continue };
        let pcm = crate::whisper::read_wav(Path::new(path)).with_context(|| format!("read {path}"))?;
        if pcm.len() > crate::phones::MAX_SAMPLES {
            continue;
        }
        audio_s += pcm.len() as f32 / 16_000.0;
        let heard = rec.phones(&pcm)?;
        let words: Vec<String> = said
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        let guide = |w: &str| voice.guide_phonemes(w).unwrap_or_default();
        let found = crate::phones::align::word_sounds(&heard, &words, &guide);
        let rows: Vec<serde_json::Value> = words
            .iter()
            .zip(found)
            .map(|(w, f)| {
                let g = guide(w);
                let h = f.map(|s| crate::phones::map::with_stress(&crate::phones::map::to_voice(&s), &g));
                serde_json::json!([w, g, h])
            })
            .collect();
        writeln!(file, "{}", serde_json::json!({ "id": id, "words": rows }))?;
        n += 1;
        if n % 100 == 0 {
            eprintln!("heard {n} clips");
        }
    }
    file.flush()?;
    let s = at.elapsed().as_secs_f32();
    Ok(format!("heard the words of {n} clips ({audio_s:.0} s of audio) in {s:.0} s"))
}

pub fn quantize(from: &str, to: &str, kind: &str) -> Result<String> {
    let t = crate::neural::speech::Tensors::read(Path::new(from))?;
    let scheme = crate::neural::quant::Scheme::parse(kind)?;
    if t.iter().next().is_none() {
        bail!("{from} has no tensors");
    }
    crate::neural::quant::write(&t, &scheme, kind, Path::new(to))?;
    Ok(format!("wrote {to} ({kind}, {} bytes)", std::fs::metadata(to)?.len()))
}

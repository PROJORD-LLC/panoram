//! Measures Pano's voice for the optimization plan, and gates a change to its files: run
//! `voice_bench` before and after (or with the candidate files in another downloads folder),
//! then `voice_bench_compare` on the two outputs.
//!
//! PANORAM_TEST_DOWNLOADS_DIR=<folder holding models/voice> PANORAM_VOICE_BENCH=<out folder>
//! [PANORAM_VOICE_SENTENCES=<projord-ai/training/pronounce>] [PANORAM_VOICE_EN=<one English sentence a line>]
//! [PANORAM_VOICE_SETS=en,ja (only these)]
//! cargo test --profile quick voice_bench -- --ignored --nocapture --test-threads 1
//!
//! PANORAM_VOICE_BENCH_A=<out folder> PANORAM_VOICE_BENCH_B=<out folder>
//! cargo test --profile quick voice_bench_compare -- --ignored --nocapture

use super::*;
use std::fmt::Write as _;
use std::time::Instant;

/// Each language's set: its code, the voice it's heard in, and the folder its extra sentences are in.
const SETS: &[(&str, &str, &str)] = &[
    ("en", "af_heart", ""),
    ("en-gb", "bf_isabella", ""),
    ("es", "ef_dora", "es"),
    ("fr", "ff_siwis", "fr"),
    ("it", "if_sara", "it"),
    ("pt-BR", "pf_dora", "pt-br"),
    ("hi", "hf_alpha", "hi"),
    ("ja", "jf_alpha", "ja"),
    ("zh", "zf_xiaoxiao", "zh"),
];

fn mb(b: Option<u64>) -> String {
    b.map_or("?".into(), |b| format!("{:.0}", b as f64 / 1048576.0))
}

fn files_under(dir: &Path, out: &mut Vec<(String, u64)>, base: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, out, base);
        } else if let Ok(m) = p.metadata() {
            out.push((p.strip_prefix(base).unwrap().display().to_string().replace('\\', "/"), m.len()));
        }
    }
}

#[test]
#[ignore]
fn voice_bench() {
    let Ok(out) = std::env::var("PANORAM_VOICE_BENCH") else { return };
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let mut summary = String::new();
    let mut files = vec![];
    files_under(&dir(), &mut files, &dir());
    files.sort();
    for (f, n) in &files {
        writeln!(summary, "file\t{f}\t{n}").unwrap();
    }
    let first: u64 = files.iter().filter(|(f, _)| FILES.iter().any(|(g, _)| g == f)).map(|(_, n)| n).sum();
    writeln!(summary, "first download bytes\t{first}").unwrap();

    let mem0 = crate::sleep::resident();
    let t = Instant::now();
    let m = Model::load(&dir()).unwrap();
    let load_ms = t.elapsed().as_secs_f32() * 1000.0;
    let mem1 = crate::sleep::resident();
    writeln!(summary, "load ms\t{load_ms:.0}\nmemory MB before, after load\t{}\t{}", mb(mem0), mb(mem1)).unwrap();
    println!("load {load_ms:.0} ms, memory {} -> {} MB", mb(mem0), mb(mem1));

    let extra = std::env::var("PANORAM_VOICE_SENTENCES").ok().map(PathBuf::from);
    let only = std::env::var("PANORAM_VOICE_SETS").unwrap_or_default();
    for (set, voice, folder) in SETS {
        if !only.is_empty() && !only.split(',').any(|o| o == *set) {
            continue;
        }
        let v = info(voice);
        if v.lang != "en" && !pack_dir(v.lang).join("voices.safetensors").exists() {
            println!("{set}: not on this computer");
            continue;
        }
        if v.british && !gb_ready(&dir()) {
            println!("{set}: British files not on this computer");
            continue;
        }
        let code = v.lang;
        let t = Instant::now();
        m.warm(voice);
        let warm_ms = t.elapsed().as_secs_f32() * 1000.0;
        let lines: Vec<String> = crate::lang::check::LINES.iter().find(|(c, _)| *c == code).unwrap().1.iter().map(|s| s.to_string()).collect();
        let mut sents = lines.clone();
        let more = if code == "en" {
            std::env::var("PANORAM_VOICE_EN").ok().map(PathBuf::from)
        } else {
            extra.as_ref().map(|d| d.join(folder).join("sentences.txt"))
        };
        if let Some(text) = more.and_then(|p| std::fs::read_to_string(p).ok()) {
            sents.extend(text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()));
        }
        let t = Instant::now();
        let mut ps_out = String::new();
        for s in &sents {
            let ps = m.phonemes(voice, s).unwrap();
            writeln!(ps_out, "{s}\t{ps}").unwrap();
        }
        let ps_ms = t.elapsed().as_secs_f32() * 1000.0 / sents.len() as f32;
        std::fs::write(out.join(format!("phonemes-{set}.tsv")), ps_out).unwrap();

        // Each line with fixed random numbers, kept for the comparison.
        let mut make_ms = 0f32;
        let mut audio_s = 0f32;
        for (i, line) in lines.iter().enumerate() {
            let ps = m.phonemes(voice, line).unwrap();
            let contour = crate::intonation::contour(crate::intonation::lang_of_voice(voice), line);
            let t = Instant::now();
            let s = m.make(voice, &ps, 1.0, contour, Some(900 + i as u64)).unwrap().samples;
            make_ms += t.elapsed().as_secs_f32() * 1000.0;
            audio_s += s.len() as f32 / 24000.0;
            let bytes: Vec<u8> = s.iter().flat_map(|x| x.to_le_bytes()).collect();
            std::fs::write(out.join(format!("{set}-{}.f32", i + 1)), bytes).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("{set}-{}.wav", i + 1)), &s).unwrap();
        }
        // Time to the first sound: the first piece of the second line (the first one Pano would
        // play), quickest of three, after the text step.
        let first = first_piece(&lines[1]).map_or(lines[1].clone(), |(h, _)| h);
        let mut first_ms = f32::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            m.say(voice, &first, 1.0).unwrap();
            first_ms = first_ms.min(t.elapsed().as_secs_f32() * 1000.0);
        }
        // Real-time factor on a long line: all five said as one, quickest of two.
        let long = lines.join(" ");
        let mut long_ms = f32::MAX;
        let mut long_s = 0.0;
        for _ in 0..2 {
            let t = Instant::now();
            let s = m.say(voice, &long, 1.0).unwrap();
            long_ms = long_ms.min(t.elapsed().as_secs_f32() * 1000.0);
            long_s = s.samples.len() as f32 / 24000.0;
        }
        let row = format!(
            "{set}\twarm ms {warm_ms:.0}\ttext step ms/sentence {ps_ms:.2} ({} sentences)\tshort lines x real time {:.1}\tfirst piece {first:?} made in {first_ms:.0} ms\tlong line {long_s:.1} s in {long_ms:.0} ms ({:.1}x real time)\tmemory MB {}",
            sents.len(),
            audio_s * 1000.0 / make_ms,
            long_s * 1000.0 / long_ms,
            mb(crate::sleep::resident())
        );
        println!("{row}");
        writeln!(summary, "{row}").unwrap();
    }
    std::fs::write(out.join("summary.tsv"), summary).unwrap();
}

/// Each band's level in dB, frame by frame: 40 bands spaced as the ear hears pitch, from 60 Hz to
/// 11 kHz, over frames of 1,024 samples a quarter apart.
fn mel_frames(x: &[f32]) -> Vec<[f32; 40]> {
    const N: usize = 1024;
    let mel = |hz: f32| 2595.0 * (1.0 + hz / 700.0).log10();
    let edges: Vec<f32> = (0..=40).map(|i| mel(60.0) + (mel(11000.0) - mel(60.0)) * i as f32 / 40.0).collect();
    let band_of: Vec<Option<usize>> = (0..N / 2)
        .map(|k| {
            let m = mel(k as f32 * 24000.0 / N as f32);
            edges.windows(2).position(|w| m >= w[0] && m < w[1])
        })
        .collect();
    let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
    let mut frames = vec![];
    let mut at = 0;
    while at + N <= x.len() {
        let mut e = [1e-10f32; 40];
        let mut re: Vec<f32> = x[at..at + N].iter().zip(&win).map(|(a, w)| a * w).collect();
        let mut im = vec![0f32; N];
        fft(&mut re, &mut im);
        for k in 1..N / 2 {
            if let Some(b) = band_of[k] {
                e[b] += re[k] * re[k] + im[k] * im[k];
            }
        }
        frames.push(e.map(|v| 10.0 * v.log10()));
        at += N / 4;
    }
    frames
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (c, sn) = ((ang * k as f32).cos(), (ang * k as f32).sin());
                let (a, b) = (s + k, s + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * sn, re[b] * sn + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// The mean distance in dB between two sounds' mel bands, over frames within 50 dB of the
/// loudest (the quiet between words left out); the shorter length is compared.
fn mel_distance(a: &[f32], b: &[f32]) -> f32 {
    let (fa, fb) = (mel_frames(a), mel_frames(b));
    let loud = fa.iter().map(|f| f.iter().cloned().fold(f32::MIN, f32::max)).fold(f32::MIN, f32::max);
    let (mut sum, mut n) = (0f32, 0usize);
    for (x, y) in fa.iter().zip(&fb) {
        if x.iter().cloned().fold(f32::MIN, f32::max) < loud - 50.0 {
            continue;
        }
        for k in 0..40 {
            sum += (x[k] - y[k]).abs();
            n += 1;
        }
    }
    sum / n.max(1) as f32
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' }).collect::<String>().split_whitespace().map(String::from).collect()
}

/// Word error rate of `heard` against `said`; for languages written without spaces, by character.
fn error_rate(said: &str, heard: &str, by_char: bool) -> f32 {
    let (a, b): (Vec<String>, Vec<String>) = if by_char {
        let f = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).map(|c| c.to_string()).collect();
        (f(said), f(heard))
    } else {
        (words(said), words(heard))
    };
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(x != y)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()] as f32 / a.len().max(1) as f32
}

#[test]
#[ignore]
fn voice_bench_compare() {
    let (Ok(a), Ok(b)) = (std::env::var("PANORAM_VOICE_BENCH_A"), std::env::var("PANORAM_VOICE_BENCH_B")) else { return };
    let (a, b) = (PathBuf::from(a), PathBuf::from(b));
    let mut report = String::new();
    for (set, voice, _) in SETS {
        let (Ok(pa), Ok(pb)) = (std::fs::read_to_string(a.join(format!("phonemes-{set}.tsv"))), std::fs::read_to_string(b.join(format!("phonemes-{set}.tsv")))) else { continue };
        let (la, lb): (Vec<&str>, Vec<&str>) = (pa.lines().collect(), pb.lines().collect());
        let differ: Vec<(&&str, &&str)> = la.iter().zip(&lb).filter(|(x, y)| x != y).collect();
        let r = format!("{set}: phonemes {} of {} sentences the same{}", la.len() - differ.len(), la.len(), if la.len() == lb.len() { "" } else { " (counts differ)" });
        println!("{r}");
        writeln!(report, "{r}").unwrap();
        for (x, y) in differ.iter().take(20) {
            println!("  A {x}\n  B {y}");
            writeln!(report, "  A {x}\n  B {y}").unwrap();
        }
        let lang = crate::lang::by_code(info(voice).lang).unwrap();
        // A fresh speech model for each language, as lang/check.rs hears them.
        let mut stt = crate::whisper::Stt::load(&crate::whisper::hearing_dir()).ok();
        if let Some(s) = stt.as_mut() {
            s.set_language(lang).unwrap();
        }
        let by_char = matches!(lang.code, "ja" | "zh");
        let lines = crate::lang::check::LINES.iter().find(|(c, _)| *c == lang.code).unwrap().1;
        for (i, said) in lines.iter().enumerate() {
            let read = |d: &Path| -> Option<Vec<f32>> { std::fs::read(d.join(format!("{set}-{}.f32", i + 1))).ok().map(|b| b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()) };
            let (Some(xa), Some(xb)) = (read(&a), read(&b)) else { continue };
            let n = xa.len().min(xb.len());
            let peak = xa[..n].iter().zip(&xb[..n]).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
            let (ha, hb) = match stt.as_mut() {
                Some(s) => {
                    let mut hear = |x: &[f32]| s.transcribe(&crate::ears::resample_to_16k(x, 24000)).unwrap_or_default();
                    (hear(&xa), hear(&xb))
                }
                None => (String::new(), String::new()),
            };
            let r = format!(
                "  {set} {}: {} vs {} samples, largest sample difference {peak:.5}, mel distance {:.3} dB; heard A {:.2} B {:.2} errors ({:?} / {:?})",
                i + 1,
                xa.len(),
                xb.len(),
                mel_distance(&xa, &xb),
                error_rate(said, &ha, by_char),
                error_rate(said, &hb, by_char),
                ha.trim(),
                hb.trim()
            );
            println!("{r}");
            writeln!(report, "{r}").unwrap();
        }
    }
    std::fs::write(b.join("compare.txt"), report).unwrap();
}

/// An earlier version's voice folder moves to the new files: the download fetches only what
/// changed, the old files go, and Pano speaks with the new ones. Needs the network.
/// PANORAM_TEST_DOWNLOADS_DIR=<a copy of a Panoram folder with an earlier version's models/voice>
/// cargo test --profile quick voice_moves_to_new_files -- --ignored --nocapture
#[test]
#[ignore]
fn voice_moves_to_new_files() {
    if std::env::var_os(crate::config::TEST_DOWNLOADS).is_none() || !dir().join("kokoro.safetensors").exists() {
        return;
    }
    let root = crate::config::models_dir().parent().unwrap().to_path_buf();
    ensure(&dir(), &|s| println!("{s}")).unwrap();
    ensure_pack("ja", &|s| println!("{s}")).unwrap();
    for (f, _) in FILES.iter().chain(GB_FILES) {
        if *f != "gb_gold.json.gz" && *f != "guess_gb-q8.bin" {
            assert!(dir().join(f).is_file(), "{f} not downloaded");
        }
    }
    let gone = crate::items::leftovers_in(&root, None);
    println!("removed: {gone:?}");
    let m = Model::load(&dir()).unwrap();
    let en = m.phonemes("af_heart", "Panoram opened Spotify for you.").unwrap();
    let ja = m.phonemes("jf_alpha", "クロームを開きました。").unwrap();
    println!("{en}\n{ja}");
    assert!(en.contains("pˈænəɹˌæm") && !ja.is_empty());
}

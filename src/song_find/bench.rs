//! `Panoram --song-bench <folder> [service ...]`: measures the song recognition services on the
//! owner's own clips, for choosing one (plan part AB, decision 1). It runs on the owner's computer
//! and calls each service that's set up (services.rs: a trial key in the environment), so every
//! clip it sends is a lookup the service may charge for; a service that isn't set up is listed
//! with why, and nothing is sent to it.
//!
//! The folder holds the clips (WAV, FLAC, MP3, Ogg, or what the system decodes) and:
//! - `answers.tsv`: `file<TAB>title<TAB>artist<TAB>kind`, kind one of playing, sung, hummed,
//!   whistled ("playing": a recording, as the computer plays it; the rest: the owner's voice);
//! - `prices.tsv` (optional): `service<TAB>US dollars per lookup`, from each service's plan.
//!
//! It writes `results.tsv` there (each clip, each service: what came back and whether it's right)
//! and returns a summary: for each service and kind, right first, right in the first three, no
//! match, errors, the median time and the cost. Only the first 15 seconds of a clip are sent,
//! as Panoram's longest window.

use super::services::{self, Clip, Match, Service};
use super::{melody, Source};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// One clip the owner recorded, with the song it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub file: String,
    pub title: String,
    pub artist: String,
    pub kind: String,
}

const KINDS: &[&str] = &["playing", "sung", "hummed", "whistled"];

/// `answers.tsv`'s rows; a row with a kind not in [`KINDS`] is refused.
pub fn answers(text: &str) -> Result<Vec<Answer>> {
    let mut out = vec![];
    for (n, row) in text.lines().enumerate() {
        if row.trim().is_empty() || row.starts_with('#') {
            continue;
        }
        let c: Vec<&str> = row.split('\t').map(str::trim).collect();
        let [file, title, artist, kind] = c[..] else { bail!("answers.tsv line {}: want file, title, artist, kind", n + 1) };
        if !KINDS.contains(&kind) {
            bail!("answers.tsv line {}: kind {kind:?} isn't one of {}", n + 1, KINDS.join(", "));
        }
        out.push(Answer { file: file.into(), title: title.into(), artist: artist.into(), kind: kind.into() });
    }
    Ok(out)
}

/// `prices.tsv`: dollars per lookup by service.
pub fn prices(text: &str) -> BTreeMap<String, f64> {
    text.lines().filter_map(|r| r.split_once('\t')).filter_map(|(s, p)| Some((s.trim().to_string(), p.trim().trim_start_matches('$').parse().ok()?))).collect()
}

/// A title or artist as compared: lower case, letters and digits only, without what's in
/// brackets ("(Remastered 2011)") or after " - " or "feat.".
fn norm(s: &str) -> String {
    let mut t = s.to_lowercase();
    for cut in [" - ", " feat.", " feat ", " ft.", " featuring "] {
        if let Some(i) = t.find(cut) {
            t.truncate(i);
        }
    }
    let mut out = String::new();
    let mut depth = 0;
    for c in t.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            c if depth == 0 && c.is_alphanumeric() => out.push(c),
            _ => {}
        }
    }
    out
}

/// Whether a match is the song: the same title, and the artist named when the answer has one.
pub fn right(m: &Match, a: &Answer) -> bool {
    norm(&m.title) == norm(&a.title) && (a.artist.is_empty() || norm(&m.artist).contains(&norm(&a.artist)) || (!m.artist.is_empty() && norm(&a.artist).contains(&norm(&m.artist))))
}

/// A clip's sound, mono, and its rate.
fn decode(path: &Path) -> Result<(Vec<f32>, usize)> {
    let mut d = crate::clip::decode::open(path)?;
    let (rate, ch) = d.info().audio.context("no sound in it")?;
    let ch = ch.max(1) as usize;
    let mut out = vec![];
    while let Some(p) = d.next()? {
        if let crate::clip::decode::Packet::Audio { samples, .. } = p {
            out.extend(samples.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32));
        }
        if out.len() > rate as usize * super::MAX_SECONDS as usize {
            break;
        }
    }
    out.truncate(rate as usize * super::MAX_SECONDS as usize);
    Ok((out, rate as usize))
}

/// What one service did with the clips of one kind.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tally {
    pub clips: usize,
    pub first: usize,
    pub top3: usize,
    pub none: usize,
    pub errors: usize,
    pub ms: Vec<u128>,
}

impl Tally {
    pub fn add(&mut self, got: &Result<Vec<Match>, String>, a: &Answer, ms: u128) {
        self.clips += 1;
        self.ms.push(ms);
        match got {
            Err(_) => self.errors += 1,
            Ok(m) if m.is_empty() => self.none += 1,
            Ok(m) => {
                self.first += usize::from(right(&m[0], a));
                self.top3 += usize::from(m.iter().take(3).any(|x| right(x, a)));
            }
        }
    }

    fn median_ms(&self) -> u128 {
        let mut v = self.ms.clone();
        v.sort();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }
}

/// The summary: one row per service and kind, with the cost of the lookups made.
pub fn summary(tallies: &BTreeMap<(String, String), Tally>, prices: &BTreeMap<String, f64>) -> String {
    let mut out = String::from("service\tkind\tclips\tright first\tright in first 3\tno match\terrors\tmedian ms\tcost (USD)\n");
    for ((service, kind), t) in tallies {
        let pct = |n: usize| format!("{n} ({:.0}%)", 100.0 * n as f32 / t.clips.max(1) as f32);
        let cost = prices.get(service).map_or("no price given".to_string(), |p| format!("{:.2}", p * t.clips as f64));
        let _ = writeln!(out, "{service}\t{kind}\t{}\t{}\t{}\t{}\t{}\t{}\t{cost}", t.clips, pct(t.first), pct(t.top3), t.none, t.errors, t.median_ms());
    }
    out
}

/// Runs the bench on `folder` with the services named (all when none are).
pub fn run(folder: &str, only: &[String]) -> Result<String> {
    let dir = Path::new(folder);
    let list = answers(&std::fs::read_to_string(dir.join("answers.tsv")).context("read answers.tsv")?)?;
    let prices = std::fs::read_to_string(dir.join("prices.tsv")).map(|t| prices(&t)).unwrap_or_default();
    let all = services::all();
    let chosen: Vec<&Box<dyn Service>> = all.iter().filter(|s| only.is_empty() || only.iter().any(|o| o == s.id())).collect();
    let mut notes = String::new();
    let ready: Vec<&&Box<dyn Service>> = chosen
        .iter()
        .filter(|s| match s.ready() {
            None => true,
            Some(why) => {
                let _ = writeln!(notes, "{}: not measured, {why}", s.id());
                false
            }
        })
        .collect();
    let mut rows = String::from("file\tkind\tsent as\tpitched\tservice\tms\tresult\tright\n");
    let mut tallies: BTreeMap<(String, String), Tally> = BTreeMap::new();
    for a in &list {
        let (x, rate) = match decode(&dir.join(&a.file)) {
            Ok(d) => d,
            Err(e) => {
                let _ = writeln!(notes, "{}: couldn't read it: {e:#}", a.file);
                continue;
            }
        };
        let from = if a.kind == "playing" { Source::Computer } else { Source::Microphone };
        let pitched = melody::Melody::of(&crate::playback::own::resample(&x, rate, melody::RATE), melody::RATE).pitched();
        let Some((samples, kind)) = super::prepare(&x, rate, from) else {
            let _ = writeln!(rows, "{}\t{}\t-\t{pitched:.2}\t-\t-\ttoo quiet, not sent\t-", a.file, a.kind);
            continue;
        };
        for s in &ready {
            if !s.handles(kind) {
                let _ = writeln!(rows, "{}\t{}\t{kind:?}\t{pitched:.2}\t{}\t-\tdoesn't take this kind\t-", a.file, a.kind, s.id());
                continue;
            }
            let t = std::time::Instant::now();
            let got = s.identify(&Clip { samples: &samples, kind }).map_err(|e| format!("{e:#}"));
            let ms = t.elapsed().as_millis();
            tallies.entry((s.id().to_string(), a.kind.clone())).or_default().add(&got, a, ms);
            let (result, ok) = match &got {
                Ok(m) if m.is_empty() => ("no match".to_string(), "no"),
                Ok(m) => (super::answer(m), if right(&m[0], a) { "yes" } else { "no" }),
                Err(e) => (format!("error: {e}"), "no"),
            };
            let _ = writeln!(rows, "{}\t{}\t{kind:?}\t{pitched:.2}\t{}\t{ms}\t{}\t{ok}", a.file, a.kind, s.id(), result.replace('\t', " "));
        }
    }
    std::fs::write(dir.join("results.tsv"), rows).context("write results.tsv")?;
    Ok(format!("{}{notes}Each clip's results: {}\n", summary(&tallies, &prices), dir.join("results.tsv").display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(title: &str, artist: &str) -> Answer {
        Answer { file: "x.wav".into(), title: title.into(), artist: artist.into(), kind: "hummed".into() }
    }

    fn m(title: &str, artist: &str) -> Match {
        Match { title: title.into(), artist: artist.into(), album: None, sure: 0.5 }
    }

    #[test]
    fn reads_the_answers_and_prices() {
        let got = answers("# clips\nx.wav\tDaisy Bell\tHarry Dacre\thummed\n\ny.flac\tSong\t\tplaying\n").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].artist, "");
        assert!(answers("x.wav\tT\tA\tsnored\n").is_err());
        assert!(answers("x.wav\tT\n").is_err());
        let p = prices("acrcloud\t$0.004\nshazamkit\t0\nbad\tx\n");
        assert_eq!(p.get("acrcloud"), Some(&0.004));
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn a_match_is_right_by_title_and_artist() {
        assert!(right(&m("Bohemian Rhapsody (Remastered 2011)", "Queen"), &a("Bohemian Rhapsody", "Queen")));
        assert!(right(&m("Under Pressure - 2011 Remaster", "Queen, David Bowie"), &a("under pressure", "David Bowie")));
        assert!(right(&m("Daisy Bell", "Anyone"), &a("Daisy Bell", "")));
        assert!(!right(&m("Daisy Bell", "Other"), &a("Daisy Bell", "Harry Dacre")));
        assert!(!right(&m("Other Song", "Queen"), &a("Bohemian Rhapsody", "Queen")));
    }

    #[test]
    fn tallies_and_costs() {
        let ans = a("Daisy Bell", "Harry Dacre");
        let mut t = Tally::default();
        t.add(&Ok(vec![m("Daisy Bell", "Harry Dacre")]), &ans, 300);
        t.add(&Ok(vec![m("Other", "X"), m("Daisy Bell", "Harry Dacre")]), &ans, 500);
        t.add(&Ok(vec![]), &ans, 100);
        t.add(&Err("down".into()), &ans, 50);
        assert_eq!((t.clips, t.first, t.top3, t.none, t.errors, t.median_ms()), (4, 1, 2, 1, 1, 300));
        let mut all = BTreeMap::new();
        all.insert(("acrcloud".to_string(), "hummed".to_string()), t);
        let s = summary(&all, &prices("acrcloud\t0.01\n"));
        assert!(s.contains("acrcloud\thummed\t4\t1 (25%)\t2 (50%)\t1\t1\t300\t0.04"), "{s}");
        assert!(summary(&all, &BTreeMap::new()).contains("no price given"));
    }

    /// With no service set up, the bench sends nothing and says why; the clips are still read and
    /// their tune worked out.
    #[test]
    fn sends_nothing_without_a_service() {
        let dir = std::env::temp_dir().join(format!("panoram-song-bench-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hum = melody::tests::tune(&[(196.0, 1.0), (220.0, 1.0)], 5);
        std::fs::write(dir.join("hum.wav"), crate::wav::mono16(melody::RATE as u32, &hum)).unwrap();
        std::fs::write(dir.join("answers.tsv"), "hum.wav\tDaisy Bell\tHarry Dacre\thummed\n").unwrap();
        let out = run(dir.to_str().unwrap(), &["shazamkit".to_string()]).unwrap();
        assert!(out.contains("shazamkit: not measured"), "{out}");
        let rows = std::fs::read_to_string(dir.join("results.tsv")).unwrap();
        assert_eq!(rows.lines().count(), 1, "nothing was sent: {rows}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

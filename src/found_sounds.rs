//! Sounds found online, played in Pano's own player ("play a fart sound", then "more gassy",
//! "shorter", "a bigger one"). Panoram's side of Sound Search (connectors/sounds.rs): the
//! connector only finds and returns data; this file decides what to play, fetches it, checks it
//! and plays it in the bar with its credit (owner, Dec 23, 2026: Panoram decides the actions a
//! connector leads to, never the connector).
//!
//! **One model decides.** The main model reads what the person means ("more gassy" after a fart is
//! a wetter, longer, more sputtering one) and asks for that: the sound's name, qualities it should
//! and shouldn't have, and a length. It gets the last sound played as data with each request
//! ([`note`]), so "shorter" means shorter than that one. Nothing here reads the person's words.
//!
//! **Never the same one twice.** Sounds already played in this conversation are left out of new
//! choices, until it's been quiet for [`crate::conversation::QUIET_GAP`]. Asked for by its id, the
//! last one plays again ("play it again").
//!
//! **Fetching safely.** Only https, only from the sources' own hosts (`sounds::HOSTS`), no
//! redirects, at most `sounds::MAX_BYTES`; the type is checked from the answer and then from the
//! file's first bytes (MP3, FLAC, Ogg or WAV), and the file is opened only by Panoram's own decoder
//! (clip/decode.rs) to check its length before it plays: [`MAX_SECONDS`] unless the person asked
//! for longer. The file is kept in Sound Search's own folder, made the first time a sound is
//! found and listed in the installed items while it's there, at most [`CAP`] in all and a day at
//! most; removing it from the installed items deletes the folder ([`clear`]).
//!
//! **Part of Panoram.** Sound Search needs no account, so it's always on (connectors
//! `ALWAYS_ON`): nothing asks to connect it or to agree to anything (owner, Dec 23, 2026), since
//! Panoram's own Terms cover it.

use crate::connectors::sounds::{self, Found, Wish};
use crate::connectors::Out;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The core tool that plays a found sound.
pub const PLAY_TOOL: &str = "play_sound";
/// Sound Search's own tool (through connector_call): finds sounds and returns them as data.
pub const FIND_TOOL: &str = "find_sounds";
/// Until the open model's description is approved (projord-ai `training/describe`), a tool goes
/// with this mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";
/// A sound longer than this isn't played unless the person asked for a longer one.
pub const MAX_SECONDS: f32 = 60.0;
/// Asked for longer, still no longer than this.
const LONGEST: f32 = 600.0;
/// Sound Search's folder is kept below this.
pub const CAP: u64 = 50 * 1024 * 1024;
/// Results returned to the model at once.
const SHOWN: usize = 8;

struct Session {
    /// The last results, best first, and the sound's name they're for.
    found: Vec<Found>,
    /// Played this conversation, latest last.
    played: Vec<Found>,
    /// What the latest one was asked as.
    asked: String,
    at: Instant,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Session) -> T) -> T {
    let mut s = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if s.as_ref().is_some_and(|s| s.at.elapsed() >= crate::conversation::QUIET_GAP) {
        *s = None;
    }
    let s = s.get_or_insert_with(|| Session { found: vec![], played: vec![], asked: String::new(), at: Instant::now() });
    f(s)
}

/// Forgets what was found and played.
pub fn forget() {
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The inputs both tools take.
pub fn schema() -> Value {
    let words = json!({ "type": "array", "items": { "type": "string" } });
    json!({ "type": "object", "properties": {
        "sound": { "type": "string" },
        "want": words,
        "avoid": words,
        "min_seconds": { "type": "number", "minimum": 0 },
        "max_seconds": { "type": "number", "minimum": 0 }
    }, "required": ["sound"] })
}

/// [`PLAY_TOOL`]'s inputs: the same, or the id of a sound found or played.
pub fn play_schema() -> Value {
    let mut s = schema();
    s["properties"]["id"] = json!({ "type": "string" });
    s["required"] = json!([]);
    s
}

fn wish_of(args: &Value) -> Wish {
    let list = |k: &str| -> Vec<String> {
        args[k].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).take(12).collect()).unwrap_or_default()
    };
    let secs = |k: &str| args[k].as_f64().map(|v| v as f32).filter(|v| v.is_finite() && *v > 0.0);
    Wish { want: list("want"), avoid: list("avoid"), min_seconds: secs("min_seconds"), max_seconds: secs("max_seconds") }
}

/// What was asked, in a few words, for the note.
fn asked_of(sound: &str, w: &Wish) -> String {
    let mut s = sounds::words(sound);
    if !w.want.is_empty() {
        s.push_str(&format!("; want: {}", w.want.join(", ")));
    }
    if !w.avoid.is_empty() {
        s.push_str(&format!("; avoid: {}", w.avoid.join(", ")));
    }
    match (w.min_seconds, w.max_seconds) {
        (Some(a), Some(b)) => s.push_str(&format!("; {a}-{b} s")),
        (Some(a), None) => s.push_str(&format!("; at least {a} s")),
        (None, Some(b)) => s.push_str(&format!("; at most {b} s")),
        _ => {}
    }
    s
}

/// The longest it may play: [`MAX_SECONDS`], or longer when that was asked for.
fn limit(w: &Wish) -> f32 {
    w.max_seconds.unwrap_or(0.0).max(w.min_seconds.unwrap_or(0.0)).clamp(MAX_SECONDS, LONGEST)
}

/// Searches and ranks, leaving out what already played, and keeps the results.
fn find(args: &Value) -> Result<(Vec<Found>, Wish, String)> {
    let sound = args["sound"].as_str().unwrap_or("").trim().to_string();
    let wish = wish_of(args);
    let all = sounds::search(&sound)?;
    let max = limit(&wish);
    let played: Vec<String> = with(|s| s.played.iter().map(|p| p.id.clone()).collect());
    let ranked: Vec<Found> = sounds::rank(all, &wish).into_iter().map(|(_, f)| f).filter(|f| !played.contains(&f.id) && (f.seconds == 0.0 || f.seconds <= max)).collect();
    let asked = asked_of(&sound, &wish);
    with(|s| {
        s.found = ranked.clone();
        s.at = Instant::now();
    });
    Ok((ranked, wish, asked))
}

fn line(f: &Found) -> String {
    let tags: Vec<&str> = f.tags.iter().take(10).map(String::as_str).collect();
    format!("- id {} | \u{201c}{}\u{201d} | {:.1} s | tags: {} | {}", f.id, f.title, f.seconds, tags.join(", "), f.credit())
}

/// Sound Search's tool, run by Panoram (connectors `MADE`): the results, as data.
pub fn call(tool: &str, args: &Value, _: &crate::ui_state::UiHandle, _: &crate::voice::Speak) -> Result<Out> {
    if tool != FIND_TOOL {
        bail!("Sound Search has no tool called {tool}");
    }
    let (found, _, asked) = find(args)?;
    let text = if found.is_empty() {
        format!("No sound found for \u{201c}{asked}\u{201d} that's free to use and not already played.")
    } else {
        let list: Vec<String> = found.iter().take(SHOWN).map(line).collect();
        format!("Sounds for \u{201c}{asked}\u{201d}, best fit first:\n{}", list.join("\n"))
    };
    Ok(Out { text, is_error: false })
}

/// Sound Search's tools for the model (always on).
pub fn tools() -> Vec<crate::connectors::mcp::Tool> {
    vec![crate::connectors::mcp::Tool {
        name: FIND_TOOL.into(),
        description: crate::descriptions::get(FIND_TOOL).unwrap_or_else(|| UNWRITTEN.into()),
        schema: schema(),
        read_only: Some(true),
        destructive: Some(false),
    }]
}

/// Removed from the installed items: stops a sound it found and deletes everything it kept.
/// Sound Search still works, and makes its folder again the next time it finds a sound.
pub fn clear() {
    let playing_ours = crate::clip::state().is_some_and(|c| c.by.ends_with("via Openverse"));
    if playing_ours {
        crate::clip::stop();
    }
    forget();
    sounds::forget_all();
}

/// The core tool: plays the sound with this id, or the best fit for what's asked that hasn't
/// played yet. Returns what happened, as data for the model.
pub fn play(args: &Value) -> Result<String> {
    let id = args["id"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let (pick, wish, asked) = match id {
        Some(id) => {
            let (pick, asked) = with(|s| {
                let pick = s.found.iter().chain(s.played.iter().rev()).find(|f| f.id == id).cloned();
                (pick, s.asked.clone())
            });
            let pick = pick.ok_or_else(|| anyhow!("no sound with the id {id} was found in this conversation"))?;
            (pick, wish_of(args), asked)
        }
        None => {
            let (found, wish, asked) = find(args)?;
            let pick = found.into_iter().next().ok_or_else(|| anyhow!("no sound found for \u{201c}{asked}\u{201d} that's free to use and not already played"))?;
            (pick, wish, asked)
        }
    };
    let path = fetch(&pick)?;
    if let Err(e) = check(&path, limit(&wish)) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    crate::clip::play(crate::clip::Clip { data: crate::clip::Data::File(path), title: pick.title.clone(), by: pick.credit() }).map_err(|e| anyhow!(e))?;
    crate::logs::append("sounds", &format!("played {} ({})", pick.id, pick.source));
    let said = line(&pick);
    with(|s| {
        s.played.retain(|p| p.id != pick.id);
        s.played.push(pick);
        s.found.retain(|f| !s.played.iter().any(|p| p.id == f.id));
        s.asked = asked;
        s.at = Instant::now();
    });
    Ok(format!("Playing in Panoram's player, with its credit shown:\n{said}"))
}

/// The last sound played, as data for the main model with each request, so "shorter" or "more
/// gassy" is read against it. Empty when none has played this conversation.
pub fn note() -> String {
    let Some((last, asked, earlier)) = with(|s| s.played.last().cloned().map(|l| (l, s.asked.clone(), s.played.len() - 1))) else { return String::new() };
    let tags: Vec<&str> = last.tags.iter().take(10).map(String::as_str).collect();
    format!(
        "<last_sound id=\"{}\" title=\"{}\" seconds=\"{:.1}\" tags=\"{}\" asked=\"{}\" played_before_it=\"{earlier}\"/>\n",
        last.id,
        last.title.replace('"', "'"),
        last.seconds,
        tags.join(", ").replace('"', "'"),
        asked.replace('"', "'")
    )
}

/// Downloads a found sound into Sound Search's folder, safely.
fn fetch(f: &Found) -> Result<std::path::PathBuf> {
    if !sounds::allowed(&f.url) {
        bail!("that sound's address isn't one Panoram fetches from");
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("Panoram/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut res = agent.get(&f.url).call().map_err(|_| anyhow!("the sound couldn't be downloaded"))?;
    if res.status().as_u16() != 200 {
        bail!("the sound's address answered {}", res.status().as_u16());
    }
    let mime = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !type_ok(&mime) {
        bail!("the address sent something that isn't a sound ({mime})");
    }
    if let Some(len) = res.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok()) {
        if len > sounds::MAX_BYTES {
            bail!("that sound's file is too big");
        }
    }
    let bytes = res.body_mut().with_config().limit(sounds::MAX_BYTES + 1).read_to_vec().map_err(|_| anyhow!("that sound's file is too big, or its download broke off"))?;
    let ext = match crate::clip::decode::sniff(&bytes[..bytes.len().min(16)]) {
        crate::clip::decode::Kind::Mp3 => "mp3",
        crate::clip::decode::Kind::Flac => "flac",
        crate::clip::decode::Kind::Ogg => "ogg",
        crate::clip::decode::Kind::Wav => "wav",
        _ => bail!("the file isn't a kind of sound Panoram plays"),
    };
    sounds::tidy(CAP.saturating_sub(bytes.len() as u64));
    let name: String = f.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    if name.is_empty() {
        bail!("that sound has no id");
    }
    let path = sounds::dir()?.join("clips").join(format!("{name}.{ext}"));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, &bytes)?;
    Ok(path)
}

/// A sound's answer type: audio, or Ogg, or a plain download (the file's bytes are checked next).
fn type_ok(mime: &str) -> bool {
    let m = mime.split(';').next().unwrap_or("").trim();
    m.starts_with("audio/") || m == "application/ogg" || m == "application/octet-stream" || m.is_empty()
}

/// Opens it with Panoram's own decoder: it must hold sound and be no longer than `max` seconds.
fn check(path: &std::path::Path, max: f32) -> Result<()> {
    let dec = crate::clip::decode::open(path).map_err(|_| anyhow!("Panoram can't read that sound's file"))?;
    let info = dec.info();
    if info.audio.is_none() {
        bail!("that file has no sound");
    }
    if info.duration as f32 > max + 1.0 {
        bail!("that sound is {:.0} seconds long, longer than {max:.0}", info.duration);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asking for a sound never asks to connect anything (owner, Dec 23, 2026): "Can you play a
    /// fart sound?", then "Play a fart noise", with Sound Search never used before.
    #[test]
    fn playing_never_asks_to_connect() {
        let e = play(&json!({ "sound": " " })).unwrap_err().to_string();
        assert_eq!(e, "say which sound to look for");
        assert!(crate::connectors::request_note_with("Play a fart noise", &[]).split("\nNot connected").next().unwrap().contains(FIND_TOOL));
    }

    #[test]
    fn longer_only_when_asked() {
        assert_eq!(limit(&Wish::default()), MAX_SECONDS);
        assert_eq!(limit(&Wish { max_seconds: Some(5.0), ..Default::default() }), MAX_SECONDS);
        assert_eq!(limit(&Wish { min_seconds: Some(120.0), ..Default::default() }), 120.0);
        assert_eq!(limit(&Wish { max_seconds: Some(5000.0), ..Default::default() }), LONGEST);
    }

    #[test]
    fn reads_the_models_wish() {
        let w = wish_of(&json!({ "sound": "fart", "want": ["wet", " ", "sputtering"], "avoid": ["echo"], "max_seconds": 3, "min_seconds": -1 }));
        assert_eq!(w, Wish { want: vec!["wet".into(), "sputtering".into()], avoid: vec!["echo".into()], min_seconds: None, max_seconds: Some(3.0) });
        assert_eq!(asked_of("Fart", &w), "fart; want: wet, sputtering; avoid: echo; at most 3 s");
    }

    #[test]
    fn only_sound_types() {
        for ok in ["audio/mpeg", "audio/ogg; codecs=vorbis", "application/ogg", "application/octet-stream", ""] {
            assert!(type_ok(ok), "{ok}");
        }
        for no in ["text/html", "application/x-msdownload", "image/png", "video/mp4"] {
            assert!(!type_ok(no), "{no}");
        }
    }

    #[test]
    fn the_last_sound_goes_with_the_request() {
        forget();
        assert_eq!(note(), "");
        let f = Found {
            id: "4d773b7f".into(),
            title: "Fart \"01\"".into(),
            tags: vec!["fart".into(), "gas".into()],
            seconds: 1.977,
            url: String::new(),
            bytes: 0,
            filetype: "mp3".into(),
            licence: "cc0".into(),
            licence_version: "1.0".into(),
            licence_url: String::new(),
            creator: "Ezcah".into(),
            source: "wikimedia_audio".into(),
            page: String::new(),
        };
        with(|s| {
            s.played.push(f);
            s.asked = "fart".into();
        });
        assert_eq!(note(), "<last_sound id=\"4d773b7f\" title=\"Fart '01'\" seconds=\"2.0\" tags=\"fart, gas\" asked=\"fart\" played_before_it=\"0\"/>\n");
        forget();
    }

    /// A real search and download (network, through Projord's Sound Search server once it's deployed):
    /// `cargo test --profile quick found_sounds -- --ignored`.
    #[test]
    #[ignore]
    fn finds_and_fetches_a_real_sound() {
        let found = sounds::search("fart").unwrap();
        assert!(!found.is_empty());
        let wish = Wish { want: vec!["wet".into()], max_seconds: Some(5.0), ..Default::default() };
        let best = sounds::rank(found, &wish).remove(0).1;
        let path = fetch(&best).unwrap();
        check(&path, MAX_SECONDS).unwrap();
        eprintln!("{} -> {}", line(&best), path.display());
    }
}

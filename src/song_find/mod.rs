//! "What song is this?" (plan part AB): the main model's `song_find` tool finds a song from what
//! the computer plays, or from the person singing, humming or whistling it into the microphone.
//!
//! The main model calls it (one model decides): where to listen and for how long. The sound comes
//! from the listening window (listen.rs); the tune in it is worked out on this computer
//! (melody.rs), so silence never costs a lookup and a tune goes to the service as a tune; then one
//! recognition service identifies it (services.rs), through Projord, which holds the service's
//! key and counts the lookup. The tool is offered only while a service is on ([`available`]).
//!
//! `Panoram --song-bench <folder>` (bench.rs) measures the candidate services on the owner's own
//! clips, for choosing one.

pub mod bench;
pub mod listen;
pub mod melody;
pub mod services;

use serde_json::Value;

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "song_find";
pub const UNWRITTEN: &str = "(description not written yet)";

/// How long the window may be, in seconds: the default, and the shortest and longest asked for.
const SECONDS: f32 = 8.0;
const MIN_SECONDS: f32 = 3.0;
pub(crate) const MAX_SECONDS: f32 = 15.0;

/// What the sound is, for the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A recording: matched by its audio fingerprint.
    Recording,
    /// A tune someone sings, hums or whistles: matched by its melody.
    Tune,
}

/// Where the window listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// What this computer plays.
    Computer,
    /// The microphone.
    Microphone,
}

pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "from": { "type": "string", "enum": ["computer", "microphone"] },
            "seconds": { "type": "number" }
        },
        "required": ["from"]
    })
}

/// Whether a recognition service is on: only then is the tool offered (brain.rs `offered_tools`).
pub fn available() -> bool {
    services::for_panoram().iter().any(|s| s.ready().is_none())
}

/// The call's arguments: where, and how long (within [`MIN_SECONDS`] and [`MAX_SECONDS`]).
pub fn args(input: &Value) -> Result<(Source, f32), String> {
    let from = match input["from"].as_str() {
        Some("computer") => Source::Computer,
        Some("microphone") => Source::Microphone,
        _ => return Err("song_find: `from` must be \"computer\" or \"microphone\"".into()),
    };
    let secs = input["seconds"].as_f64().map_or(SECONDS, |s| s as f32).clamp(MIN_SECONDS, MAX_SECONDS);
    Ok((from, secs))
}

/// The sound, at 16 kHz, and what it is: what the computer played is a recording; the
/// microphone's is a tune when it holds one clear pitch most of the time (melody.rs). None when
/// too little was heard for a lookup.
pub fn prepare(x: &[f32], rate: usize, from: Source) -> Option<(Vec<f32>, Kind)> {
    let x16 = if rate == melody::RATE { x.to_vec() } else { crate::playback::own::resample(x, rate, melody::RATE) };
    let m = melody::Melody::of(&x16, melody::RATE);
    if !m.enough() {
        return None;
    }
    let kind = if from == Source::Microphone && m.is_tune() { Kind::Tune } else { Kind::Recording };
    Some((x16, kind))
}

/// What the main model gets back: the best match with how sure the service is, and any others.
pub fn answer(matches: &[services::Match]) -> String {
    let Some(best) = matches.first() else {
        return "No song matched.".to_string();
    };
    let one = |m: &services::Match| {
        let album = m.album.as_deref().map(|a| format!(", album \"{a}\"")).unwrap_or_default();
        format!("\"{}\" by {}{album} ({:.0}% sure)", m.title, if m.artist.is_empty() { "an unknown artist" } else { &m.artist }, m.sure * 100.0)
    };
    let mut out = format!("Best match: {}.", one(best));
    let others: Vec<String> = matches.iter().skip(1).take(2).map(one).collect();
    if !others.is_empty() {
        out.push_str(&format!(" Also possible: {}.", others.join("; ")));
    }
    out
}

/// Carries out the call: listens, works out the tune, asks the first service that's on and
/// handles the sound. `listening` runs before a microphone window opens (the caption).
pub fn call(input: &Value, listening: &dyn Fn()) -> Result<String, String> {
    let (from, secs) = args(input)?;
    let services: Vec<Box<dyn services::Service>> = services::for_panoram().into_iter().filter(|s| s.ready().is_none()).collect();
    if services.is_empty() {
        return Err("song_find: no song recognition service is on yet".into());
    }
    let (x, rate) = match from {
        Source::Computer => listen::computer(secs).ok_or("song_find: Panoram can't record what this computer plays on this system")?,
        Source::Microphone => {
            listening();
            (listen::microphone(secs), crate::aec::OUT_RATE)
        }
    };
    let Some((samples, kind)) = prepare(&x, rate, from) else {
        return Ok(match from {
            Source::Computer => "Nothing was playing on this computer.",
            Source::Microphone => "Nothing was heard in the microphone.",
        }
        .to_string());
    };
    let service = services.iter().find(|s| s.handles(kind)).ok_or("song_find: no service that's on identifies this kind of sound")?;
    let t = std::time::Instant::now();
    let found = service.identify(&services::Clip { samples: &samples, kind }).map_err(|e| format!("{e:#}"))?;
    crate::logs::append("song", &format!("{} lookup ({kind:?}, {:.1} s) in {} ms: {} matches", service.id(), samples.len() as f32 / melody::RATE as f32, t.elapsed().as_millis(), found.len()));
    Ok(answer(&found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_where_and_how_long() {
        assert_eq!(args(&json!({"from": "computer"})).unwrap(), (Source::Computer, SECONDS));
        assert_eq!(args(&json!({"from": "microphone", "seconds": 60})).unwrap(), (Source::Microphone, MAX_SECONDS));
        assert_eq!(args(&json!({"from": "microphone", "seconds": 1})).unwrap().1, MIN_SECONDS);
        assert!(args(&json!({"from": "radio"})).is_err());
        assert!(args(&json!({})).is_err());
    }

    #[test]
    fn a_hum_goes_as_a_tune_and_the_computers_sound_as_a_recording() {
        let hum = melody::tests::tune(&[(196.0, 1.0), (220.0, 1.0), (246.9, 1.0)], 5);
        let up = crate::playback::own::resample(&hum, melody::RATE, 48_000);
        let (x, kind) = prepare(&up, 48_000, Source::Microphone).unwrap();
        assert_eq!(kind, Kind::Tune);
        assert!((x.len() as i64 - hum.len() as i64).abs() < 10);
        assert_eq!(prepare(&up, 48_000, Source::Computer).unwrap().1, Kind::Recording);
        // Silence: no lookup.
        assert!(prepare(&vec![0.0; 48_000 * 4], 48_000, Source::Microphone).is_none());
    }

    #[test]
    fn the_answer_names_the_song_and_how_sure() {
        let m = |t: &str, a: &str, s: f32| services::Match { title: t.into(), artist: a.into(), album: None, sure: s };
        assert_eq!(answer(&[]), "No song matched.");
        assert_eq!(answer(&[m("Daisy Bell", "Harry Dacre", 0.9)]), "Best match: \"Daisy Bell\" by Harry Dacre (90% sure).");
        let a = answer(&[m("A", "X", 0.8), m("B", "", 0.3), m("C", "Z", 0.2), m("D", "W", 0.1)]);
        assert!(a.contains("Also possible: \"B\" by an unknown artist (30% sure); \"C\" by Z (20% sure).") && !a.contains("\"D\""), "{a}");
    }

    #[test]
    fn off_until_a_service_is_on() {
        assert_eq!(available(), services::PROJORD_LIVE);
        if !available() {
            assert!(call(&json!({"from": "computer"}), &|| {}).is_err());
        }
    }
}

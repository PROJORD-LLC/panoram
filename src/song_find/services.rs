//! The recognition services a lookup can go to, behind one interface ([`Service`]). Which one
//! Panoram uses is the owner's choice, made by measuring each on the owner's own clips
//! (bench.rs); none is used until it's switched on:
//!
//! - **Projord** (`/api/song/find` on the Projord account): the only one Panoram itself uses. The
//!   service's key stays on Projord's server, which charges the lookup to the person's usage.
//!   Off until that endpoint is live ([`PROJORD_LIVE`]).
//! - **ACRCloud** (music fingerprints, and query by humming): for the bench, called straight from
//!   this computer with a trial key in `ACRCLOUD_SONGS_KEY` and `ACRCLOUD_SONGS_SECRET`, and the
//!   project's host (`ACRCLOUD_SONGS_HOST`, not a secret). Off without them.
//! - **ShazamKit** (Apple): a framework inside Apple's systems with no web API, so it can only run
//!   in a build for macOS that links it; not in this build ([`ShazamKit::ready`] says so).

use super::Kind;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Whether Projord's server offers `/api/song/find`: turned on in the release that follows the
/// server's.
pub const PROJORD_LIVE: bool = false;

/// How long a lookup may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A few seconds of sound to identify, at 16 kHz mono.
pub struct Clip<'a> {
    pub samples: &'a [f32],
    pub kind: Kind,
}

/// A song a service matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    /// How sure the service is, 0 to 1.
    pub sure: f32,
}

pub trait Service: Send + Sync {
    /// Its id, as the bench and the logs name it.
    fn id(&self) -> &'static str;
    /// Why it can't be used now, or None when it can.
    fn ready(&self) -> Option<String>;
    /// Whether it can identify this kind of sound.
    fn handles(&self, kind: Kind) -> bool;
    /// The song, best match first; empty when nothing matched.
    fn identify(&self, clip: &Clip) -> Result<Vec<Match>>;
}

/// Every service, in the order they're tried.
pub fn all() -> Vec<Box<dyn Service>> {
    vec![Box::new(Projord), Box::new(AcrCloud::from_env()), Box::new(ShazamKit)]
}

/// The services Panoram itself looks songs up with: only through Projord, never with a key on
/// this computer.
pub fn for_panoram() -> Vec<Box<dyn Service>> {
    vec![Box::new(Projord)]
}

/// The clip as a 16-bit WAV, the form every service takes.
pub fn wav(clip: &Clip) -> Vec<u8> {
    crate::wav::mono16(super::melody::RATE as u32, clip.samples)
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Recording => "recording",
        Kind::Tune => "tune",
    }
}

/// Through the person's Projord account, which holds the service's key and counts the lookup.
pub struct Projord;

impl Service for Projord {
    fn id(&self) -> &'static str {
        "projord"
    }

    fn ready(&self) -> Option<String> {
        (!PROJORD_LIVE).then(|| "Projord's song lookup isn't live yet".to_string())
    }

    fn handles(&self, _: Kind) -> bool {
        true
    }

    fn identify(&self, clip: &Clip) -> Result<Vec<Match>> {
        use base64::Engine as _;
        crate::agreement::require()?;
        let body = json!({ "kind": kind_name(clip.kind), "wav": base64::engine::general_purpose::STANDARD.encode(wav(clip)) });
        let answer = crate::account::api(crate::account::Method::Post, "/api/song/find", Some(&body))
            .timeout(TIMEOUT)
            .unreachable(|e| anyhow!("Projord's song lookup didn't answer: {e}"))
            .reply()?
            .ok_or_else(|| anyhow!("You're no longer signed in to your Projord account. Sign in again to find songs."))?;
        if answer.status == 403 && crate::account::note_agreement_body(&answer.text) {
            return Err(crate::account::NeedsAgreement.into());
        }
        match answer.status {
            200..=299 => {
                let v: Value = serde_json::from_str(&answer.text).map_err(|e| anyhow!("Projord's song lookup sent back bad JSON: {e}"))?;
                Ok(v["matches"].as_array().map(|a| a.iter().filter_map(projord_match).collect()).unwrap_or_default())
            }
            429 => match crate::projord::out_of_usage(&answer.text) {
                Some(out) => Err(out.into()),
                None => bail!("Projord's song lookup is busy (HTTP 429)"),
            },
            s => bail!("Projord's song lookup failed (HTTP {s})"),
        }
    }
}

/// One match in Projord's answer: {"title", "artist", "album"?, "sure"}.
fn projord_match(v: &Value) -> Option<Match> {
    Some(Match {
        title: v["title"].as_str()?.to_string(),
        artist: v["artist"].as_str().unwrap_or_default().to_string(),
        album: v["album"].as_str().map(str::to_string),
        sure: v["sure"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32,
    })
}

/// ACRCloud's identify API (docs.acrcloud.com, "Identification API"): a signed form post of the
/// clip. One project can hold both its music and its humming buckets.
pub struct AcrCloud {
    host: Option<String>,
    key: Option<String>,
    secret: Option<String>,
}

impl AcrCloud {
    pub fn from_env() -> AcrCloud {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        AcrCloud { host: get("ACRCLOUD_SONGS_HOST"), key: get("ACRCLOUD_SONGS_KEY"), secret: get("ACRCLOUD_SONGS_SECRET") }
    }
}

/// The signature ACRCloud asks for: base64 of HMAC-SHA1, keyed with the secret, over
/// "POST\n/v1/identify\n{key}\naudio\n1\n{timestamp}".
pub fn acr_signature(key: &str, secret: &str, timestamp: u64) -> String {
    use base64::Engine as _;
    use hmac::Mac as _;
    let text = format!("POST\n/v1/identify\n{key}\naudio\n1\n{timestamp}");
    let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(secret.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(text.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// A multipart form body with text fields and one file, and its boundary.
fn form(fields: &[(&str, String)], file: (&str, &str, &[u8])) -> (String, Vec<u8>) {
    let boundary = format!("panoram{:016x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64));
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let (name, filename, bytes) = file;
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

/// ACRCloud's answer: the music matches, or the humming ones, best first. Status code 1001 is
/// "no result".
pub fn acr_matches(v: &Value) -> Result<Vec<Match>> {
    match v["status"]["code"].as_i64() {
        Some(0) => {}
        Some(1001) => return Ok(vec![]),
        Some(c) => bail!("ACRCloud: {} (code {c})", v["status"]["msg"].as_str().unwrap_or("error")),
        None => bail!("ACRCloud sent back no status"),
    }
    let mut out = vec![];
    for list in ["music", "humming"] {
        for m in v["metadata"][list].as_array().into_iter().flatten() {
            let Some(title) = m["title"].as_str() else { continue };
            let artist = m["artists"].as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            // "score" is 0 to 100 for music, 0 to 1 for humming.
            let score = m["score"].as_f64().unwrap_or(0.0);
            let sure = if score > 1.0 { score / 100.0 } else { score };
            out.push(Match { title: title.to_string(), artist, album: m["album"]["name"].as_str().map(str::to_string), sure: sure.clamp(0.0, 1.0) as f32 });
        }
    }
    out.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    Ok(out)
}

impl Service for AcrCloud {
    fn id(&self) -> &'static str {
        "acrcloud"
    }

    fn ready(&self) -> Option<String> {
        (self.host.is_none() || self.key.is_none() || self.secret.is_none()).then(|| "no ACRCLOUD_SONGS_HOST, ACRCLOUD_SONGS_KEY and ACRCLOUD_SONGS_SECRET".to_string())
    }

    fn handles(&self, _: Kind) -> bool {
        true
    }

    fn identify(&self, clip: &Clip) -> Result<Vec<Match>> {
        let (Some(host), Some(key), Some(secret)) = (&self.host, &self.key, &self.secret) else { bail!("ACRCloud isn't set up") };
        let audio = wav(clip);
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let fields = [
            ("access_key", key.clone()),
            ("sample_bytes", audio.len().to_string()),
            ("timestamp", timestamp.to_string()),
            ("signature", acr_signature(key, secret, timestamp)),
            ("data_type", "audio".to_string()),
            ("signature_version", "1".to_string()),
        ];
        let (boundary, body) = form(&fields, ("sample", "clip.wav", &audio));
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).http_status_as_error(false).build().into();
        let mut res = agent
            .post(&format!("https://{host}/v1/identify"))
            .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..])
            .map_err(|e| anyhow!("ACRCloud didn't answer: {e}"))?;
        let text = res.body_mut().read_to_string().map_err(|e| anyhow!("ACRCloud's answer: {e}"))?;
        acr_matches(&serde_json::from_str(&text).map_err(|e| anyhow!("ACRCloud sent back bad JSON: {e}"))?)
    }
}

/// Apple's ShazamKit: only inside a macOS build that links the framework.
pub struct ShazamKit;

impl Service for ShazamKit {
    fn id(&self) -> &'static str {
        "shazamkit"
    }

    fn ready(&self) -> Option<String> {
        Some("ShazamKit runs only in a macOS build linked with Apple's framework, which this build isn't".to_string())
    }

    fn handles(&self, kind: Kind) -> bool {
        // ShazamKit matches recordings, not tunes someone hums or whistles.
        kind == Kind::Recording
    }

    fn identify(&self, _: &Clip) -> Result<Vec<Match>> {
        bail!("ShazamKit isn't in this build")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acrcloud_signature_is_hmac_sha1_of_the_string_to_sign() {
        // RFC 2202's HMAC-SHA1 test 2 ("Jefe", "what do ya want for nothing?") checks the primitive;
        // the string to sign is fixed by ACRCloud's docs.
        use hmac::Mac as _;
        let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(b"Jefe").unwrap();
        mac.update(b"what do ya want for nothing?");
        let hex: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
        let a = acr_signature("key", "secret", 1_700_000_000);
        assert_eq!(a, acr_signature("key", "secret", 1_700_000_000));
        assert_ne!(a, acr_signature("key", "secret", 1_700_000_001));
        assert_eq!(a.len(), 28, "base64 of 20 bytes");
    }

    #[test]
    fn reads_acrclouds_answers() {
        let music = json!({"status": {"code": 0, "msg": "Success"}, "metadata": {"music": [
            {"title": "Daisy Bell", "artists": [{"name": "Harry Dacre"}], "album": {"name": "Old Songs"}, "score": 92},
            {"title": "Other", "artists": [{"name": "A"}, {"name": "B"}], "score": 40}
        ]}});
        let got = acr_matches(&music).unwrap();
        assert_eq!(got[0], Match { title: "Daisy Bell".into(), artist: "Harry Dacre".into(), album: Some("Old Songs".into()), sure: 0.92 });
        assert_eq!(got[1].artist, "A, B");
        let hum = json!({"status": {"code": 0}, "metadata": {"humming": [{"title": "Tune", "artists": [{"name": "C"}], "score": 0.71}]}});
        assert!((acr_matches(&hum).unwrap()[0].sure - 0.71).abs() < 1e-6);
        assert!(acr_matches(&json!({"status": {"code": 1001, "msg": "No result"}})).unwrap().is_empty());
        assert!(acr_matches(&json!({"status": {"code": 3001, "msg": "Missing/Invalid Access Key"}})).is_err());
    }

    #[test]
    fn nothing_is_used_until_switched_on() {
        assert!(Projord.ready().is_some() || PROJORD_LIVE);
        assert!(AcrCloud { host: None, key: Some("k".into()), secret: Some("s".into()) }.ready().is_some());
        assert!(ShazamKit.ready().is_some());
        // Panoram itself only ever goes through Projord.
        assert_eq!(for_panoram().iter().map(|s| s.id()).collect::<Vec<_>>(), vec!["projord"]);
    }

    #[test]
    fn the_form_holds_the_fields_and_the_file() {
        let (b, body) = form(&[("a", "1".into())], ("sample", "clip.wav", b"RIFF"));
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{b}\r\n")) && text.ends_with(&format!("--{b}--\r\n")));
        assert!(text.contains("name=\"a\"\r\n\r\n1\r\n") && text.contains("filename=\"clip.wav\"") && text.contains("RIFF"));
    }

    #[test]
    fn reads_projords_answer() {
        let m = projord_match(&json!({"title": "T", "artist": "A", "sure": 1.4})).unwrap();
        assert_eq!((m.title.as_str(), m.sure, m.album), ("T", 1.0, None));
        assert!(projord_match(&json!({"artist": "A"})).is_none());
    }
}

//! What's playing on this computer, and Pano's one audio player in the bar (plan part O, "Media in
//! the bar").
//!
//! Any app that plays sound tells the system what it's playing (Windows' media controls, MPRIS on
//! Linux; on a Mac, Music and Spotify answer through their own scripting). Panoram reads that:
//! the title, who it's by, the cover, how far in it is. So "pause", "skip" and "what's playing?"
//! work for Spotify, a browser, a music app or a video player alike, with no account to connect.
//!
//! The player shows in the bar whenever something with a start and an end starts playing (a song,
//! a video, a file: the app says how long it is), and when the person asks what's playing or asks
//! Pano to play something. Sound with no length, such as a game's or a live stream's, doesn't
//! bring it up. It stays until the sound ends, stops or closes, or the person closes it. While
//! the person or Pano talks, the playing app is turned down, and back up after (Windows and
//! Linux). Starting something new stops what was playing.

use crate::widgets::Picture;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What's playing, as the system says.
#[derive(Debug, Clone)]
pub struct Now {
    /// The app playing it, as the system names it ("Spotify.exe", "chrome").
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Picture>>,
    /// Seconds in and long, when the app says (0 when it doesn't).
    pub position: f32,
    pub duration: f32,
    pub playing: bool,
    /// The app says it stopped (not paused): the sound is over.
    pub stopped: bool,
    /// When `position` was read, so the bar can move the line on smoothly between reads.
    pub read_at: Instant,
}

impl Now {
    /// Where it is now, carried on from the last read while playing.
    pub fn position_now(&self) -> f32 {
        let p = if self.playing { self.position + self.read_at.elapsed().as_secs_f32() } else { self.position };
        if self.duration > 0.0 { p.min(self.duration) } else { p }
    }

    /// The sound is over: stopped, or paused at its end. Apps report where they are about once a
    /// second, so the last report can fall up to a second short of the end.
    pub fn ended(&self) -> bool {
        self.stopped || (!self.playing && self.duration > 0.0 && self.position >= self.duration - 1.0)
    }

    /// Something with a start and an end that's playing: what brings the player up by itself.
    pub fn has_length(&self) -> bool {
        self.duration > 0.0
    }

    /// 0 to 1 along the line, or None when the app doesn't say how long it is.
    pub fn fraction(&self) -> Option<f32> {
        (self.duration > 0.5).then(|| (self.position_now() / self.duration).clamp(0.0, 1.0))
    }
}

/// The player in the bar: what it shows and a number that changes with each new read.
struct Shown {
    now: Now,
    version: u64,
    paused_since: Option<Instant>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// The window playing what the player shows is in front (its app, and in a browser its tab): the
/// person can see it there, so the bar leaves the player out until another window or tab is.
static SOURCE_IN_FRONT: AtomicBool = AtomicBool::new(false);

/// Whether the window playing the player's sound is the one in front ([`front_changed`]).
pub fn source_in_front() -> bool {
    SOURCE_IN_FRONT.load(Ordering::Relaxed)
}

/// Another window came to the front or the one in front was retitled (a browser tab switched):
/// looks again whether it's the one playing, away from the caller's thread.
pub fn front_changed() {
    // One look at a time; changes during it make one more look, of what's in front then.
    static LOOKING: AtomicBool = AtomicBool::new(false);
    static AGAIN: AtomicBool = AtomicBool::new(false);
    AGAIN.store(true, Ordering::SeqCst);
    if LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("media-front".into()).spawn(|| {
        while AGAIN.swap(false, Ordering::SeqCst) {
            check_front();
        }
        LOOKING.store(false, Ordering::SeqCst);
        // A change that came as it finished.
        if AGAIN.load(Ordering::SeqCst) {
            front_changed();
        }
    });
    if spawned.is_err() {
        LOOKING.store(false, Ordering::SeqCst);
    }
}

fn check_front() {
    let shown = SHOWN.lock().ok().and_then(|s| s.as_ref().map(|s| (s.now.app.clone(), s.now.title.clone())));
    let in_front = shown.is_some_and(|(app, title)| {
        let (front_app, front_title) = crate::desktop::front_app_title();
        plays_in(&app, &title, &front_app, &front_title)
    });
    if SOURCE_IN_FRONT.swap(in_front, Ordering::Relaxed) != in_front {
        crate::overlay::wake();
    }
}

/// Whether the sound `app` plays as `title` is in the window `front_app` shows as `front_title`:
/// the same program, and in a browser, a tab whose title holds the sound's (a tab's title is the
/// page's, which a site's player names after what it plays). A browser sound with no title can't
/// be told apart from the browser's other tabs, so it isn't taken as in front.
pub(crate) fn plays_in(app: &str, title: &str, front_app: &str, front_title: &str) -> bool {
    if front_app.trim().is_empty() || app_name(app) != app_name(front_app) {
        return false;
    }
    if !crate::stop_signs::is_browser(&front_app.trim().to_lowercase()) {
        return true;
    }
    let title = title.trim().to_lowercase();
    !title.is_empty() && front_title.to_lowercase().contains(&title)
}
static VERSION: AtomicU64 = AtomicU64::new(1);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// A paused player closes itself after this.
const PAUSED_CLOSE: Duration = Duration::from_secs(90);

/// The player to draw, and its version (bar_media.rs redraws the text and cover only when it
/// changes). A clip Pano plays (clip/) comes first: it's what the person just asked for.
pub fn shown() -> Option<(Now, u64)> {
    if let Some(c) = crate::clip::state() {
        let now = Now {
            app: c.by.clone(),
            title: c.title,
            artist: c.by,
            cover: None,
            position: c.position,
            duration: c.duration,
            playing: c.playing,
            stopped: false,
            read_at: c.read_at,
        };
        return Some((now, CLIP_VERSION.load(Ordering::Relaxed)));
    }
    SHOWN.lock().ok()?.as_ref().map(|s| (s.now.clone(), s.version))
}

/// Puts a player up, or takes it down, without a system player (pictures of the bar).
#[cfg(test)]
pub(crate) fn show_for_test(now: Option<Now>) {
    if let Ok(mut s) = SHOWN.lock() {
        *s = now.map(|now| Shown { now, version: VERSION.fetch_add(1, Ordering::Relaxed), paused_since: None });
    }
}

/// The clip's version in [`shown`]: the same counter as the system player's, so a switch between
/// them always reads as a change.
static CLIP_VERSION: AtomicU64 = AtomicU64::new(0);

/// The clip started, moved, paused or ended: the bar reads it again.
pub fn clip_changed() {
    CLIP_VERSION.store(VERSION.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
    crate::overlay::wake();
    wake_duck();
}

/// Takes the player out of the bar ("close it"). What's playing in another app carries on; a
/// clip Pano plays stops, since nothing else would show it.
pub fn close() {
    if crate::clip::active() {
        crate::clip::stop();
    }
    if let Ok(mut s) = SHOWN.lock() {
        // Closed while it still plays: it isn't brought up again until something else plays.
        if let (Some(old), Ok(mut d)) = (s.as_ref(), DISMISSED.lock()) {
            if old.now.playing && !old.now.ended() {
                *d = Some((old.now.app.clone(), old.now.title.clone()));
            }
        }
        *s = None;
    }
    crate::overlay::wake();
}

/// What the person closed while it played (app, title): not brought up again by itself until
/// it stops playing.
static DISMISSED: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Brings the player up by itself whenever something with a start and an end starts playing in
/// any app. It waits for the system's notice that what's playing changed ([`changes`]), and runs
/// until `running` goes false (seen at the next notice).
pub fn show_when_anything_plays(running: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new().name("media-start".into()).spawn(move || {
        let Some(changes) = sys::changes() else {
            crate::logs::append("media", "no notice of what's playing here: the player shows only when asked");
            return;
        };
        while running.load(Ordering::Relaxed) {
            if changes.recv().is_err() {
                return;
            }
            if !running.load(Ordering::Relaxed) || crate::clip::active() {
                continue;
            }
            let Some(n) = sys::now(false) else { continue };
            if let Ok(mut d) = DISMISSED.lock() {
                if !n.playing {
                    *d = None;
                }
                if d.as_ref().is_some_and(|(a, t)| *a == n.app && *t == n.title) {
                    continue;
                }
            }
            let showing = SHOWN.lock().ok().is_some_and(|s| s.as_ref().is_some_and(|s| s.now.app == n.app && s.now.title == n.title));
            if n.playing && n.has_length() && !showing {
                show(sys::now(true).unwrap_or(n));
            }
        }
    });
}

fn show(now: Now) {
    wake_duck();
    // A new sound (not the same one read again) may be the one in the window in front.
    let new_sound = SHOWN.lock().ok().is_none_or(|s| s.as_ref().is_none_or(|s| s.now.app != now.app || s.now.title != now.title));
    if let Ok(mut s) = SHOWN.lock() {
        let paused_since = match s.as_ref() {
            _ if now.playing => None,
            Some(old) => old.paused_since.or(Some(Instant::now())),
            None => Some(Instant::now()),
        };
        // Same song and cover already decoded: keep the cover rather than read it again.
        let mut now = now;
        if now.cover.is_none() {
            if let Some(old) = s.as_ref().filter(|o| o.now.title == now.title && o.now.app == now.app) {
                now.cover = old.now.cover.clone();
            }
        }
        *s = Some(Shown { now, version: VERSION.fetch_add(1, Ordering::Relaxed), paused_since });
    }
    if new_sound {
        front_changed();
    }
    crate::overlay::wake();
    watch();
}

/// Whether a request asks for something to be played or listened to ("play pano start.wav in my
/// downloads", "put on some music").
pub fn asks_to_play(request: &str) -> bool {
    let w = format!(" {} ", words(request));
    [" play ", " playing ", " listen ", " put on ", " start song ", " start music ", " start video "].iter().any(|k| w.contains(k))
}

/// For a task that asks to play something: watches for up to [`PLAY_WAIT`] for sound that wasn't
/// playing when it started, and shows it in the player, as if the person had asked what's
/// playing. A file opened in another app (Media Player, a browser) reports itself to the system
/// like any other.
pub fn show_when_it_plays(request: &str) {
    if !asks_to_play(request) {
        return;
    }
    let before = sys::now(false).filter(|n| n.playing).map(|n| (n.app, n.title));
    let _ = std::thread::Builder::new().name("media-wait".into()).spawn(move || {
        let start = Instant::now();
        while start.elapsed() < PLAY_WAIT {
            std::thread::sleep(Duration::from_millis(700));
            if let Some(n) = sys::now(false).filter(|n| n.playing) {
                if before.as_ref() != Some(&(n.app.clone(), n.title.clone())) {
                    if let Some(n) = sys::now(true) {
                        show(n);
                    }
                    return;
                }
            }
        }
    });
}

/// How long [`show_when_it_plays`] waits for the sound to start: opening an app and a file takes
/// a while.
const PLAY_WAIT: Duration = Duration::from_secs(25);

/// While the player is up: read what's playing every second, and close it when the sound has
/// ended, gone, or stayed paused for a while.
fn watch() {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("media".into()).spawn(|| {
        let mut cover_for = String::new();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (app, paused_long) = match SHOWN.lock().ok().and_then(|s| s.as_ref().map(|s| (s.now.app.clone(), s.paused_since.is_some_and(|p| p.elapsed() > PAUSED_CLOSE)))) {
                Some(x) => x,
                None => break,
            };
            match sys::now(false) {
                Some(mut n) if n.app == app && !paused_long && !n.ended() => {
                    // The cover only when the song changed.
                    let key = format!("{}\u{1}{}", n.title, n.artist);
                    if key != cover_for {
                        cover_for = key;
                        n.cover = sys::now(true).and_then(|c| c.cover);
                    }
                    show(n);
                }
                _ => {
                    close();
                    break;
                }
            }
        }
        WATCHING.store(false, Ordering::SeqCst);
    });
}

// ───────────────────────────── By voice ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ask {
    Pause,
    Play,
    Next,
    Previous,
    WhatsPlaying,
    /// Seconds to move (back is negative).
    Seek(f32),
    Close,
}

fn words(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &["hey", "pano", "panno", "please", "can", "could", "you", "now", "ok", "okay", "just", "um", "uh", "the", "this", "that", "a"];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A request about what's playing, in the usual few words. Anything else (and anything longer)
/// goes to the AI as usual, so "pause the video and go back to my email" isn't cut short.
pub fn ask(text: &str) -> Option<Ask> {
    let w = words(text);
    let w = w.as_str();
    const MEDIA: &str = r"(?:music|song|track|audio|video|podcast|it|playback|spotify|player)";
    let re = |p: &str| regex::Regex::new(&format!("^(?:{p})$")).expect("media phrase");
    static PHRASES: std::sync::OnceLock<Vec<(regex::Regex, Ask)>> = std::sync::OnceLock::new();
    // "stop it" and "close it" may mean Pano or a window, so "it" only goes with pause and play.
    const NAMED: &str = r"(?:music|song|track|audio|video|podcast|playback|spotify|player)";
    let list = PHRASES.get_or_init(|| {
        vec![
            (re(&format!("pause(?: {MEDIA})?|stop {NAMED}|pause what's playing|hold {MEDIA}")), Ask::Pause),
            (re(&format!("(?:resume|unpause)(?: {MEDIA})?|play {MEDIA} again|keep playing|carry on playing|(?:play|start) (?:music|song|it) again|play")), Ask::Play),
            (re(&format!("(?:skip|next)(?: {MEDIA}| one)?|skip (?:this|song|track)|play next(?: song| track)?|next please")), Ask::Next),
            (re(&format!("(?:previous|last)(?: {MEDIA}| one)|go back (?:a|one) (?:song|track)|play previous(?: song| track)?")), Ask::Previous),
            (re("what's playing|what is playing|what song is (?:this|playing)|what's (?:this )?song|what am i listening to|who is (?:this|singing)|who's (?:this|singing)|now playing"), Ask::WhatsPlaying),
            (re(&format!("close {NAMED}|hide {NAMED}|close (?:music|audio) player|close player|close (?:checkout|payment)(?: page| window)?|cancel (?:checkout|payment)")), Ask::Close),
        ]
    });
    if let Some((_, a)) = list.iter().find(|(r, _)| r.is_match(w)) {
        return Some(*a);
    }
    // "go back 10 seconds", "skip ahead 30 seconds", "forward a minute".
    static SEEK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let seek = SEEK.get_or_init(|| {
        regex::Regex::new(r"^(?:go |skip |jump )?(back|backward|forward|ahead|rewind)(?: by)? (\d+ |ten |twenty |thirty |fifteen |five |one )?(seconds?|minutes?)$").expect("seek phrase")
    });
    let c = seek.captures(w)?;
    // "a" is dropped with the filler words, so "forward a minute" arrives as "forward minute".
    let n: f32 = match c.get(2).map_or("one", |m| m.as_str().trim()) {
        "one" => 1.0,
        "five" => 5.0,
        "ten" => 10.0,
        "fifteen" => 15.0,
        "twenty" => 20.0,
        "thirty" => 30.0,
        d => d.parse().ok()?,
    };
    let secs = if c[3].starts_with("minute") { n * 60.0 } else { n };
    let back = matches!(&c[1], "back" | "backward" | "rewind");
    Some(Ask::Seek(if back { -secs } else { secs }))
}

/// Does what was asked and returns what Pano says. None when there's nothing playing to act on
/// (the request then goes to the AI as usual).
pub fn answer(a: Ask) -> Option<String> {
    if let Some(c) = crate::clip::state() {
        return Some(answer_clip(a, &c));
    }
    if a == Ask::Close {
        let was = shown().is_some();
        close();
        return was.then(|| "Okay.".to_string());
    }
    let now = sys::now(true)?;
    let name = app_name(&now.app);
    let said = match a {
        Ask::Pause if !now.playing => format!("{name} is already paused."),
        Ask::Pause => {
            sys::control(Control::Pause);
            String::new()
        }
        Ask::Play if now.playing => format!("{name} is already playing."),
        Ask::Play => {
            sys::control(Control::Play);
            String::new()
        }
        Ask::Next => {
            sys::control(Control::Next);
            String::new()
        }
        Ask::Previous => {
            sys::control(Control::Previous);
            String::new()
        }
        Ask::Seek(s) => {
            sys::control(Control::Seek((now.position_now() + s).max(0.0)));
            String::new()
        }
        Ask::WhatsPlaying => playing_line(&now),
        Ask::Close => unreachable!(),
    };
    // Read again after a moment so the player shows the change.
    let next = if matches!(a, Ask::WhatsPlaying) {
        Some(now)
    } else {
        std::thread::sleep(Duration::from_millis(350));
        sys::now(true)
    };
    if let Some(n) = next {
        show(n);
    }
    Some(said)
}

/// The same requests for a clip Pano is playing.
fn answer_clip(a: Ask, c: &crate::clip::State) -> String {
    let pos = if c.playing { c.position + c.read_at.elapsed().as_secs_f32() } else { c.position };
    match a {
        Ask::Pause if !c.playing => "It's already paused.".into(),
        Ask::Pause => {
            crate::clip::pause(true);
            String::new()
        }
        Ask::Play if c.playing => "It's already playing.".into(),
        Ask::Play => {
            crate::clip::pause(false);
            String::new()
        }
        Ask::Next | Ask::Previous => "That's the only clip.".into(),
        Ask::Seek(s) => {
            crate::clip::seek((pos + s).max(0.0) as f64);
            String::new()
        }
        Ask::WhatsPlaying => {
            let title = c.title.trim();
            let from = c.by.trim();
            match (title, from) {
                ("", "") => format!("A clip{}.", if c.playing { "" } else { ", paused" }),
                ("", f) => format!("A clip from {f}{}.", if c.playing { "" } else { ", paused" }),
                (t, "") => format!("That's {t}{}.", if c.playing { "" } else { ", paused" }),
                (t, f) => format!("That's {t}, from {f}{}.", if c.playing { "" } else { ", paused" }),
            }
        }
        Ask::Close => {
            crate::clip::stop();
            "Okay.".into()
        }
    }
}

/// "That's Blinding Lights by The Weeknd, on Spotify."
pub fn playing_line(n: &Now) -> String {
    let on = app_name(&n.app);
    let what = match (n.title.trim(), n.artist.trim()) {
        ("", _) => return format!("Something's playing on {on}, but it doesn't say what."),
        (t, "") => t.to_string(),
        (t, a) => format!("{t} by {a}"),
    };
    format!("That's {what}, on {on}{}.", if n.playing { "" } else { ", paused" })
}

/// "Spotify.exe" → "Spotify"; "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic" → "Media
/// Player"; a browser by its name.
pub fn app_name(app: &str) -> String {
    let a = app.to_lowercase();
    for (k, v) in [
        ("spotify", "Spotify"), ("308046b0af4a39cb", "Firefox"), ("chrome", "Chrome"), ("msedge", "Edge"), ("edge", "Edge"), ("firefox", "Firefox"),
        ("zunemusic", "Media Player"), ("zunevideo", "Media Player"), ("vlc", "VLC"), ("itunes", "iTunes"),
        ("music", "Music"), ("brave", "Brave"), ("opera", "Opera"), ("tidal", "Tidal"), ("deezer", "Deezer"),
        ("youtube", "YouTube"), ("rhythmbox", "Rhythmbox"),
    ] {
        if a.contains(k) {
            return v.to_string();
        }
    }
    let base = app.rsplit(['\\', '/', '!']).next().unwrap_or(app).trim_end_matches(".exe").trim_end_matches(".desktop");
    let base = base.rsplit('.').next().unwrap_or(base);
    if base.is_empty() { "the player".to_string() } else { base.to_string() }
}

/// Something new is about to play (a song through a connector, Pano singing, a clip): what's
/// playing now stops first, so two sounds never play over each other.
pub fn before_new_sound() {
    crate::clip::stop();
    if let Some(n) = sys::now(false) {
        if n.playing {
            sys::control(Control::Pause);
        }
    }
}

/// The app playing now, as the system names it, while it plays (skip_ads.rs).
pub fn playing_app() -> Option<String> {
    sys::now(false).filter(|n| n.playing).map(|n| n.app)
}

/// A message each time what's playing changes: Windows' media sessions, MPRIS through playerctl
/// on Linux, Music's and Spotify's own notices on macOS. None when that can't be had.
pub fn changes() -> Option<std::sync::mpsc::Receiver<()>> {
    sys::changes()
}

/// A program's file name, by its process id (Windows).
#[cfg(windows)]
pub use sys::process_name;

/// The part of an app's name its program file carries, lower case: "chrome" for "Chrome",
/// "zunevideo" for "Microsoft.ZuneVideo_8wekyb3d8bbwe!Microsoft.ZuneVideo". Firefox names itself
/// to Windows' media controls by a code for where it's installed, the usual one here.
pub fn app_stem(app: &str) -> String {
    let stem = app.to_lowercase();
    if stem == "308046b0af4a39cb" {
        return "firefox".into();
    }
    let stem = stem.rsplit(['\\', '!']).next().unwrap_or(&stem).trim_end_matches(".exe").to_string();
    stem.split('_').next().unwrap_or(&stem).rsplit('.').next().unwrap_or(&stem).to_string()
}

// ───────────────────────────── Turning it down while people talk ─────────────────────────────

/// An app is turned down for speech right now: its slider is the ducking's until it's back
/// (safe_listening/apps.rs leaves it alone meanwhile).
static DUCKING: AtomicBool = AtomicBool::new(false);

/// How long after the talking stops what was turned down comes back up.
pub(crate) const BACK_AFTER: Duration = Duration::from_millis(500);

pub fn ducking() -> bool {
    DUCKING.load(Ordering::Relaxed)
}

/// While the person speaks (`listening`) or Pano does (`speaking`), what plays is turned down
/// to a third, smoothly, and keeps playing: a clip Pano plays (clip/), a timer's ring and the app
/// in the player. The one duck for all of them, awake (engine.rs) and asleep (sleep.rs).
/// The ring goes down on `ring_listening` instead: a voice's first frame clear of the speakers'
/// leftover sound (meter.rs `voice_heard`), since confirmed talking also fires on the ring's own
/// echo, which would turn the ring down by itself.
/// Each comes back up, as smoothly, [`BACK_AFTER`] after its signal and Pano's voice stop (so a
/// sound that wasn't speech brings it back up the same way).
/// With nothing to turn down (no clip, no player, nothing turned down or waiting to come back),
/// it sleeps until a clip starts or the player shows ([`wake_duck`]), instead of looking every
/// 40 ms; it then looks at once, so the clip hears whether someone is talking before it plays.
pub fn duck_while_talking(
    running: Arc<AtomicBool>,
    listening: impl Fn() -> bool + Send + 'static,
    ring_listening: impl Fn() -> bool + Send + 'static,
    speaking: impl Fn() -> bool + Send + 'static,
) {
    /// How far down, and how long the way down or up takes (in steps of TICK).
    const DOWN: f32 = 1.0 / 3.0;
    const TICK: Duration = Duration::from_millis(40);
    const STEPS: f32 = 6.0;
    let _ = std::thread::Builder::new().name("duck".into()).spawn(move || {
        if let Ok(mut d) = DUCK_THREAD.lock() {
            *d = Some(std::thread::current());
        }
        // The app turned down, and its share of its own volume now (1 = as the person left it).
        let mut ducked: Option<String> = None;
        let mut share = 1.0_f32;
        let mut quiet_since: Option<Instant> = None;
        let mut clip_quiet_since: Option<Instant> = None;
        let mut ring_quiet_since: Option<Instant> = None;
        // What the clip was last told (false: not turned down).
        let mut clip_ducked = false;
        // Down at once while `talking`; back up once it has been quiet for BACK_AFTER.
        // None: leave it as it is.
        let held = |talking: bool, since: &mut Option<Instant>| -> Option<bool> {
            if talking {
                *since = None;
                Some(true)
            } else if since.get_or_insert_with(Instant::now).elapsed() > BACK_AFTER {
                Some(false)
            } else {
                None
            }
        };
        while running.load(Ordering::Relaxed) {
            let player_up = SHOWN.lock().map(|s| s.is_some()).unwrap_or(true);
            if ducked.is_none() && !clip_ducked && !player_up && !crate::clip::active() && !crate::chime::ringing() {
                // Nothing to turn down: asleep until a clip, a ring or the player starts (or a second
                // passes, to notice `running`).
                std::thread::park_timeout(IDLE_CHECK);
            } else {
                std::thread::sleep(TICK);
            }
            let talking = listening() || speaking();
            // A clip Pano plays: its own player ramps the volume (clip/player.rs).
            if let Some(down) = held(talking, &mut clip_quiet_since) {
                crate::clip::duck(down);
                clip_ducked = down;
            }
            // A timer's ring, the same way (chime.rs), on its own signal.
            if let Some(down) = held(ring_listening() || speaking(), &mut ring_quiet_since) {
                crate::chime::duck_ring(down);
            }
            if talking {
                quiet_since = None;
                // Only the player Pano is showing: an app the person didn't ask about is left alone.
                // (A clip Pano plays is in the player too, but turned down above, not here.)
                if ducked.is_none() && !crate::clip::active() {
                    ducked = shown().filter(|(n, _)| n.playing && !n.app.is_empty()).map(|(n, _)| n.app);
                }
            }
            DUCKING.store(ducked.is_some(), Ordering::Relaxed);
            let Some(app) = ducked.clone() else { continue };
            let back = !talking && quiet_since.get_or_insert_with(Instant::now).elapsed() > BACK_AFTER;
            let target = if back { 1.0 } else if talking { DOWN } else { share };
            if (share - target).abs() < 1e-3 {
                if back {
                    ducked = None;
                }
                continue;
            }
            let step = (1.0 - DOWN) / STEPS;
            share = if target < share { (share - step).max(target) } else { (share + step).min(target) };
            if !sys::duck(&app, share) {
                // The app's sound went (closed, or another device): nothing left to bring back.
                ducked = None;
                share = 1.0;
            } else if share >= 1.0 {
                ducked = None;
            }
        }
        crate::clip::duck(false);
        crate::chime::duck_ring(false);
        if let Some(app) = ducked {
            sys::duck(&app, 1.0);
        }
        DUCKING.store(false, Ordering::Relaxed);
    });
}

/// How often a sleeping duck thread checks whether Panoram was turned off.
const IDLE_CHECK: Duration = Duration::from_secs(1);

/// The thread turning things down while people talk, to wake when there's something to turn down.
static DUCK_THREAD: Mutex<Option<std::thread::Thread>> = Mutex::new(None);

/// A clip started or stopped, or the player is showing something: the duck thread looks again.
fn wake_duck() {
    if let Ok(d) = DUCK_THREAD.lock() {
        if let Some(t) = d.as_ref() {
            t.unpark();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Control {
    Play,
    Pause,
    Next,
    Previous,
    /// To this many seconds in.
    Seek(f32),
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(windows)]
mod sys {
    use super::{Control, Now};
    use std::time::Instant;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };

    fn session() -> Option<Session> {
        if !crate::other_apps::reachable() {
            return None;
        }
        let m = Manager::RequestAsync().ok()?.join().ok()?;
        m.GetCurrentSession().ok()
    }

    /// What's playing now; with `cover`, its picture too (slower).
    pub fn now(cover: bool) -> Option<Now> {
        let s = session()?;
        let app = s.SourceAppUserModelId().ok()?.to_string();
        let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let timeline = s.GetTimelineProperties().ok();
        let status = s.GetPlaybackInfo().ok().and_then(|p| p.PlaybackStatus().ok());
        let playing = status == Some(Status::Playing);
        let stopped = matches!(status, Some(Status::Stopped) | Some(Status::Closed));
        // TimeSpan is in 100 ns units. The position was true at LastUpdatedTime.
        let (mut position, duration) = timeline
            .as_ref()
            .map(|t| (t.Position().map(|p| p.Duration as f32 / 1e7).unwrap_or(0.0), t.EndTime().map(|p| p.Duration as f32 / 1e7).unwrap_or(0.0)))
            .unwrap_or((0.0, 0.0));
        if playing {
            if let Some(updated) = timeline.and_then(|t| t.LastUpdatedTime().ok()) {
                // DateTime: 100 ns units since 1601.
                let now_ft = (chrono::Utc::now().timestamp_millis() + 11_644_473_600_000) * 10_000;
                let since = (now_ft - updated.UniversalTime) as f32 / 1e7;
                if (0.0..3600.0).contains(&since) {
                    position += since;
                }
            }
        }
        let picture = if cover { props.Thumbnail().ok().and_then(|t| read_picture(&t)) } else { None };
        Some(Now {
            app,
            title: props.Title().map(|t| t.to_string()).unwrap_or_default(),
            artist: props.Artist().map(|t| t.to_string()).unwrap_or_default(),
            cover: picture,
            position,
            duration,
            playing,
            stopped,
            read_at: Instant::now(),
        })
    }

    /// A message each time what's playing changes: another app becomes current, an app starts
    /// or stops playing, or plays something else. None when the system can't say.
    pub fn changes() -> Option<std::sync::mpsc::Receiver<()>> {
        use windows::Foundation::TypedEventHandler;
        if !crate::other_apps::reachable() {
            return None;
        }
        let m = Manager::RequestAsync().ok()?.join().ok()?;
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        // Every session's own changes, each registered once.
        let watched = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::<String>::new()));
        let follow = {
            let tx = tx.clone();
            let watched = watched.clone();
            move |m: &Manager| {
                let Ok(list) = m.GetSessions() else { return };
                for s in list {
                    let Ok(id) = s.SourceAppUserModelId().map(|h| h.to_string()) else { continue };
                    if !watched.lock().is_ok_and(|mut w| w.insert(id)) {
                        continue;
                    }
                    let t = tx.clone();
                    let _ = s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                        let _ = t.send(());
                        Ok(())
                    }));
                    let t = tx.clone();
                    let _ = s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        let _ = t.send(());
                        Ok(())
                    }));
                }
            }
        };
        follow(&m);
        let f = std::sync::Arc::new(follow);
        let (t, f2) = (tx.clone(), f.clone());
        m.SessionsChanged(&TypedEventHandler::new(move |m: windows::core::Ref<Manager>, _| {
            if let Some(m) = m.as_ref() {
                f2(m);
            }
            let _ = t.send(());
            Ok(())
        }))
        .ok()?;
        let t = tx.clone();
        m.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            let _ = t.send(());
            Ok(())
        }))
        .ok()?;
        // The manager and its handlers live as long as the program.
        std::mem::forget(m);
        let _ = tx.send(());
        Some(rx)
    }

    fn read_picture(r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<std::sync::Arc<crate::widgets::Picture>> {
        use windows::Storage::Streams::DataReader;
        let stream = r.OpenReadAsync().ok()?.join().ok()?;
        let size = stream.Size().ok()? as u32;
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        reader.LoadAsync(size).ok()?.join().ok()?;
        let mut buf = vec![0u8; size as usize];
        reader.ReadBytes(&mut buf).ok()?;
        crate::widgets::Picture::decode(&buf)
    }

    pub fn control(c: Control) {
        let Some(s) = session() else { return };
        let r = match c {
            Control::Play => s.TryPlayAsync(),
            Control::Pause => s.TryPauseAsync(),
            Control::Next => s.TrySkipNextAsync(),
            Control::Previous => s.TrySkipPreviousAsync(),
            Control::Seek(secs) => s.TryChangePlaybackPositionAsync((secs as f64 * 1e7) as i64),
        };
        if let Ok(op) = r {
            let _ = op.join();
        }
    }

    /// Sets the app's own volume (the system's per-app mixer) to `share` of where the person
    /// left it; 1 puts it back. Returns whether an app's sound was found.
    pub fn duck(app: &str, share: f32) -> bool {
        use std::sync::Mutex;
        use windows::core::Interface;
        use windows::Win32::Media::Audio::{eMultimedia, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
        // The volumes before turning down, by process id.
        static SAVED: Mutex<Vec<(u32, f32)>> = Mutex::new(Vec::new());
        if !crate::other_apps::reachable() {
            return false;
        }
        let stem = super::app_stem(app);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(devices) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return false };
            let Ok(device) = devices.GetDefaultAudioEndpoint(eRender, eMultimedia) else { return false };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return false };
            let Ok(list) = manager.GetSessionEnumerator() else { return false };
            let mut found = false;
            let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(i) else { continue };
                let Ok(c2) = control.cast::<IAudioSessionControl2>() else { continue };
                let Ok(pid) = c2.GetProcessId() else { continue };
                if pid == 0 || !process_name(pid).to_lowercase().contains(&stem) {
                    continue;
                }
                let Ok(vol) = control.cast::<ISimpleAudioVolume>() else { continue };
                found = true;
                if share < 1.0 {
                    let v = match saved.iter().find(|(p, _)| *p == pid) {
                        Some((_, v)) => *v,
                        None => {
                            let Ok(v) = vol.GetMasterVolume() else { continue };
                            saved.push((pid, v));
                            v
                        }
                    };
                    let _ = vol.SetMasterVolume(v * share, std::ptr::null());
                } else if let Some(i) = saved.iter().position(|(p, _)| *p == pid) {
                    let (_, v) = saved.remove(i);
                    let _ = vol.SetMasterVolume(v, std::ptr::null());
                }
            }
            found
        }
    }

    pub fn process_name(pid: u32) -> String {
        crate::win32::process_path(pid).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
    }
}

// ───────────────────────────── Linux: MPRIS through playerctl ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use super::{Control, Now};
    use std::process::Command;
    use std::time::Instant;

    fn run(args: &[&str]) -> Option<String> {
        if !crate::other_apps::reachable() {
            return None;
        }
        let out = Command::new("playerctl").args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn now(cover: bool) -> Option<Now> {
        let line = run(&["metadata", "--format", "{{playerName}}\u{1}{{status}}\u{1}{{title}}\u{1}{{artist}}\u{1}{{position}}\u{1}{{mpris:length}}\u{1}{{mpris:artUrl}}"])?;
        let f: Vec<&str> = line.split('\u{1}').collect();
        if f.len() < 7 {
            return None;
        }
        let micros = |s: &str| s.parse::<f64>().map(|v| (v / 1e6) as f32).unwrap_or(0.0);
        let picture = if cover {
            match f[6] {
                u if u.starts_with("file://") => std::fs::read(u.trim_start_matches("file://")).ok().and_then(|b| crate::widgets::Picture::decode(&b)),
                u => crate::widgets::Picture::fetch(u),
            }
        } else {
            None
        };
        Some(Now {
            app: f[0].to_string(),
            playing: f[1] == "Playing",
            stopped: f[1] == "Stopped",
            title: f[2].to_string(),
            artist: f[3].to_string(),
            position: micros(f[4]),
            duration: micros(f[5]),
            cover: picture,
            read_at: Instant::now(),
        })
    }

    pub fn control(c: Control) {
        let secs;
        let args: Vec<&str> = match c {
            Control::Play => vec!["play"],
            Control::Pause => vec!["pause"],
            Control::Next => vec!["next"],
            Control::Previous => vec!["previous"],
            Control::Seek(s) => {
                secs = format!("{s:.0}");
                vec!["position", secs.as_str()]
            }
        };
        let _ = run(&args);
    }

    /// A message each time a player starts, pauses, stops or plays something else: playerctl
    /// follows MPRIS's own notices. None without playerctl.
    pub fn changes() -> Option<std::sync::mpsc::Receiver<()>> {
        use std::io::BufRead;
        if !crate::other_apps::reachable() {
            return None;
        }
        let mut child = Command::new("playerctl")
            .args(["--all-players", "--follow", "metadata", "--format", "{{playerName}}\t{{status}}\t{{title}}"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let out = child.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("media-follow".into()).spawn(move || {
            for _ in std::io::BufReader::new(out).lines() {
                if tx.send(()).is_err() {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        Some(rx)
    }

    pub fn duck(app: &str, share: f32) -> bool {
        use std::sync::Mutex;
        static SAVED: Mutex<Option<String>> = Mutex::new(None);
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        if share < 1.0 {
            if saved.is_none() {
                *saved = run(&["-p", app, "volume"]).filter(|v| v.parse::<f32>().is_ok());
            }
            let Some(f) = saved.as_ref().and_then(|v| v.parse::<f32>().ok()) else { return false };
            run(&["-p", app, "volume", &format!("{:.3}", f * share)]).is_some()
        } else {
            match saved.take() {
                Some(v) => run(&["-p", app, "volume", &v]).is_some(),
                None => false,
            }
        }
    }
}

// ───────────────────────────── macOS: Music and Spotify by their own scripting ─────────────────────────────

#[cfg(target_os = "macos")]
mod sys {
    use super::{Control, Now};
    use std::process::Command;
    use std::time::Instant;

    fn osa(script: &str) -> Option<String> {
        if !crate::other_apps::reachable() {
            return None;
        }
        let out = Command::new("osascript").args(["-e", script]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn running(app: &str) -> bool {
        osa(&format!("application \"{app}\" is running")).as_deref() == Some("true")
    }

    /// The app that's playing, else one that's open and paused.
    fn app() -> Option<&'static str> {
        let open: Vec<&'static str> = ["Spotify", "Music"].into_iter().filter(|a| running(a)).collect();
        open.iter().copied().find(|a| osa(&format!("tell application \"{a}\" to player state as string")).as_deref() == Some("playing")).or(open.first().copied())
    }

    pub fn now(_cover: bool) -> Option<Now> {
        let a = app()?;
        let len = if a == "Spotify" { "(duration of current track) / 1000" } else { "duration of current track" };
        let line = osa(&format!(
            "tell application \"{a}\" to (player state as string) & \"\u{1}\" & (name of current track) & \"\u{1}\" & (artist of current track) & \"\u{1}\" & (player position as string) & \"\u{1}\" & (({len}) as string)"
        ))?;
        let f: Vec<&str> = line.split('\u{1}').collect();
        if f.len() < 5 {
            return None;
        }
        let num = |s: &str| s.replace(',', ".").parse::<f32>().unwrap_or(0.0);
        Some(Now {
            app: a.to_string(),
            playing: f[0] == "playing",
            stopped: f[0] == "stopped",
            title: f[1].to_string(),
            artist: f[2].to_string(),
            position: num(f[3]),
            duration: num(f[4]),
            cover: None,
            read_at: Instant::now(),
        })
    }

    pub fn control(c: Control) {
        let Some(a) = app() else { return };
        let cmd = match c {
            Control::Play => "play".to_string(),
            Control::Pause => "pause".to_string(),
            Control::Next => "next track".to_string(),
            Control::Previous => "previous track".to_string(),
            Control::Seek(s) => format!("set player position to {s:.0}"),
        };
        let _ = osa(&format!("tell application \"{a}\" to {cmd}"));
    }

    /// A message each time Music or Spotify starts, pauses, stops or plays something else: each
    /// posts a distributed notice then, taken on the main thread's run loop.
    pub fn changes() -> Option<std::sync::mpsc::Receiver<()>> {
        use std::ffi::{c_char, c_void};
        type Callback = extern "C" fn(center: *const c_void, observer: *mut c_void, name: *const c_void, object: *const c_void, info: *const c_void);
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            fn CFNotificationCenterGetDistributedCenter() -> *const c_void;
            fn CFNotificationCenterAddObserver(center: *const c_void, observer: *const c_void, callback: Callback, name: *const c_void, object: *const c_void, behavior: isize);
            fn CFStringCreateWithCString(alloc: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
            fn CFRelease(v: *const c_void);
        }
        /// kCFStringEncodingUTF8, CFNotificationSuspensionBehaviorDeliverImmediately
        const UTF8: u32 = 0x0800_0100;
        const DELIVER_IMMEDIATELY: isize = 4;
        extern "C" fn changed(_center: *const c_void, observer: *mut c_void, _name: *const c_void, _object: *const c_void, _info: *const c_void) {
            // The observer is the sender, kept for as long as Panoram runs.
            let tx = unsafe { &*(observer as *const std::sync::mpsc::Sender<()>) };
            let _ = tx.send(());
        }
        if !crate::other_apps::reachable() {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let observer = Box::into_raw(Box::new(tx)) as usize;
        dispatch2::DispatchQueue::main().exec_async(move || unsafe {
            let center = CFNotificationCenterGetDistributedCenter();
            for name in [c"com.apple.Music.playerInfo", c"com.spotify.client.PlaybackStateChanged"] {
                let name = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
                if !name.is_null() {
                    CFNotificationCenterAddObserver(center, observer as *const c_void, changed, name, std::ptr::null(), DELIVER_IMMEDIATELY);
                    CFRelease(name);
                }
            }
        });
        Some(rx)
    }

    pub fn duck(app: &str, share: f32) -> bool {
        use std::sync::Mutex;
        static SAVED: Mutex<Option<i32>> = Mutex::new(None);
        if app != "Spotify" && app != "Music" {
            return false;
        }
        let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
        if share < 1.0 {
            if saved.is_none() {
                *saved = osa(&format!("tell application \"{app}\" to sound volume")).and_then(|v| v.parse::<i32>().ok());
            }
            let Some(v) = *saved else { return false };
            osa(&format!("tell application \"{app}\" to set sound volume to {}", (v as f32 * share).round() as i32)).is_some()
        } else {
            match saved.take() {
                Some(v) => osa(&format!("tell application \"{app}\" to set sound volume to {v}")).is_some(),
                None => false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The player is left out only while the window playing it is in front: the same app, and in
    /// a browser, the tab playing it.
    #[test]
    fn the_player_hides_while_its_window_is_in_front() {
        assert!(plays_in("Spotify.exe", "Pyramids", "Spotify", "Frank Ocean - Pyramids"));
        assert!(!plays_in("Spotify.exe", "Pyramids", "Code", "main.rs - panoram"));
        assert!(plays_in("chrome", "Frank Ocean - Pyramids", "chrome", "Frank Ocean - Pyramids - YouTube - Google Chrome"));
        assert!(!plays_in("chrome", "Frank Ocean - Pyramids", "chrome", "Inbox - Gmail - Google Chrome"), "another tab");
        assert!(!plays_in("chrome", "", "chrome", "Inbox - Gmail - Google Chrome"), "no title: can't tell the tab");
        assert!(!plays_in("chrome", "Pyramids", "", ""), "nothing in front known");
    }

    #[test]
    fn hears_asks_to_play() {
        for yes in ["play pano start.wav in my downloads folder", "Pano, put on some music", "can you play the latest episode", "I want to listen to my playlist"] {
            assert!(asks_to_play(yes), "{yes}");
        }
        for no in ["open my downloads folder", "what's the weather", "display settings"] {
            assert!(!asks_to_play(no), "{no}");
        }
    }

    #[test]
    fn hears_media_requests() {
        assert_eq!(ask("pause"), Some(Ask::Pause));
        assert_eq!(ask("Pano, pause the music"), Some(Ask::Pause));
        assert_eq!(ask("stop the music"), Some(Ask::Pause));
        assert_eq!(ask("skip this song"), Some(Ask::Next));
        assert_eq!(ask("next track"), Some(Ask::Next));
        assert_eq!(ask("play the previous song"), Some(Ask::Previous));
        assert_eq!(ask("what's playing?"), Some(Ask::WhatsPlaying));
        assert_eq!(ask("who's singing"), Some(Ask::WhatsPlaying));
        assert_eq!(ask("go back 10 seconds"), Some(Ask::Seek(-10.0)));
        assert_eq!(ask("skip ahead thirty seconds"), Some(Ask::Seek(30.0)));
        assert_eq!(ask("forward a minute"), Some(Ask::Seek(60.0)));
        assert_eq!(ask("close the player"), Some(Ask::Close));
        assert_eq!(ask("close the checkout"), Some(Ask::Close));
        assert_eq!(ask("stop it"), None, "could mean Pano");
        assert_eq!(ask("close it"), None, "could mean a window");
        assert_eq!(ask("what's on"), None);
        assert_eq!(ask("resume"), Some(Ask::Play));
        // Longer requests go to the AI.
        assert_eq!(ask("pause the video and open my email"), None);
        assert_eq!(ask("play Blinding Lights"), None);
        assert_eq!(ask("stop"), None, "\u{201c}stop\u{201d} is Pano's own stop");
        assert_eq!(ask("next tab"), None);
    }

    #[test]
    fn names_apps_and_says_whats_on() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(app_name("C:\\apps\\Foobar2000.exe"), "Foobar2000");
        let n = Now { app: "Spotify.exe".into(), title: "Blinding Lights".into(), artist: "The Weeknd".into(), cover: None, position: 10.0, duration: 200.0, playing: false, stopped: false, read_at: Instant::now() };
        assert_eq!(playing_line(&n), "That's Blinding Lights by The Weeknd, on Spotify, paused.");
        assert!((n.fraction().unwrap() - 0.05).abs() < 1e-4, "paused: the line stays put");
    }
}

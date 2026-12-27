//! The recorder, the same on every platform: what differs (the window in front, the keyboard and
//! mouse, password fields) is in os.rs.

use super::os::{self, Wid};
use super::*;
use crate::recorder::{change, refresh_hz, shrink, take_inputs, touched, Clip, Grabber, INPUTS_NOTE, INPUT_OWNER, MANUAL_WANTS};

/// No input for this long and nothing moving: frames are left out.
const IDLE_AFTER: Duration = Duration::from_secs(5);

/// A window seen before: what it is, looked up once.
#[derive(Clone)]
pub struct Seen {
    stem: String,
    exe: Option<PathBuf>,
    title: String,
    program: String,
    /// A private/incognito browser window.
    private: bool,
    pid: u32,
}

/// The clip being recorded.
struct Open {
    id: String,
    clip: Clip,
    hwnd: isize,
    program: String,
    exe: Option<PathBuf>,
    window_title: String,
    started: chrono::DateTime<chrono::Local>,
    opened: Instant,
    capture_size: (u32, u32),
    idle_skipped: u64,
    excluded_s: f64,
    /// Frames with keys or mouse in use, and frames whose picture changed.
    input_frames: u64,
    changing_frames: u64,
    timing: Timing,
    /// Most frames a second it's captured at: the monitor's refresh rate.
    hz: u32,
    /// While the learned model played (frames marked "autoplay": its own presses, which the
    /// trainer never learns from) and just after someone took over ("after_takeover"), and
    /// what the model had been asked to do.
    autoplay_frames: u64,
    takeover_frames: u64,
    goals: Vec<String>,
    /// Full-size pictures at clicks and typing (keyframes.rs).
    keyframes: keyframes::Writer,
    policy: keyframes::Policy,
    /// Programs started by a click or key (events.rs), and whether they were watched for the
    /// whole clip (the member agreed to the terms that list them).
    events: Vec<serde_json::Value>,
    events_watched: bool,
    /// What censoring did (censor.rs).
    censor: CensorCount,
    /// The key its checkpoints are locked with (None: no credential store, no checkpoints),
    /// and when the last one was made.
    resume: Option<[u8; 32]>,
    marked: Instant,
}

/// Frames censored, held back and with typing hidden, and the kinds of private windows seen.
#[derive(Default)]
struct CensorCount {
    masked: u64,
    held_back: u64,
    typing_hidden: u64,
    places: Vec<&'static str>,
}

/// Where a clip's time goes, per frame: checking the window, grabbing it, censoring it and
/// encoding it.
#[derive(Default)]
struct Timing {
    frames: u64,
    streamed: u64,
    /// Frames that were a new picture (the rest repeat the last one: nothing new was shown).
    new: u64,
    check_ms: f64,
    grab_ms: f64,
    censor_ms: f64,
    encode_ms: f64,
    worst_ms: f64,
    /// The same since the last line in the log.
    since: Option<Instant>,
    since_frames: u64,
}

impl Timing {
    fn add(&mut self, check: f64, grab: f64, censor: f64, encode: f64, streamed: bool, new: bool) {
        self.frames += 1;
        self.new += new as u64;
        self.since_frames += 1;
        self.streamed += streamed as u64;
        self.check_ms += check;
        self.grab_ms += grab;
        self.censor_ms += censor;
        self.encode_ms += encode;
        self.worst_ms = self.worst_ms.max(check + grab + censor + encode);
    }

    fn avg(&self, total: f64) -> f64 {
        (total / self.frames.max(1) as f64 * 10.0).round() / 10.0
    }

    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "check_ms": self.avg(self.check_ms),
            "grab_ms": self.avg(self.grab_ms),
            "censor_ms": self.avg(self.censor_ms),
            "encode_ms": self.avg(self.encode_ms),
            "worst_ms": self.worst_ms.round(),
            "streamed_share": share(self.streamed, self.frames),
            "new_picture_share": share(self.new, self.frames),
        })
    }

    /// Every ten seconds, a line in the log saying how fast frames come and where time goes.
    fn report(&mut self, program: &str) {
        let since = *self.since.get_or_insert_with(Instant::now);
        let s = since.elapsed().as_secs_f64();
        if s < 10.0 {
            return;
        }
        crate::logs::append(
            "train",
            &format!("recording {program}: {:.1} frames a second; per frame {}", self.since_frames as f64 / s, self.json()),
        );
        self.since = Some(Instant::now());
        self.since_frames = 0;
    }
}

fn share(n: u64, of: u64) -> f64 {
    if of == 0 {
        0.0
    } else {
        (n as f64 / of as f64 * 1000.0).round() / 1000.0
    }
}

/// A clip's description as it stands: what close() keeps in meta.json, and each checkpoint
/// keeps in case Panoram ends before then. `session`: the session part (session.rs).
fn clip_meta(o: &Open, session: Option<serde_json::Value>, keys: Option<serde_json::Value>) -> serde_json::Value {
    // Frames on the disk whole: at a checkpoint, what it holds; at the end, all of them.
    let frames = o.clip.written;
    // Pictures taken, and of them the busy moments kept whole (thin.rs).
    let (captured, busy) = o.clip.thin_counts().unwrap_or((frames, 0));
    let (seconds, real_fps) = (o.clip.seconds(), o.clip.real_fps());
    // Who did each step, and the requests made meanwhile (crate::actor).
    let actors = o.clip.actor_meta(o.started.timestamp_millis(), chrono::Local::now().timestamp_millis());
    let meta = serde_json::json!({
        "tester": true,
        "program": o.program,
        "program_file": o.exe.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().to_string()),
        "window_title": o.window_title,
        "started": o.started.to_rfc3339(),
        "started_unix_ms": o.started.timestamp_millis(),
        "finished_unix": now_s(),
        "seconds_recorded": seconds,
        "fps_kept": real_fps,
        "seconds_left_out": o.excluded_s.round(),
        "idle_frames_left_out": o.idle_skipped,
        // Shares of the pictures taken: the service drops clips that can't teach anything.
        "quality": {
            "input_share": share(o.input_frames, captured),
            "changing_share": share(o.changing_frames, captured),
        },
        "frames": frames,
        "fps": o.hz,
        "timing": o.timing.json(),
        // Frames blacked out in part, moments left out until the window was read, frames
        // whose typing was recorded as "typed", and the private windows seen (censor.rs).
        "censored": {
            "masked_frames": o.censor.masked,
            "held_back_frames": o.censor.held_back,
            "typing_hidden_frames": o.censor.typing_hidden,
            "places": o.censor.places,
        },
        // Thinned as it was recorded: calm moments at half the frames, busy ones whole (thin.rs).
        "thinned": { "captured_frames": captured, "captured_fps": o.hz, "busy_frames": busy },
        "video": { "file": VIDEO_FILE, "codec": "av1", "width": WIDTH, "height": HEIGHT },
        "detail": { "file": DETAIL_FILE, "codec": "av1", "size": DETAIL_SIZE, "share": DETAIL_SHARE },
        "captured_size": [o.capture_size.0, o.capture_size.1],
        "inputs": INPUTS_NOTE,
        "os": std::env::consts::OS,
        "panoram_version": env!("CARGO_PKG_VERSION"),
    });
    let mut meta = meta;
    // Which session of work across programs it's part of, and the programs used since the
    // session's last kept clip (session.rs).
    if let Some(v) = session {
        meta["session"] = v;
    }
    if let (Some(m), Some(a)) = (meta.as_object_mut(), actors.as_object()) {
        m.extend(a.clone());
    }
    if let Some(k) = keys {
        meta["keyframes"] = k;
        meta["keyframes_note"] = serde_json::json!(keyframes::NOTE);
    }
    // There whenever events were watched: empty means none happened, missing means not known.
    if o.events_watched {
        meta["events"] = serde_json::json!(o.events);
        meta["events_note"] = serde_json::json!(events::NOTE);
    }
    if o.autoplay_frames + o.takeover_frames > 0 {
        meta["autoplay"] = serde_json::json!({
            "goals": o.goals,
            "frames": o.autoplay_frames,
            "after_takeover_frames": o.takeover_frames,
        });
    }
    meta
}

/// A checkpoint of the clip being recorded, after a frame: its files made whole on the disk
/// up to here, and its description and key kept beside them (`resume.lock`), so a sudden
/// end keeps the clip up to this point. Every [`CHECKPOINT`]; nothing without a key.
fn checkpoint(o: &mut Open) {
    let Some(locked_with) = o.resume else { return };
    if o.marked.elapsed() < CHECKPOINT {
        return;
    }
    o.marked = Instant::now();
    let Some(key) = o.clip.local_key() else { return };
    let done = checkpoint_files(&mut o.clip, &o.keyframes).and_then(|(files, keys)| {
        let meta = clip_meta(o, session::for_clip_so_far(), keys);
        write_resume(&folder().join(&o.id), &locked_with, &Resume { key, meta, files })
    });
    if let Err(e) = done {
        crate::logs::append("train", &format!("checkpoint of {} failed: {e:#}", o.id));
    }
    // Today's time per program, on disk as of this checkpoint too.
    with(true, |_| {});
}

/// Finishes a clip, saying why it ended in the log.
fn close(open: Option<Open>, why: &str) {
    let Some(mut o) = open else { return };
    crate::logs::append("train", &format!("{} ended after {:.0} s: {why}", o.id, o.clip.seconds()));
    let dir = folder().join(&o.id);
    // Every frame written first, so its description counts them all.
    if o.clip.flush().is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let seconds = o.clip.seconds();
    let key = o.clip.local_key();
    let mut meta = clip_meta(&o, None, None);
    let resume = o.resume;
    let Open { clip, keyframes: kf, .. } = o;
    let keys = kf.finish();
    if clip.finish().is_err() || seconds < CLIP_MIN_S {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    if let Some(v) = session::for_clip() {
        meta["session"] = v;
    }
    if let Some(k) = keys.meta() {
        meta["keyframes"] = k;
        meta["keyframes_note"] = serde_json::json!(keyframes::NOTE);
    }
    // Sealed for Projord on its own thread; meta.json is written last.
    match key {
        Some(k) => {
            // Finished: its last checkpoint is all of it, in case Panoram ends while it's sealed.
            if let Some(locked_with) = resume {
                let files = [VIDEO_FILE, DETAIL_FILE, "frames.jsonl", keyframes::FILE]
                    .iter()
                    .filter_map(|f| Some((f.to_string(), std::fs::metadata(dir.join(f)).ok()?.len())))
                    .collect();
                if let Err(e) = write_resume(&dir, &locked_with, &Resume { key: k, meta: meta.clone(), files }) {
                    crate::logs::append("train", &format!("checkpoint of {} failed: {e:#}", dir.display()));
                }
            }
            queue_prepare(dir, meta, k)
        }
        None => {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    // Today's time for this program is kept on disk at the end of each clip.
    with(true, |_| {});
    forget_pending();
}

/// Tells what a window is and whether it may be recorded.
pub struct Watch {
    /// Password fields and private windows (os.rs).
    guard: os::Guard,
    own_pid: u32,
    seen: HashMap<isize, Seen>,
    /// The last check's window: (program, file name, title), when there was one, and whether
    /// nothing said may be kept while it's in front (said.rs): a password field or manager, a
    /// sign-in prompt, a private window, a blocked program or a test run.
    pub last: Option<(String, String, String)>,
    pub never: bool,
}

impl Watch {
    pub fn new() -> Watch {
        Watch { guard: os::Guard::new(), own_pid: std::process::id(), seen: HashMap::new(), last: None, never: false }
    }

    /// The window, if it may be recorded; else why not. `in_front`: also check the field
    /// that has the keyboard (only the window in front has one).
    pub fn check(&mut self, w: Wid, in_front: bool) -> std::result::Result<Seen, String> {
        self.last = None;
        self.never = false;
        let r = self.check_window(w, in_front);
        // Refusals for these windows: everything but Panoram in front and today's limit.
        self.never = r.is_err() && self.last.is_some() && !matches!(&r, Err(why) if why.starts_with("today's "));
        r
    }

    fn check_window(&mut self, w: Wid, in_front: bool) -> std::result::Result<Seen, String> {
        if w == 0 {
            return Err("nothing is in front".into());
        }
        let key = w;
        let pid = os::pid(w);
        if pid == self.own_pid {
            return Err("Panoram is in front".into());
        }
        let t = os::title(w);
        if self.seen.get(&key).is_none_or(|s| s.title != t) {
            let exe = os::exe_path(w);
            let stem = os::stem(exe.as_deref());
            // Whether a browser window is private doesn't change, so it's looked up once.
            let private = match self.seen.get(&key) {
                Some(s) => s.private,
                None => self.guard.private(w, pid, &stem),
            };
            let program = os::app_name(exe.as_deref(), &t);
            self.seen.insert(key, Seen { stem, exe, title: t, program, private, pid });
        }
        let s = self.seen[&key].clone();
        self.last = Some((s.program.clone(), s.stem.clone(), s.title.clone()));
        if let Some(f) = test_only() {
            if !s.title.to_lowercase().contains(&f) {
                return Err("not the test window".into());
            }
        }
        if crate::redact::password_manager(&s.stem, &s.program) {
            return Err("a password manager is in front".into());
        }
        if os::SECURITY.contains(&s.stem.as_str()) {
            return Err(os::SECURITY_PROMPT.into());
        }
        if s.private || private_title(&s.title) {
            return Err("a private browsing window is in front".into());
        }
        if blocked().iter().any(|b| b.eq_ignore_ascii_case(&s.program) || b.eq_ignore_ascii_case(&s.stem)) {
            return Err(format!("you blocked {}", s.program));
        }
        if in_front {
            match self.guard.password(w, pid) {
                Some(false) => {}
                Some(true) => return Err("a password field is selected".into()),
                // Not known yet for this window: nothing until it is.
                None => return Err("checking whether a password field is selected".into()),
            }
        }
        let done = with(false, |st| st.as_ref().and_then(|st| st.seconds.get(&s.program).copied()).unwrap_or(0.0));
        if done >= PER_PROGRAM_DAY_S {
            return Err(format!("today's {} hours of {} are recorded", PER_PROGRAM_DAY_S / 3600.0, s.program));
        }
        Ok(s)
    }
}

/// Every visible window, and whether it would be recorded (for checking the rules).
pub fn windows_report() -> Vec<String> {
    let fg = os::front();
    let mut watch = Watch::new();
    watch.guard.start();
    os::visible()
        .into_iter()
        .map(|w| {
            let verdict = match watch.check(w, w == fg) {
                Ok(s) => format!("RECORD  {} [{}]", s.program, s.stem),
                Err(why) => format!("skip    ({why})"),
            };
            let t: String = os::title(w).chars().take(60).collect();
            format!("{verdict}  \u{2014} {t}")
        })
        .collect()
}

#[cfg(windows)]
pub fn check_bench() -> Vec<String> {
    use crate::recorder::{app_name, client_rect, exe_path, title};
    use os::{chromium_private, classic_password_focused, password_focused, watch_focus};
    use windows_sys::Win32::Foundation::HWND;
    fn ms<R>(n: u32, mut f: impl FnMut() -> R) -> f64 {
        let t = Instant::now();
        for _ in 0..n {
            std::hint::black_box(f());
        }
        t.elapsed().as_secs_f64() * 1000.0 / n as f64
    }
    let hwnds = os::visible();
    let uia = uiautomation::UIAutomation::new().ok();
    let mut out = vec![];
    if let Some(u) = uia.as_ref() {
        out.push(format!("uia focused+is_password: {:.2} ms", ms(50, || password_focused(u))));
    }
    watch_focus();
    std::thread::sleep(Duration::from_millis(200));
    let mut watch = Watch::new();
    for h in hwnds {
        let hwnd = h as HWND;
        let t: String = title(hwnd).chars().take(40).collect();
        let stem = exe_path(hwnd).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
        let private = uia.as_ref().map(|u| ms(3, || chromium_private(u, h, &stem))).unwrap_or(0.0);
        out.push(format!(
            "title {:.3}  exe {:.3}  classic_pw {:.3}  private {:.2}  check {:.3} ms  \u{2014} {t}",
            ms(50, || title(hwnd)),
            ms(20, || exe_path(hwnd)),
            ms(50, || classic_password_focused(hwnd)),
            private,
            ms(50, || watch.check(h, true).is_ok()),
        ));
        // What censoring would read in it, and how long that takes (censor.rs).
        if let Some(rect) = client_rect(hwnd) {
            let full_title = title(hwnd);
            let program = app_name(exe_path(hwnd).as_deref(), &full_title);
            out.push(format!("    censor {}", censor::live::bench(h, &full_title, rect, &stem, &program)));
        }
    }
    out
}

/// The keyboard and mouse as the recorder watches them, held while it does.
type HeldInput = (os::Input, std::sync::MutexGuard<'static, ()>);

/// Not recording at all (the member left, a recording of their own needs the keyboard and mouse,
/// or recordings can't be locked): the clip ends (deleted if the member left), the keyboard and
/// mouse are let go, and the status says why. Waits a moment before the loop looks again.
fn stand_down(open: &mut Option<Open>, input: &mut Option<HeldInput>) {
    let why = if !lock::ready() {
        "this copy of Panoram can't lock recordings yet"
    } else if active() {
        "your own recording is running"
    } else if joined() {
        "the new terms haven't been accepted"
    } else {
        "not a tester"
    };
    match open.take() {
        // Left: what was being recorded is deleted, not kept.
        Some(o) if LEFT.load(Ordering::Relaxed) => {
            let id = o.id.clone();
            drop(o);
            let _ = std::fs::remove_dir_all(folder().join(id));
        }
        o => close(o, why),
    }
    *input = None;
    session::end();
    said::set_front(said::Front::Never);
    if LEFT.load(Ordering::Relaxed) {
        said::clear();
    }
    set_live(None, Some(why.to_string()));
    std::thread::sleep(Duration::from_millis(300));
}

/// Why nothing is recorded while paused: the account's deletion, Panoram asleep, or the member.
fn paused_why(held: bool, sleeping: bool) -> String {
    if held && !paused() { "paused while the Projord account is set to be deleted".to_string() } else if sleeping && !paused() { "paused while Panoram is asleep or off".to_string() } else { format!("paused ({}, or ask Pano to go on)", os::PAUSE_KEYS) }
}

/// The window in front may not be recorded (or recording is paused): the clip gets a gap, and
/// what's said is kept under the program's name, or not at all, by the same rule.
fn left_out(open: &mut Option<Open>, watch: &Watch, paused_now: bool, step: Duration, why: String) {
    if !paused_now {
        session::see(None);
    }
    if let Some(o) = open.as_mut() {
        o.clip.gap();
        o.policy.gap();
        o.excluded_s += step.as_secs_f64();
    }
    if !paused_now {
        said::set_front(match &watch.last {
            _ if watch.never => said::Front::Never,
            // Today's limit for this program: what's said is still kept.
            Some((program, stem, title)) => said::Front::Program {
                program: program.clone(),
                clip: None,
                place: censor::place_of_program(stem, program).or_else(|| censor::place_of_title(title)).map(censor::Place::name),
            },
            // Panoram in front, or nothing.
            None => said::Front::Panoram,
        });
    }
    set_live(None, Some(why));
}

/// A mail, chat or bank window that hasn't been read since it last changed: nothing is recorded,
/// and nothing said is kept with words in it.
fn held_back(open: &mut Option<Open>, s: &Seen, hint: Option<censor::Place>, step: Duration, why: String) {
    said::set_front(said::Front::Program {
        program: s.program.clone(),
        clip: None,
        place: Some(hint.map(censor::Place::name).unwrap_or("private")),
    });
    if let Some(o) = open.as_mut() {
        o.clip.gap();
        o.policy.gap();
        o.excluded_s += step.as_secs_f64();
        o.censor.held_back += 1;
    }
    set_live(None, Some(why));
}

/// The picture with what's private blacked out of the full-size one, and the small picture and
/// close-up made again from it. A picture already blacked out with the same mask isn't done
/// again. None: the picture couldn't be had, and this turn records nothing.
fn censor_picture(
    grab: &mut Grabber,
    censored: &mut Option<(censor::Mask, Vec<u8>)>,
    mask: Option<censor::Mask>,
    picture: (Vec<u8>, Vec<u8>, [f64; 2]),
    pointer: Option<[f64; 2]>,
) -> Option<(Vec<u8>, Vec<u8>, [f64; 2])> {
    match mask {
        None => {
            *censored = None;
            Some(picture)
        }
        Some(m) => {
            // A picture already blacked out with this mask needn't be again.
            if grab.fresh() || censored.as_ref().is_none_or(|(last, _)| *last != m) {
                let img = grab.edit_full(|img| {
                    let (w, h) = img.dimensions();
                    censor::apply(img, w, h, 4, &m);
                })?;
                *censored = Some((m, shrink(img, WIDTH, HEIGHT)));
            }
            let (Some(img), Some((_, small))) = (grab.full(), censored.as_ref()) else { return None };
            let (sq, at) = crate::recorder::square(img, pointer.unwrap_or([0.5, 0.5]), DETAIL_SHARE, DETAIL_SIZE);
            Some((small.clone(), sq, at))
        }
    }
}

/// A new clip for the window in front, locked as it's written with a key held only in memory
/// until it's sealed.
fn open_clip(s: &Seen, hwnd: Wid, hz: u32, size: (u32, u32), place: Option<censor::Place>, host: Option<&str>) -> Result<Open> {
    let started = chrono::Local::now();
    let id = format!("{}-{}", started.format("%Y%m%d-%H%M%S"), ascii_slug(&s.program));
    let dir = folder().join(&id);
    // Locked as it's written, with a key held only in memory until it's sealed; thinned as it's
    // recorded, so only the frames sent are encoded.
    let made = lock::new_key().and_then(|k| Clip::create_to(&dir, WIDTH, HEIGHT, VIDEO_QUALITY, lock::To::Local(k)));
    let clip = made.and_then(|c| c.with_detail(&dir, DETAIL_SIZE, DETAIL_QUALITY)).map(|c| c.thinned().with_thumb(dir.join("thumb.jpg")))?;
    // Locked with the clip's key, like its other files.
    let keyframes = keyframes::Writer::new(&dir, clip.local_key());
    Ok(Open {
        id,
        clip,
        hwnd,
        program: s.program.clone(),
        exe: s.exe.clone(),
        // On a mail, chat or bank page, only the kind of page and its site.
        window_title: censor::title_for_record(&s.title, place, host),
        started,
        opened: Instant::now(),
        capture_size: size,
        idle_skipped: 0,
        excluded_s: 0.0,
        input_frames: 0,
        changing_frames: 0,
        timing: Timing::default(),
        hz,
        autoplay_frames: 0,
        takeover_frames: 0,
        goals: Vec::new(),
        keyframes,
        policy: keyframes::Policy::default(),
        events: vec![],
        events_watched: events_agreed(),
        censor: CensorCount::default(),
        resume: resume_key(),
        marked: Instant::now(),
    })
}

/// Marks a frame the learned model played, or one just after someone took over, and keeps what
/// the model was asked to do. Returns the goal while the model plays.
fn note_autoplay(o: &mut Open) -> Option<String> {
    let auto = crate::skill::playing();
    let goal = match &auto {
        Some(g) => {
            o.clip.marks.push("autoplay");
            o.autoplay_frames += 1;
            Some(g.clone())
        }
        None => crate::skill::taken_over(TAKEOVER_WINDOW).inspect(|_| {
            o.clip.marks.push("after_takeover");
            o.takeover_frames += 1;
        }),
    };
    if let Some(g) = goal.filter(|g| !o.goals.contains(g)) {
        o.goals.push(g);
    }
    auto
}

/// Programs started by a click or key (events.rs): the input is noted, and programs that
/// started since join the clip's events.
fn note_events(o: &mut Open, inputs: &crate::recorder::Inputs, clicked: &[&'static str], careful: bool) {
    // A click or key: a program starting just after came from it (events.rs).
    if !clicked.is_empty() || inputs.key_presses() > 0 {
        events::input(events::Input {
            at: Instant::now(),
            actors: inputs.step_actors(crate::actor::current()),
            careful,
            clip: o.id.clone(),
            program: o.program.clone(),
        });
    }
    for f in events::take() {
        if o.events_watched && o.events.len() < events::MAX_PER_CLIP {
            let ago = f.at.elapsed().as_millis() as i64;
            let mut e = f.event;
            e["t"] = serde_json::json!(o.clip.now_ms() as i64 - ago);
            e["unix_ms"] = serde_json::json!(chrono::Local::now().timestamp_millis() - ago);
            o.events.push(e);
        }
    }
}

/// A full-size picture kept at a click or typing (keyframes.rs): the screen just before the
/// event (`shown`), or as it is now.
#[allow(clippy::too_many_arguments)]
fn add_keyframe(
    o: &mut Open,
    kind: keyframes::Kind,
    inputs: &crate::recorder::Inputs,
    clicked: &[&'static str],
    shown: &Option<(std::sync::Arc<image::RgbaImage>, u64)>,
    now_full: &Option<std::sync::Arc<image::RgbaImage>>,
    pointer: Option<[f64; 2]>,
    line_t: u64,
) {
    let who = inputs.step_actors(crate::actor::current());
    let picture = if kind.after() { None } else { shown.clone() };
    let picture = picture.or_else(|| now_full.clone().map(|f| (f, line_t)));
    if let Some((img, shown_t)) = picture {
        let mut entry = serde_json::json!({
            "t": line_t,
            "shown_t": shown_t,
            "picture": if shown_t < line_t { "before" } else { "after" },
            "kind": kind.name(),
            "cursor": pointer,
            "at": pointer.map(|p| [(p[0] * img.width() as f64).round(), (p[1] * img.height() as f64).round()]),
        });
        if kind == keyframes::Kind::Click {
            entry["buttons"] = serde_json::json!(clicked);
        }
        if let [one] = who.as_slice() {
            entry["actor"] = serde_json::json!(one);
        } else {
            entry["actor"] = serde_json::json!("mixed");
            entry["actors"] = serde_json::json!(who);
        }
        if let Some(t) = crate::actor::running_task() {
            entry["task"] = serde_json::json!(t);
        }
        o.keyframes.add(img, entry);
    }
}

pub fn record_loop() {
    os::dpi_aware();
    recover_unfinished();
    events::start();
    let mut watch = Watch::new();
    watch.guard.start();
    // While nothing is being recorded, the window in front is checked this often.
    let looking = Duration::from_millis(25);
    let mut input: Option<HeldInput> = None;
    let mut open: Option<Open> = None;
    let mut hz = 60;
    let mut grab = Grabber::at(hz);
    let mut hotkey_was = false;
    // When the last turn of the loop started, and how long ago that was (the time it stands for).
    let mut last = Instant::now();
    let mut last_input = Instant::now();
    let mut last_kept: Vec<u8> = vec![];
    // The last full-size picture that passed the checks, and when (ms on the clip's clock):
    // a keyframe shows it, the screen just before the event.
    let mut shown: Option<(std::sync::Arc<image::RgbaImage>, u64)> = None;
    // Reads the window in front for what to black out (censor.rs), on its own thread.
    let reader = censor::live::Censor::start();
    // The last picture as grabbed, before censoring, and when it last changed.
    let mut last_raw: Vec<u8> = vec![];
    let mut changed_at = Instant::now();
    // The last mask applied and the small picture it made, reused while nothing changes.
    let mut censored: Option<(censor::Mask, Vec<u8>)> = None;

    loop {
        if SHUTDOWN.load(Ordering::Relaxed) {
            close(open.take(), "Panoram closed");
            said::flush(true);
            SHUT_DONE.store(true, Ordering::Relaxed);
            return;
        }
        // Not a tester any more (left), or a recording you started needs the keyboard and mouse.
        if !active() || MANUAL_WANTS.load(Ordering::Relaxed) || !lock::ready() {
            stand_down(&mut open, &mut input);
            last = Instant::now();
            continue;
        }
        if input.is_none() {
            let Ok(guard) = INPUT_OWNER.try_lock() else {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            };
            match os::Input::start() {
                Ok(raw) => input = Some((raw, guard)),
                Err(e) => {
                    set_live(None, Some(format!("can't watch the keyboard and mouse: {e}")));
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            }
        }

        // Recording: the next new picture, but no sooner than the monitor shows one and no
        // later than FLOOR. Otherwise: a look at what's in front every `looking`.
        let soonest = if open.is_some() { Duration::from_secs_f64(1.0 / hz as f64) } else { looking };
        if last.elapsed() < soonest {
            std::thread::sleep(soonest - last.elapsed());
        }
        if open.is_some() {
            // Without a stream (copied pictures) this returns at once: a copy every turn.
            grab.wait(FLOOR.saturating_sub(last.elapsed()));
        }
        let step = last.elapsed().min(FLOOR * 10);
        last = Instant::now();

        let mut inputs = take_inputs();
        // Ctrl+Alt+P (Control+Option+P on a Mac) pauses and resumes.
        let hotkey = os::pause_keys(&inputs);
        if hotkey && !hotkey_was {
            set_paused(!paused());
        }
        hotkey_was = hotkey;

        let fg = os::front();
        let key = fg;
        let sleeping = asleep() && test_only().is_none();
        let held = account_held();
        let paused_now = (paused() || sleeping || held) && test_only().is_none();
        if paused_now && open.is_some() {
            // Pausing finishes the clip, so it shows up right away to look at or delete.
            close(open.take(), &paused_why(held, sleeping));
        }
        if paused_now {
            session::end();
            said::set_front(said::Front::Paused);
        }
        said::tick(paused_now);
        let t_check = Instant::now();
        let s = match if paused_now { Err(paused_why(held, sleeping)) } else { watch.check(fg, true) } {
            Ok(s) => s,
            Err(why) => {
                shown = None;
                left_out(&mut open, &watch, paused_now, step, why);
                continue;
            }
        };
        session::see(Some(&s.program));
        // A different window or program (a browser tab), or a long clip: start a new one.
        if let Some(why) = open.as_ref().and_then(|o| {
            (o.hwnd != key || o.program != s.program).then_some("another window in front").or((o.opened.elapsed() > CLIP_MAX).then_some("10 minutes long; a new clip starts"))
        }) {
            close(open.take(), why);
            shown = None;
        }
        let check_ms = t_check.elapsed().as_secs_f64() * 1000.0;
        // Where the screen can't be recorded (Wayland, or a Mac that hasn't allowed it yet),
        // what's said is still kept under the program's name, with the same rules.
        let Some(rect) = os::screen_why_not().map_or_else(|| os::client_rect(fg), |why| {
            said::set_front(said::Front::Program {
                program: s.program.clone(),
                clip: None,
                place: censor::place_of_program(&s.stem, &s.program).or_else(|| censor::place_of_title(&s.title)).map(censor::Place::name),
            });
            if let Some(o) = open.as_mut() {
                o.clip.gap();
            }
            set_live(None, Some(why));
            None
        }) else {
            continue;
        };
        if open.is_none() {
            // As often as this window's monitor shows a new picture.
            hz = refresh_hz(rect).min(MAX_CAPTURE_FPS);
            grab.set_fps(hz);
        }
        let t_grab = Instant::now();
        let pointer = os::cursor_in(rect);
        let Some((rgb, (square, square_at), size)) = grab.grab_detail(rect, WIDTH, HEIGHT, pointer.unwrap_or([0.5, 0.5]), DETAIL_SHARE, DETAIL_SIZE)
        else {
            continue;
        };
        let grab_ms = t_grab.elapsed().as_secs_f64() * 1000.0;

        // What's private is blacked out of the full-size picture before anything is kept, and
        // the small picture and close-up are made again from it (censor.rs). A mail, chat or bank
        // window that hasn't been read since it last changed isn't recorded at all.
        let t_censor = Instant::now();
        if rgb != last_raw || inputs.key_presses() > 0 || !inputs.clicked().is_empty() || inputs.wheel() != 0 {
            changed_at = t_grab;
            last_raw.clone_from(&rgb);
        }
        let front = censor::Front {
            hwnd: key,
            pid: s.pid,
            title: &s.title,
            rect,
            hint: censor::place_of_program(&s.stem, &s.program).or_else(|| censor::place_of_title(&s.title)),
            browser: censor::is_browser(&s.stem),
            changed_at,
        };
        let (mask, hide_typing, place, host) = match reader.decide(&front) {
            censor::Decision::Record { mask, hide_typing, place, host } => {
                // A program in front: what's said goes with its name (no words in a mail,
                // messaging or money window).
                said::set_front(said::Front::Program {
                    program: s.program.clone(),
                    clip: open.as_ref().map(|o| o.id.clone()),
                    place: place.or(front.hint).map(censor::Place::name),
                });
                (mask, hide_typing, place, host)
            }
            censor::Decision::Wait(why) => {
                shown = None;
                held_back(&mut open, &s, front.hint, step, why.to_string());
                continue;
            }
        };
        let masked = mask.is_some();
        let Some((rgb, square, square_at)) = censor_picture(&mut grab, &mut censored, mask, (rgb, square, square_at), pointer) else {
            continue;
        };
        if hide_typing {
            inputs.hide_typing();
        }
        let censor_ms = t_censor.elapsed().as_secs_f64() * 1000.0;

        let active = touched(&inputs);
        if active {
            last_input = Instant::now();
        }
        let moved = change(&rgb, &last_kept) >= 1.5;
        if !active && last_input.elapsed() > IDLE_AFTER && !moved {
            if let Some(o) = open.as_mut() {
                o.clip.gap();
                o.idle_skipped += 1;
                // Left out of the video only for being still: the picture passed the checks.
                shown = grab.full_shared().map(|f| (f, o.clip.now_ms()));
            }
            set_live(None, Some(super::upload::IDLE_WHY.into()));
            continue;
        }
        if open.is_none() {
            // A picture from before this clip never shows in its keyframes.
            shown = None;
            match open_clip(&s, key, hz, size, place, host.as_deref()) {
                Ok(o) => open = Some(o),
                Err(e) => {
                    set_live(None, Some(format!("can't record: {e}")));
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            }
        }
        let Some(o) = open.as_mut() else { continue };
        o.capture_size = size;
        o.censor.masked += masked as u64;
        o.censor.typing_hidden += (hide_typing && inputs.key_presses() > 0) as u64;
        if let Some(p) = place.map(censor::Place::name).filter(|p| !o.censor.places.contains(p)) {
            o.censor.places.push(p);
        }
        let t_encode = Instant::now();
        let auto = note_autoplay(o);
        let clicked = inputs.clicked();
        o.policy.playing(o.clip.now_ms(), inputs.walking(), inputs.mouse_moved());
        let keyframe = o.policy.decide(o.clip.now_ms(), !clicked.is_empty(), inputs.key_presses(), inputs.wheel() != 0);
        if let Err(e) = o.clip.add_with(&rgb, Some((&square, square_at)), &inputs, pointer) {
            crate::logs::append("train", &format!("recording failed: {e:#}"));
            let id = o.id.clone();
            open = None;
            let _ = std::fs::remove_dir_all(folder().join(id));
            continue;
        }
        let line_t = o.clip.last_line_t;
        note_events(o, &inputs, &clicked, place.is_some());
        let now_full = grab.full_shared();
        if let Some(kind) = keyframe {
            add_keyframe(o, kind, &inputs, &clicked, &shown, &now_full, pointer, line_t);
        }
        shown = now_full.map(|f| (f, line_t));
        o.timing.add(check_ms, grab_ms, censor_ms, t_encode.elapsed().as_secs_f64() * 1000.0, grab.streaming(), grab.fresh());
        o.timing.report(&o.program);
        // Pano's own presses (its learned model's, or an AI's) aren't someone using the program.
        let persons = inputs.step_actors(crate::actor::current()) == [crate::actor::PERSON];
        o.input_frames += (active && auto.is_none() && persons) as u64;
        o.changing_frames += moved as u64;
        last_kept = rgb;
        let program = o.program.clone();
        with(false, |st| {
            if let Some(st) = st.as_mut() {
                *st.seconds.entry(program.clone()).or_insert(0.0) += step.as_secs_f64();
            }
        });
        checkpoint(o);
        set_live(Some(program), None);
    }
}

//! Thread-safe handle the worker threads use to report status and log lines to the window.

use std::sync::{Arc, Mutex};

/// The status line while Panoram works out what to do.
const THINKING: &str = "Thinking\u{2026}";

/// Kept for the chat window; most entries are steps, so this is a long session's worth of messages.
const MAX_LOG_LINES: usize = 2000;

#[derive(Clone)]
pub struct UiHandle {
    inner: Arc<Mutex<UiData>>,
    captions: Arc<Captions>,
    ctx: eframe::egui::Context,
    /// The lane this handle reports for (plan AA, lanes.rs): its status lines are that lane's one
    /// line in the bubble. None: Panoram's own (routing, questions, setup).
    lane: Option<u64>,
}

/// Who a log entry is from, which decides how the window draws it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// What the user said (a chat bubble on the right).
    User,
    /// What Panoram said back (a chat bubble on the left).
    Assistant,
    /// Something happening behind the scenes (a small centered line).
    Event,
    /// Something that went wrong (a small centered line in red).
    Error,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: Kind,
    pub text: String,
    pub at: chrono::DateTime<chrono::Local>,
}

#[derive(Default, Clone)]
pub struct UiData {
    pub status: String,
    pub log: Vec<Entry>,
    /// Leave the next [`UiHandle::user`] out of the chat (see [`UiHandle::skip_next_user`]).
    skip_user: bool,
}

impl UiHandle {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        Self {
            inner: Arc::new(Mutex::new(UiData {
                status: "Idle".into(),
                log: Vec::new(),
                skip_user: false,
            })),
            captions: Arc::new(Captions::default()),
            ctx,
            lane: None,
        }
    }

    /// The same window and bubble, reporting for lane `id`: what it's doing is its own line, shown
    /// beside the other running tasks' lines.
    pub fn for_lane(&self, id: u64) -> UiHandle {
        UiHandle { lane: Some(id), ..self.clone() }
    }

    /// This handle's lane ended: its line leaves the bubble, and the lines of the tasks still
    /// running stay.
    pub fn lane_ended(&self) {
        let Some(me) = self.lane else { return };
        let left: Vec<(u64, String, String)> = crate::lanes::running().into_iter().filter(|r| r.id != me).map(|r| (r.id, r.line, r.icon)).collect();
        let lines = lines_of(&left);
        match lines.len() {
            0 => {}
            1 => self.captions.set(lines[0].0.clone()),
            _ => self.captions.set_lines(lines),
        }
        self.ctx.request_repaint();
    }

    /// Shows a message under the bubble (a reply, a question, a preview). Messages stack and each
    /// stays up long enough to read, instead of being replaced by the next status line.
    pub fn message(&self, text: impl Into<String>) {
        self.captions.set_message(text.into());
        self.ctx.request_repaint();
    }

    /// A message from a source (a website Pano searched, a connection): `sources` are icons.rs
    /// keys, whose icons start the text.
    pub fn message_from(&self, text: impl Into<String>, sources: Vec<String>) {
        self.captions.set_message_from(text.into(), sources);
        self.ctx.request_repaint();
    }

    /// [`Self::message_from`] with `links` on the names of the policies it mentions
    /// (legal_links.rs `from_pages`).
    pub fn message_from_linked(&self, text: impl Into<String>, sources: Vec<String>, links: Links) {
        self.captions.put_sources(text.into(), true, Tone::Normal, links, false, sources);
        self.ctx.request_repaint();
    }

    /// A warning or something needing attention (a retry, an error it got past): the orb turns
    /// orange while it shows. The words must say what the warning is.
    pub fn warning(&self, text: impl Into<String>) {
        self.captions.put(text.into(), true, Tone::Warning);
        self.ctx.request_repaint();
    }

    /// A question before something destructive (guard.rs `needs_yes`): the orb turns red while
    /// it shows, and it stays up until answered or replaced. Red is used for nothing else.
    pub fn confirm(&self, text: impl Into<String>) {
        self.captions.put(text.into(), true, Tone::Confirm);
        self.ctx.request_repaint();
    }

    /// Something lasting was confirmed: green for its reading time. Used rarely, for the moments
    /// listed in the plan (part J), not for every finished command.
    pub fn success(&self, text: impl Into<String>) {
        self.captions.put(text.into(), true, Tone::Success);
        self.ctx.request_repaint();
    }

    /// A notice that waits for an answer (the terms): stays up until replaced, with `links` the
    /// only clickable words. Lines starting "• " are bullet points.
    pub fn notice(&self, text: impl Into<String>, tone: Tone, links: Links) {
        self.captions.put_full(text.into(), true, tone, links, true);
        self.ctx.request_repaint();
    }

    /// The notice waiting for an answer (the terms) was answered: status lines show again.
    pub fn answered(&self) {
        self.captions.unpin();
    }

    /// Pano stopped listening for the notice's answer (no answer in time, or something else was
    /// said): it comes down, so no notice stays up that an answer no longer works for.
    pub fn close_notice(&self) {
        self.captions.unpin();
        self.clear_caption();
    }

    /// Shows a status line under the voice bubble (the newest replaces the last). With two or
    /// more tasks running, each has its own line (plan AA): a lane's handle sets its line, and
    /// Panoram's own status (a question being looked up) shows under them.
    pub fn caption(&self, text: impl Into<String>) {
        let text = text.into();
        let lanes: Vec<(u64, String, String)> = match self.lane {
            Some(id) => crate::lanes::set_line(id, &text),
            None => crate::lanes::running().into_iter().map(|r| (r.id, r.line, r.icon)).collect(),
        };
        let mut lines = lines_of(&lanes);
        if lanes.len() >= 2 && !lines.is_empty() {
            // Panoram's own status, under the tasks' lines, has no icon.
            if self.lane.is_none() && !text.trim().is_empty() {
                lines.push((text, String::new()));
                lines = tidy(lines);
            }
            if lines.len() >= 2 {
                self.captions.set_lines(lines);
            } else {
                self.captions.set(lines.remove(0).0);
            }
        } else {
            self.captions.set(text);
        }
        // Wakes eframe's loop, which runs `App::logic`.
        self.ctx.request_repaint();
    }

    /// How many lines Pano has shown to read (messages, warnings, questions; not status lines
    /// such as "Thinking"). A question waiting for a yes stays open until this moves on.
    pub fn said_count(&self) -> u64 {
        self.captions.said.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The caption slot the on-screen bubble reads.
    pub fn captions(&self) -> Arc<Captions> {
        self.captions.clone()
    }

    /// Panoram heard something and is working out what to do (transcribing, routing, or waiting
    /// on the AI): says so under the bubble and in the window.
    pub fn thinking(&self) {
        self.caption(THINKING);
        self.status(THINKING);
    }

    /// Hides the caption under the bubble (e.g. when what was heard wasn't meant for Panoram).
    pub fn clear_caption(&self) {
        self.caption(String::new());
    }

    /// Marks Panoram as busy until the returned guard is dropped. While anything is busy, the
    /// bubble stays up and the caption doesn't fade.
    pub fn busy(&self) -> Busy {
        self.captions.busy.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        crate::overlay::wake();
        self.ctx.request_repaint();
        Busy(self.captions.clone())
    }

    /// An answer to the question showing was taken and Pano is working on it (sending it to
    /// Projord, checking a key): the question makes way at once for `what`, under the bubble and
    /// in the window, busy until the guard is dropped. Before, the question stayed up until the
    /// work was done, and the owner waited 3 to 5 seconds wondering whether to say it again
    /// (Dec 24, 2026). Only for an answer taken: talk that isn't one leaves the question up
    /// (`thinking` never hides it).
    pub fn working(&self, what: &str) -> Busy {
        let busy = self.busy();
        self.answered();
        self.caption(what);
        self.status(what);
        busy
    }

    /// A behind-the-scenes event.
    pub fn log(&self, line: impl Into<String>) {
        self.push(Kind::Event, line.into());
    }

    /// Something that went wrong.
    pub fn error(&self, line: impl Into<String>) {
        self.push(Kind::Error, line.into());
    }

    /// Detail for the log file only (timings, which window is in front, full typed text), kept out
    /// of the window so it stays readable.
    pub fn trace(&self, line: impl AsRef<str>) {
        crate::logs::append("trace", line.as_ref());
    }

    /// What the user said.
    pub fn user(&self, text: impl Into<String>) {
        if self.inner.lock().is_ok_and(|mut d| std::mem::take(&mut d.skip_user)) {
            return;
        }
        // Said to Pano by its new name: shown with that name (name.rs `heard` made it "Pano").
        self.push(Kind::User, crate::name::said(&text.into()));
    }

    /// Whether to leave the next [`UiHandle::user`] out of the chat: the engine's own rewording
    /// of what was said, already shown in the user's words (router.rs "pano").
    pub fn skip_next_user(&self, skip: bool) {
        if let Ok(mut d) = self.inner.lock() {
            d.skip_user = skip;
        }
    }

    /// What Panoram said back, as it was said: the name in, no raw tool output (the history the
    /// person can ask for reads it: history.rs).
    pub fn assistant(&self, text: impl Into<String>) {
        self.push(Kind::Assistant, no_dashes(&no_raw_output(&crate::profile::fill(&text.into()))));
    }

    fn push(&self, kind: Kind, text: String) {
        append_log_file(kind, &text);
        if let Ok(mut d) = self.inner.lock() {
            d.log.push(Entry {
                kind,
                text,
                at: chrono::Local::now(),
            });
            let n = d.log.len();
            if n > MAX_LOG_LINES {
                d.log.drain(0..n - MAX_LOG_LINES);
            }
        }
        self.ctx.request_repaint();
    }

    pub fn status(&self, s: impl Into<String>) {
        if let Ok(mut d) = self.inner.lock() {
            d.status = s.into();
        }
        self.ctx.request_repaint();
    }

    pub fn snapshot(&self) -> UiData {
        self.inner.lock().map(|d| d.clone()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut d) = self.inner.lock() {
            d.log.clear();
        }
        // Each session starts a new log file (older ones are kept: see logs.rs).
        crate::logs::new_session();
    }
}

/// How careful to be, shown by the orb's colour (the words always say it too).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tone {
    /// Blue: all is well.
    #[default]
    Normal,
    /// Orange: a warning or something needing attention.
    Warning,
    /// Red: Pano is about to do something destructive and is asking first.
    Confirm,
    /// Green, for a moment: something lasting was confirmed (the terms agreed and confirmed by
    /// Projord, an AI service connected, an update installed). Not for ordinary finished commands.
    Success,
}

/// A link the bar may show, as (the words that are the link, the address). Only these two: the
/// bar's only clickable words are the legal pages (voice only otherwise).
pub type Links = &'static [(&'static str, &'static str)];

/// The newest caption.
#[derive(Clone, Default, Debug)]
pub struct Shown {
    /// Numbered so the reader can tell a new one from a repeat.
    pub id: u64,
    /// Empty: clear (a status line only, or everything for [`Captions::clear_all`]).
    pub text: String,
    /// A message to read (a reply, a question) rather than a status line.
    pub message: bool,
    pub tone: Tone,
    /// Words that open a page when clicked. Compiled in only (`'static`), never from what the AI
    /// or a web page says.
    pub links: Links,
    /// Stays up until replaced, however long it takes to answer (the terms notice).
    pub pinned: bool,
    /// One line per running task (plan AA), when two or more run: each shows, scaled to fit,
    /// none dropped. Empty for any other status line.
    pub lines: Vec<String>,
    /// Each of [`Self::lines`]' icon (icons.rs key; empty: none), the same length.
    pub line_icons: Vec<String>,
    /// Where a message came from (icons.rs keys: a website's or a connection's): their icons
    /// start the text. Empty for Pano's own replies.
    pub sources: Vec<String>,
}

/// Moves for the island bar, asked for by voice (router.rs `bar_command`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarCommand {
    /// Close the bar and what it shows now.
    Clear,
    /// To one of six spots: top or bottom, and left, middle or right. Top middle is the dock.
    Spot { top: bool, col: Col },
    /// The middle of the screen ("move to the center").
    Center,
    /// "A little" in a direction (dx, dy each -1, 0 or 1).
    Nudge { dx: i8, dy: i8 },
    /// "You're in the way": out of the way, nearby.
    OutOfTheWay,
    /// Out of the way of the window in front and the pointer (screen pixels, the bar's units):
    /// to whichever of the six spots covers them least (engine.rs fills these in).
    Away { avoid: Option<[i32; 4]>, pointer: Option<(i32, i32)> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Col {
    Left,
    Middle,
    Right,
}

/// The latest on-screen caption, numbered so the reader can tell a new one from a repeat.
#[derive(Default)]
pub struct Captions {
    latest: Mutex<Shown>,
    /// When the last caption was put up, to tell "clear" or "move left" meant for Pano.
    put_at: Mutex<Option<std::time::Instant>>,
    /// A move or clear asked for by voice, for the bar to act on.
    command: Mutex<Option<BarCommand>>,
    /// How many things are in progress (see [`UiHandle::busy`]).
    busy: std::sync::atomic::AtomicUsize,
    /// How many lines to read were shown (see [`UiHandle::said_count`]).
    said: std::sync::atomic::AtomicU64,
}

/// Holds Panoram "busy" while alive.
pub struct Busy(Arc<Captions>);

impl Drop for Busy {
    fn drop(&mut self) {
        // The last piece of work ended: a quiet moment (moments.rs).
        if self.0.busy.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            crate::moments::quiet();
        }
        crate::overlay::wake();
    }
}

impl Captions {
    /// Whether Panoram is transcribing, deciding, or carrying out a request right now.
    pub fn is_busy(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// Clears everything on screen: status line and messages ("Pano, clear").
    pub fn clear_all(&self) {
        self.put(String::new(), true, Tone::Normal);
        crate::moments::quiet();
    }

    /// Whether Pano put something on screen in the last 20 seconds.
    pub fn spoke_recently(&self) -> bool {
        self.put_at.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed().as_secs() < 20)
    }

    /// Asks the bar to move or clear.
    pub fn command(&self, c: BarCommand) {
        if c == BarCommand::Clear {
            self.clear_all();
        }
        if let Ok(mut s) = self.command.lock() {
            *s = Some(c);
        }
        crate::overlay::wake();
    }

    /// The move or clear asked for since the last call, if any.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn take_command(&self) -> Option<BarCommand> {
        self.command.lock().ok().and_then(|mut s| s.take())
    }

    /// A status line: what Panoram is doing now. The next one replaces it. A notice waiting for
    /// an answer (the terms) stays: "Thinking" or a cleared caption never hides it, only the
    /// next message does.
    pub fn set(&self, text: String) {
        if self.latest.lock().is_ok_and(|l| l.pinned) {
            return;
        }
        self.put(text, false, Tone::Normal);
    }

    /// One status line per running task (plan AA, [`Shown::lines`]). A notice waiting for an
    /// answer stays, as with [`Self::set`].
    /// Each line comes with its icon (icons.rs key; empty: none).
    pub fn set_lines(&self, lines: Vec<(String, String)>) {
        if self.latest.lock().is_ok_and(|l| l.pinned) {
            return;
        }
        // Each line in the current language, as a single status line is (lang/mod.rs).
        let (lines, icons): (Vec<String>, Vec<String>) = lines.into_iter().map(|(l, i)| (no_dashes(&crate::lang::tr(&l)), i)).unzip();
        let text = lines.join("\n");
        self.put_all(text, false, Tone::Normal, &[], false, Vec::new(), (lines, icons));
    }

    /// The notice waiting for an answer was answered: the next status line may replace it.
    pub fn unpin(&self) {
        if let Ok(mut l) = self.latest.lock() {
            l.pinned = false;
        }
        crate::moments::quiet();
    }

    /// A message to read (a reply, a question, a preview): stacks under the bubble and stays
    /// up for its reading time.
    pub fn set_message(&self, text: String) {
        self.put(text, true, Tone::Normal);
    }

    fn put(&self, text: String, message: bool, tone: Tone) {
        self.put_full(text, message, tone, &[], false);
    }

    /// A message that came from somewhere (a website searched, a connection): its sources'
    /// icons start the text (icons.rs keys, at most three shown).
    pub fn set_message_from(&self, text: String, sources: Vec<String>) {
        self.put_sources(text, true, Tone::Normal, &[], false, sources);
    }

    fn put_full(&self, text: String, message: bool, tone: Tone, links: Links, pinned: bool) {
        self.put_sources(text, message, tone, links, pinned, Vec::new());
    }

    pub(crate) fn put_sources(&self, text: String, message: bool, tone: Tone, links: Links, pinned: bool, sources: Vec<String>) {
        self.put_all(text, message, tone, links, pinned, sources, (Vec::new(), Vec::new()));
    }

    #[allow(clippy::too_many_arguments)]
    fn put_all(&self, text: String, message: bool, tone: Tone, links: Links, pinned: bool, sources: Vec<String>, (lines, line_icons): (Vec<String>, Vec<String>)) {
        let raw = (message && !text.trim().is_empty()).then(|| text.clone());
        if let Some(r) = &raw {
            self.said.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            log_said(r);
        }
        // The user's name goes in here, in the voice and in the log (profile.rs).
        // Pano's own lines in the current language (lang/mod.rs). Notices with links are the
        // legal ones (the terms, the Training Program): those stay as written, in English.
        let text = if links.is_empty() { crate::lang::tr(&text).into_owned() } else { text };
        let text = crate::profile::fill(&text);
        // A tool's raw output the AI copied into its reply is never shown (or said: voice.rs).
        let text = if message && links.is_empty() { no_raw_output(&text) } else { text };
        let text = no_dashes(&text);
        // Pano's new name, if the person gave it one (name.rs); legal notices stay as written.
        let text = if links.is_empty() { crate::name::said(&text) } else { text };
        // A reply naming Panoram's terms or privacy policy links them (legal_links.rs); one from
        // a web search brings its own links, or none.
        let links = if links.is_empty() && message && sources.is_empty() { crate::legal_links::panoram(&text) } else { links };
        let mut id = 0;
        if let Ok(mut l) = self.latest.lock() {
            l.id += 1;
            id = l.id;
            l.text = text;
            l.message = message;
            l.tone = tone;
            l.links = links;
            l.pinned = pinned;
            l.sources = sources;
            l.lines = lines;
            l.line_icons = line_icons;
        }
        if let Ok(mut t) = self.put_at.lock() {
            *t = Some(std::time::Instant::now());
        }
        // The words this thread sends to the voice next are linked to this caption, if they're
        // the same words (voice.rs `Speak::send`, spoken.rs).
        if let Some(r) = raw {
            // In the conversation as shown, made what's heard of it once the voice says it.
            crate::conversation::shown_as(&r, id);
            SHOWN_HERE.with(|s| s.replace(Some((id, r, std::time::Instant::now()))));
        }
        crate::overlay::wake();
    }

    /// The latest caption's id and text.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn get(&self) -> (u64, String) {
        self.latest.lock().map(|l| (l.id, crate::overlay::plain(&l.text))).unwrap_or_default()
    }

    /// Whether the notice waiting for an answer is still up and says `raw` (as given to
    /// [`UiHandle::notice`], before the name and language go in).
    pub fn shows_notice(&self, raw: &str) -> bool {
        let legal = no_dashes(&crate::profile::fill(raw));
        let plain = no_dashes(&crate::name::said(&crate::profile::fill(&crate::lang::tr(raw))));
        self.latest.lock().is_ok_and(|l| l.pinned && (l.text == legal || l.text == plain))
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn get_full(&self) -> Shown {
        self.latest.lock().map(|l| l.clone()).unwrap_or_default()
    }
}

/// The lanes' lines that say something, in the bubble's words, each with its icon (lanes.rs
/// `set_line`).
fn lines_of(lanes: &[(u64, String, String)]) -> Vec<(String, String)> {
    tidy(lanes.iter().map(|(_, l, icon)| (l.clone(), icon.clone())).collect())
}

/// The bubble's lines, each said once: trimmed, empty ones gone, a line another already says
/// gone, and a bare "Thinking" gone while another line says what's being done. Two tasks that
/// are both only thinking show one "Thinking", not a stack of them.
fn tidy(lines: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (l, icon) in lines {
        let l = l.trim().trim_end_matches(['\u{2026}', '.']).trim_end().to_string();
        if !l.is_empty() && !out.iter().any(|(o, _)| o.eq_ignore_ascii_case(&l)) {
            out.push((l, icon));
        }
    }
    let thinking = |l: &str| l.eq_ignore_ascii_case(THINKING.trim_end_matches('\u{2026}'));
    if out.iter().any(|(l, _)| !thinking(l)) {
        out.retain(|(l, _)| !thinking(l));
    }
    out
}

thread_local! {
    /// The last message this thread put on screen: its caption id, its words as given, and when.
    static SHOWN_HERE: std::cell::RefCell<Option<(u64, String, std::time::Instant)>> = const { std::cell::RefCell::new(None) };
}

/// The message this thread just put on screen (in the last 3 seconds), taken once: (caption id,
/// its words as given).
pub fn take_shown_here() -> Option<(u64, String)> {
    SHOWN_HERE
        .with(|s| s.borrow_mut().take())
        .filter(|(_, _, at)| at.elapsed() < std::time::Duration::from_secs(3))
        .map(|(id, text, _)| (id, text))
}

/// Writes a line Pano showed or said to the log file once: a line that reaches both the chat and
/// the bubble is written the first time. Before, only a few of Pano's lines were written at all,
/// so a log showed what was heard but not what Pano answered (owner, Dec 25, 2026).
pub(crate) fn log_said(text: &str) {
    static LAST: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
    // As it was said: the name filled in or left out, no raw tool output. A log that kept
    // "{name}" read as if Pano had said the marker (owner, Dec 26, 2026).
    let text = &no_raw_output(&crate::profile::fill(text));
    // The same line can arrive in two copies, the bubble's and the chat's, that differ in spaces
    // and punctuation (one with a dash where the other has a comma: Dec 26, 2026): they're the
    // same line when their letters and digits are.
    let text = text.trim();
    let key = said_key(text);
    if let Ok(mut last) = LAST.lock() {
        if last.as_ref().is_some_and(|(k, at)| *k == key && at.elapsed() < std::time::Duration::from_secs(10)) {
            return;
        }
        *last = Some((key, std::time::Instant::now()));
    }
    crate::logs::append("said", text);
}

/// A line's letters and digits, lowercased: two copies of one line match by it.
fn said_key(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn append_log_file(kind: Kind, text: &str) {
    if matches!(kind, Kind::Assistant) {
        return log_said(text);
    }
    let tag = match kind {
        Kind::User => "heard",
        Kind::Assistant => "said",
        Kind::Event => "event",
        Kind::Error => "ERROR",
    };
    crate::logs::append(tag, text);
}

/// Whether `c` is an emoji or part of one: pictographs and their flags and skin tones, the
/// symbol and dingbat blocks, and the marks that join or style emoji (owner, Dec 27, 2026: Pano
/// uses no emoji; the bubble's fonts drew them as rectangles).
fn emoji_part(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF // pictographs, emoticons, transport, flags, skin tones
        | 0x2600..=0x27BF // miscellaneous symbols and dingbats
        | 0x2B00..=0x2BFF // arrows, stars and shapes drawn as emoji
        | 0xFE0F | 0x20E3 // emoji style, keycap
        | 0xE0020..=0xE007F) // a flag's tags
}

/// `text` with its emoji taken out, and the spaces they leave tidied. A zero-width joiner goes
/// only beside an emoji: Hindi uses it inside words.
pub fn no_emoji(text: &str) -> String {
    if !text.chars().any(emoji_part) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut kept = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let joins_emoji = c == '\u{200D}'
            && (i > 0 && emoji_part(chars[i - 1]) || chars.get(i + 1).is_some_and(|&n| emoji_part(n)));
        if !emoji_part(c) && !joins_emoji {
            kept.push(c);
        }
    }
    // "💃 Ta-da!" leaves "Ta-da!"; "fun 🎉 today" leaves one space; "done 👍." leaves "done.".
    kept.split('\n')
        .map(|l| {
            let words = l.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
            let mut out = String::with_capacity(words.len());
            for (i, w) in words.split(' ').enumerate() {
                let punct = w.chars().all(|c| matches!(c, '.' | ',' | '!' | '?' | ';' | ':'));
                if i > 0 && !(punct && !w.is_empty()) {
                    out.push(' ');
                }
                out.push_str(w);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Pano's words without machine output in them: a JSON object (or a list of them) written into
/// a reply, such as a tool's result the model copied out (owner's log, Dec 26, 2026: a reply
/// ending in `{"Celsius": 2.2222222222222223, "Fahrenheit": 28.0}`, read aloud for 18 seconds).
/// It's never said or shown; the words around it stay. Text in a code block is left alone, and
/// braces that don't hold JSON ("{name}" before it's filled) stay too.
pub fn no_raw_output(text: &str) -> String {
    let plain = no_emoji(text);
    let text = plain.as_str();
    // A tool call written in the model's markup (brain.rs `text_calls` reads it as the call).
    let calls;
    let text = if text.contains("<tool_call>") || text.contains("<function=") || text.contains("<toolcall>") {
        calls = crate::brain::text_calls(text).0;
        calls.as_str()
    } else {
        text
    };
    if !text.contains('{') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push_str(line);
            continue;
        }
        if fenced {
            out.push_str(line);
            continue;
        }
        out.push_str(&without_json(line));
    }
    if out.len() == text.len() {
        return out;
    }
    // "right now.{…}" leaves "right now."; "it {…} works" leaves one space.
    let tidy: Vec<String> = out.split('\n').map(|l| l.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")).collect();
    tidy.join("\n").trim().to_string()
}

/// `line` with each JSON object, or list starting with one, taken out.
fn without_json(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let Some(at) = rest.find(['{', '[']) else { break };
        match json_end(&rest[at..]) {
            Some(len) if is_machine_output(&rest[at..at + len]) => {
                out.push_str(&rest[..at]);
                rest = &rest[at + len..];
            }
            _ => {
                let c = rest[at..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&rest[..at + c]);
                rest = &rest[at + c..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The length of the bracketed value `s` starts with, matching brackets outside strings.
fn json_end(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// A JSON object with at least one key, or a list whose first item is one.
fn is_machine_output(s: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(s) {
        Ok(serde_json::Value::Object(m)) => !m.is_empty(),
        Ok(serde_json::Value::Array(a)) => a.first().is_some_and(|v| v.as_object().is_some_and(|m| !m.is_empty())),
        _ => false,
    }
}

/// Pano's words without em dashes, which the owner doesn't want in anything Pano writes: a dash
/// between words becomes a comma ("open — then" -> "open, then"), and so does a spaced en dash.
/// An en dash between numbers ("3–5") stays.
pub fn no_dashes(text: &str) -> String {
    if !text.contains(['\u{2014}', '\u{2013}']) {
        return text.to_string();
    }
    let t = text.replace(" \u{2014} ", ", ").replace(" \u{2013} ", ", ").replace(" \u{2014}", ",").replace('\u{2014}', ", ");
    t.replace(",,", ",").replace(", .", ".").replace(", ,", ",")
}

#[cfg(test)]
mod tests {

    /// A tool's raw output the AI wrote into its reply isn't shown or said; the words around it,
    /// code blocks, and braces that aren't JSON stay.
    #[test]
    fn raw_tool_output_is_never_shown() {
        let log = "That explains the 35-degree forecast, while 28 degrees is the actual temperature right now.{\"Celsius\": 2.2222222222222223, \"Fahrenheit\": 28.0}";
        assert_eq!(no_raw_output(log), "That explains the 35-degree forecast, while 28 degrees is the actual temperature right now.");
        assert_eq!(no_raw_output("It's {\"temp\": 4} cold. Bring a coat."), "It's cold. Bring a coat.");
        assert_eq!(no_raw_output("Results: [{\"a\": 1}, {\"a\": 2}]"), "Results:");
        assert_eq!(no_raw_output("Hi {name}, sets {} and [1, 2] stay."), "Hi {name}, sets {} and [1, 2] stay.");
        let code = "Here it is:\n```\n{\"a\": 1}\n```";
        assert_eq!(no_raw_output(code), code);
        // The model's call markup (owner's log, 23:24:20), and the "<toolcall>" echo after it.
        assert_eq!(no_raw_output("<tool_call>\n<function=play>\n<parameter=area>\n[0, 0, 1366, 768]\n</parameter>\n</function>\n</tool_call>"), "");
        assert_eq!(no_raw_output("<toolcall>"), "");
    }

    /// Pano uses no emoji: they're taken out of what's shown and said (owner's log, Dec 24, 2026).
    #[test]
    fn emoji_are_never_shown_or_said() {
        assert_eq!(no_raw_output("💃 Ta-da! A little desk-side dance for you."), "Ta-da! A little desk-side dance for you.");
        assert_eq!(no_emoji("Fun 🎉 today"), "Fun today");
        assert_eq!(no_emoji("Done 👍."), "Done.");
        assert_eq!(no_emoji("Family 👨\u{200D}👩\u{200D}👧 and ❤\u{FE0F} and 👋🏽 and 🇫🇷!"), "Family and and and!");
        assert_eq!(no_emoji("Line one ✅\nline two"), "Line one\nline two");
        // Text without emoji stays as it was, Hindi's joiners and other scripts included.
        for kept in ["क्\u{200D}ष", "こんにちは、元気？", "你好。", "28°F, 2² and → stay", "Two  spaces stay"] {
            assert_eq!(no_emoji(kept), kept);
        }
    }

    use super::*;

    /// The bubble's and the chat's copies of one line, one with a dash and one with a comma, are
    /// the same line in the log (Dec 26, 2026).
    #[test]
    fn two_copies_of_a_line_are_one() {
        let dash = "Got it\u{2014}you don't live in Chicago, sorry for the confusion.";
        let comma = "Got it, you don\u{2019}t live in Chicago, sorry for the confusion. ";
        assert_eq!(said_key(dash), said_key(comma));
        assert_ne!(said_key(dash), said_key("Got it, you live in Chicago."));
    }

    #[test]
    fn em_dashes_become_commas() {
        assert_eq!(no_dashes("It's open \u{2014} want more?"), "It's open, want more?");
        assert_eq!(no_dashes("open\u{2014}then"), "open, then");
        assert_eq!(no_dashes("Done \u{2013} next"), "Done, next");
        assert_eq!(no_dashes("pages 3\u{2013}5"), "pages 3\u{2013}5");
        assert_eq!(no_dashes("Wait \u{2014}"), "Wait,");
    }

    #[test]
    fn answered_terms_make_way_for_status() {
        let c = Captions::default();
        c.put_full("Do you agree?".into(), true, Tone::Normal, &[], true);
        c.unpin();
        c.set("Confirming with Projord".into());
        assert_eq!(c.get_full().text, "Confirming with Projord");
    }

    /// Owner's report, Dec 23, 2026: the Training Program notice stayed up after Pano stopped
    /// listening for its "I agree". Clearing the caption alone leaves a notice up; closing it
    /// takes it down, and only the notice still showing counts as shown.
    #[test]
    fn a_notice_no_longer_listened_for_comes_down() {
        let c = Captions::default();
        let notice = "If you're 18 or older and agree to the Training Terms, say \u{201c}I agree\u{201d}.";
        c.put_full(notice.into(), true, Tone::Normal, &[("Training Terms", "https://www.projord.com/panoram/training-terms")], true);
        assert!(c.shows_notice(notice));
        c.set(String::new());
        assert!(c.shows_notice(notice), "clear_caption alone leaves it up");
        // UiHandle::close_notice
        c.unpin();
        c.set(String::new());
        assert!(!c.shows_notice(notice) && c.get_full().text.is_empty());
    }

    /// Owner's report, Dec 24, 2026: after "I agree" to the new Training Terms, the question
    /// stayed up for 3 to 5 seconds while the answer went to Projord ("Sending your answer to
    /// Projord" was set but hidden). An answer taken moves on at once; talk that isn't one doesn't.
    #[test]
    fn an_answer_taken_moves_on_at_once() {
        let ui = UiHandle::new(eframe::egui::Context::default());
        ui.notice("If you agree to the new Training Terms, say \u{201c}I agree\u{201d}.", Tone::Normal, &[]);
        ui.thinking();
        assert!(ui.captions().get_full().text.contains("I agree"), "talk that isn't an answer hid the question");
        {
            let _busy = ui.working("Sending your answer to Projord");
            assert_eq!(ui.captions().get_full().text, "Sending your answer to Projord");
            assert_eq!(ui.snapshot().status, "Sending your answer to Projord");
        }
        // The next status line replaces it as usual.
        ui.caption("Done");
        assert_eq!(ui.captions().get_full().text, "Done");
    }

    /// Tasks side by side: each thing is said once, and a bare "Thinking" makes way for a line
    /// saying what's being done (the owner saw "Thinking / Searching / Thinking", Dec 27, 2026).
    #[test]
    fn task_lines_say_each_thing_once() {
        let l = |s: &[&str]| s.iter().map(|x| (x.to_string(), String::new())).collect::<Vec<_>>();
        let words = |v: Vec<(String, String)>| v.into_iter().map(|(l, _)| l).collect::<Vec<_>>();
        assert_eq!(words(super::tidy(l(&["Thinking\u{2026}", "Searching the web", "Thinking\u{2026}"]))), ["Searching the web"]);
        assert_eq!(words(super::tidy(l(&["Thinking\u{2026}", "Thinking"]))), ["Thinking"]);
        assert_eq!(words(super::tidy(l(&["Opening Excel", "Searching the web", " "]))), ["Opening Excel", "Searching the web"]);
    }

    #[test]
    fn thinking_never_hides_the_terms() {
        let c = Captions::default();
        c.put_full("Do you agree?".into(), true, Tone::Normal, &[], true);
        c.set("Thinking\u{2026}".into());
        c.set(String::new());
        assert_eq!(c.get_full().text, "Do you agree?");
        // The next message replaces it.
        c.set_message("Thanks.".into());
        assert_eq!(c.get_full().text, "Thanks.");
        c.set("Thinking\u{2026}".into());
        assert_eq!(c.get_full().text, "Thinking\u{2026}");
    }

    /// Tasks side by side (plan AA): with two or more running, each has its own line in the
    /// bubble, none dropped; Panoram's own status goes under them; a lane that ends takes only its
    /// own line away.
    #[test]
    fn one_bubble_line_per_running_task() {
        let _t = crate::lanes::TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let ui = UiHandle::new(eframe::egui::Context::default());
        let c = ui.captions();
        let ids: Vec<u64> = ["play Minecraft", "search the web", "fill the March sheet", "tidy my inbox"]
            .iter()
            .map(|r| crate::lanes::open(r, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))))
            .collect();
        let others: Vec<u64> = crate::lanes::running().iter().map(|r| r.id).filter(|i| !ids.contains(i)).collect();
        assert!(others.is_empty(), "another test's lanes are running");
        ui.for_lane(ids[0]).caption("Playing Minecraft");
        assert!(c.get_full().lines.is_empty(), "one line so far: a plain status line");
        assert_eq!(c.get_full().text, "Playing Minecraft");
        ui.for_lane(ids[1]).caption("Searching the web\u{2026}");
        ui.for_lane(ids[2]).caption("Spreadsheet: fill confirm");
        ui.for_lane(ids[3]).caption("Reading your inbox");
        assert_eq!(c.get_full().lines, ["Playing Minecraft", "Searching the web", "Spreadsheet: fill confirm", "Reading your inbox"]);
        ui.caption("Looking up the weather\u{2026}");
        assert_eq!(c.get_full().lines.last().map(String::as_str), Some("Looking up the weather"));
        // A bare "Thinking" says nothing the tasks' lines don't: it isn't stacked under them.
        ui.caption("Thinking\u{2026}");
        assert_eq!(c.get_full().lines.len(), 4);
        ui.for_lane(ids[1]).lane_ended();
        crate::lanes::close(ids[1]);
        assert_eq!(c.get_full().lines, ["Playing Minecraft", "Spreadsheet: fill confirm", "Reading your inbox"]);
        for id in ids {
            crate::lanes::close(id);
        }
    }

    /// Each task's line has its own icon: what it works with once known (a service, a site, a
    /// program), else its number on the stand-in tile; Panoram's own status under them has none.
    #[test]
    fn each_task_line_has_its_own_icon() {
        let _t = crate::lanes::TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let ui = UiHandle::new(eframe::egui::Context::default());
        let c = ui.captions();
        let open = |r: &str| crate::lanes::open(r, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (mail, web) = (open("tidy my inbox"), open("search the web"));
        crate::lanes::as_lane(Some(mail), || crate::lanes::set_icon(&crate::icons::connection_key("gmail")));
        ui.for_lane(mail).caption("Reading your inbox");
        ui.for_lane(web).caption("Searching the web");
        assert_eq!(c.get_full().line_icons, [crate::icons::connection_key("gmail"), crate::icons::connection_key(&web.to_string())]);
        crate::lanes::as_lane(Some(web), || crate::lanes::set_icon("example.org"));
        ui.caption("Checking the date");
        let shown = c.get_full();
        assert_eq!(shown.line_icons, [crate::icons::connection_key("gmail"), "example.org".to_string(), String::new()]);
        assert_eq!(shown.lines.len(), shown.line_icons.len());
        crate::lanes::close(mail);
        crate::lanes::close(web);
    }
}

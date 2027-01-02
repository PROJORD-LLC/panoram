//! Panoram waits for events (a signal, a channel message, a window or device notice, a process's
//! end), not timers. `tests::every_timer_loop_has_a_reason` lists each loop that waits on a timer
//! and fails unless `LOOPS` gives the reason no event can wake it.
//!
//! A loop that waits on a timer is a `loop`, a `while` or a `for` over a range (`for i in 0..n`)
//! whose body calls `sleep(..)`, `.recv_timeout(..)` or `.wait_timeout(..)` (a [`Signal`]'s
//! timed waits too). Test code is left out.
//! Loops are listed by file and function, so one entry covers every such loop in that function.
//!
//! [`Signal`] is the plain event: the code that changes some state calls `notify`, and whoever
//! waits for that state wakes at once.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// An event other threads wait for: each [`notify`](Signal::notify) wakes every waiter at once.
/// It counts notices, so one given between a waiter's look and its wait still wakes it.
pub struct Signal {
    count: Mutex<u64>,
    cv: Condvar,
}

impl Default for Signal {
    fn default() -> Self {
        Signal::new()
    }
}

impl Signal {
    pub const fn new() -> Signal {
        Signal { count: Mutex::new(0), cv: Condvar::new() }
    }

    /// Wakes every waiter.
    pub fn notify(&self) {
        *self.count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.cv.notify_all();
    }

    /// The notices so far: [`wait`](Signal::wait) from this number ends at the next one.
    pub fn seen(&self) -> u64 {
        *self.count.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for a notice after `seen` (from [`seen`](Signal::seen)). Returns the notices so
    /// far, to wait from next.
    pub fn wait(&self, seen: u64) -> u64 {
        let g = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *self.cv.wait_while(g, |c| *c == seen).unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `done()` holds, looking again at each notice. `done` runs with the signal's
    /// lock held: it must only read (atomics, or a quick lock of something
    /// [`notify`](Signal::notify) is never called under).
    pub fn wait_until(&self, done: impl Fn() -> bool) {
        let g = self.count.lock().unwrap_or_else(|e| e.into_inner());
        drop(self.cv.wait_while(g, |_| !done()));
    }

    /// As [`wait`](Signal::wait), for at most `timeout`.
    pub fn wait_timeout(&self, seen: u64, timeout: Duration) -> u64 {
        let g = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *self.cv.wait_timeout_while(g, timeout, |c| *c == seen).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0)
    }

    /// Waits until `done()` holds, looking again at each notice, for at most `timeout`. Whether
    /// it holds. `done` runs with the signal's lock held: it must only read (atomics, or a quick
    /// lock of something [`notify`](Signal::notify) is never called under).
    pub fn wait_timeout_until(&self, timeout: Duration, done: impl Fn() -> bool) -> bool {
        let g = self.count.lock().unwrap_or_else(|e| e.into_inner());
        drop(self.cv.wait_timeout_while(g, timeout, |_| !done()));
        done()
    }
}

#[cfg(test)]
mod signal_tests {
    use super::Signal;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn a_notice_wakes_the_waiter_at_once() {
        static S: Signal = Signal::new();
        static FLAG: AtomicBool = AtomicBool::new(false);
        let seen = S.seen();
        let t = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(30));
            FLAG.store(true, Ordering::SeqCst);
            S.notify();
        });
        let started = Instant::now();
        assert!(S.wait(seen) > seen);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(S.wait_timeout_until(Duration::from_secs(10), || FLAG.load(Ordering::SeqCst)));
        t.join().unwrap();
        // Nothing comes: the time limit ends it.
        let seen = S.seen();
        assert_eq!(S.wait_timeout(seen, Duration::from_millis(20)), seen);
        assert!(!S.wait_timeout_until(Duration::from_millis(20), || false));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    /// (file, function, why it waits on a timer)
    const LOOPS: &[(&str, &str, &str)] = &[
        ("account_settings.rs", "start", "waits for account::SYNC (someone signs in or out, a change made here); the timeout is the 5-minute sync, since the account sends no notice when a setting changes on another device"),
        ("agent.rs", "cancellable", "a recv_timeout wakes every 50 ms to check the task's stop flag; the AI's answer arrives on the channel"),
        ("brain.rs", "streamed", "waits on the stream's channel; the time limit is only how long a stream may stay silent before it counts as dead (stream.rs STALL)"),
        ("agent.rs", "sleep_cancellable", "a wait the AI asked for, in 100 ms steps so a stopped task ends it at once"),
        ("agreement.rs", "send_in_background", "backs off resending the kept agreement while Projord can't be reached (retry_delay)"),
        ("audio_devices.rs", "keep", "waits for DEVICES (the device notice, a lost stream, letting go); pauses 100 ms after a lost stream for the system to settle, and retries a device that won't open every 2 s"),
        ("bar_window/wayland.rs", "show", "pumps Wayland events every 1 ms, for at most 0.5 s, until the compositor's first configure arrives"),
        ("chime.rs", "after_speech", "waits on voice::SPEECH for Pano's voice to start, then for a quiet moment after it; the limits are the most it waits before the sound plays anyway"),
        ("chime.rs", "play_bytes", "checks every 20 ms that the device has taken every frame, then waits a fixed tail so Bluetooth plays the end"),
        ("chime.rs", "ring", "pauses 200 to 300 ms before reopening the ring after the speakers change or fail to open, for a few seconds at most"),
        ("chime.rs", "ring_loop", "checks the ringing flag every 20 ms while the stream plays, then waits out the fade and the device delay"),
        ("clip/player.rs", "run", "the playback clock: decodes ahead and shows each frame on time, waking every 8 to 15 ms"),
        ("connect.rs", "bring_browser_forward", "checks the browser's windows every 250 ms, for up to 5 s, for the one the sign-in page opened in"),
        ("connectors/in_account.rs", "access", "waits while another computer renews the token, then reads the renewed one, a few tries at most"),
        ("connectors/in_account.rs", "start", "waits for account::SYNC (someone signs in or out, a sync asked for); the timeout is the 5-minute sync, since the account sends no notice when a connection changes on another device"),
        ("e2e.rs", "run_handoff", "asks Projord every 5 s whether another device has answered the key request: the account server sends no notice of it (its one connection, interruptions/live.rs, carries connector events only)"),
        ("ears.rs", "vad_loop", "a recv_timeout wakes every 200 ms to check the running flag; audio arrives on the channel"),
        ("engine.rs", "controller", "recv_timeout wakes the utterance loop to check running; the profile thread wakes every 500 ms for its few-minute sync"),
        ("engine/setup.rs", "agree_by_voice", "after \"I agree\", leaves the confirmation up for its reading time (3.5 s) before the next step; the notice's own lines wait on voice::SPEECH"),
        ("engine/setup.rs", "start_in_language", "a recv_timeout bounds the 8 s wait for a wish to use English; answers arrive on the channel"),
        ("engine/setup.rs", "offer_training", "backs off asking again while Projord can't be reached (retry_delay, 3 tries)"),
        ("eyes.rs", "run", "only while a task runs (actor::TASKS_CHANGED wakes it): captures the screen every 350 ms to spot changes, since a second desktop-capture stream for change notices would compete with the recorder's and the game's"),
        ("eyes.rs", "wait_for_change", "a condvar wakes on a screen change; the 250 ms cap lets it check cancel and the deadline"),
        ("eyes.rs", "wait_quiet", "waits for the screen to stay unchanged for a while, sleeping at most 100 ms between checks for stop"),
        ("game.rs", "run", "waits on the screen stream for its next picture; sleeps briefly only where there is no stream, and paces play steps"),
        ("game.rs", "run_remote", "waits on the screen stream for its next picture; sleeps briefly only where there is no stream, and paces play steps"),
        ("hands.rs", "perform_inner", "paces synthetic clicks, drags, typing, keys and strokes so the target program sees each; holds and scroll checks in steps"),
        ("hands.rs", "wait_for_your_typing", "holds Panoram's keystrokes until your own typing has paused 600 ms (5 s at most), checking every 100 ms"),
        ("home/discover.rs", "mdns", "collects mDNS answers for the search window, checking the channels every 50 ms"),
        ("home/discover.rs", "survey", "measuring tool run only by hand (--home-scan): a recv_timeout bounds the search window"),
        ("home/drivers/hue.rs", "pair", "asks the bridge every second until its link button is pressed; the bridge only answers when asked"),
        ("home/drivers/nanoleaf.rs", "pair", "asks the panel every 1.5 s until its pairing button is held; the device only answers when asked"),
        ("hotkey.rs", "read_key", "only where the system's notice of Escape can't be had (macOS before Input Monitoring is allowed, Linux without XInput 2.1): reads the key every 15 ms while Pano acts or a ring sounds, asleep otherwise"),
        ("ingame.rs", "check", "check run only by hand: draws a test picture in the overlay every 16 ms for the seconds asked"),
        ("interruptions/mod.rs", "start", "a condvar wakes the scheduler on changes; it sleeps until the next alert, a minute at most, so a clock change is noticed"),
        ("saved.rs", "times", "a saved task's time of day has no event but the clock: it waits until the next one is due, a minute at most so a clock change is noticed; a change to the tasks wakes it at once"),
        ("link.rs", "quit_running", "pings the other copy's socket every 200 ms until it stops answering, meaning that copy has ended"),
        ("link.rs", "signal_other", "the first copy may still be starting: looks for its window every 100 ms, 3 s at most"),
        ("llm.rs", "send_tries", "backs off a failed or rate-limited request, doubling the delay, 3 retries at most"),
        ("main.rs", "main", "hand-run commands only: --frame-bench times captures"),
        ("media.rs", "duck_while_talking", "steps the fade every 40 ms while sound is turned down; otherwise parked until a clip or the player wakes it"),
        ("media.rs", "show_when_it_plays", "reads what's playing every 0.7 s, for a short while after a task asks to play something"),
        ("media.rs", "watch", "reads what's playing every second while the player shows, for its line and to close it when sound ends"),
        ("neural/awake.rs", "pulses", "submits small graphics work every 5 ms while someone speaks to keep the card's clock up; parked otherwise"),
        ("overlay/other.rs", "run", "the macOS and Linux bar loop: sleeps until the next frame, check or change that next_wait computes"),
        ("player.rs", "report", "a condvar wakes on anything urgent; the 50 ms cap lets it check cancel and the check-in time"),
        ("player.rs", "run", "the game reflex loop, one frame every 8 ms; waits 20 to 50 ms while blocked or without orders"),
        ("pointer.rs", "run", "draws a glide every 14 ms; idle, waits for a window message or condvar notice, 25 ms between looks while motion ends"),
        ("safe_listening/apps.rs", "watch", "a 500 ms tick steps sustained loudness down or up; a sudden jump wakes it at once over the channel"),
        ("screen_guard/mod.rs", "ask_until", "a condvar wakes on the answer or a stop; the timeout is the silence after which it counts as no"),
        ("selftest.rs", "esc_test", "self-test run only by hand (--esc-test): waits up to 1 s for the watcher to see Escape"),
        ("selftest.rs", "tap_test", "self-test run only by hand (--tap-test): prints the cursor every 50 ms after a click"),
        ("skill.rs", "bench", "measuring tool run only by hand: times captures and waits 2 ms for a fresh picture"),
        ("skill.rs", "play", "paces game steps to the skill's step time; while paused, looks every 200 ms for the game to be in front"),
        ("skip_ads.rs", "run", "on macOS, while sound plays (Core Audio's notice wakes it) and a browser is in front, looks for a Skip button every second: browsers don't reliably say when part of a page appears"),
        ("stop_signs/look.rs", "close_tab", "holds Escape until the window leaves full screen, checking every 100 ms, 3 s at most"),
        ("stream.rs", "run", "a recv_timeout is the stall deadline; the model's pieces arrive on the channel"),
        ("takeover.rs", "check", "check run only by hand (--takeover-check): waits the seconds asked for a real key press"),
        ("telemetry.rs", "start_counting", "Panoram can stay open for days: looks every 15 minutes whether a new day needs counting"),
        ("tester/censor.rs", "run", "a condvar wakes on a new picture to censor; the 250 ms timeout rechecks stop and the request"),
        ("tester/events.rs", "watch_loop", "while recording, lists running programs every 1 s (100 ms just after input): no notice of a program starting without administrator rights; asleep on member::CHANGED while not recording"),
        ("tester/keyframes.rs", "write_loop", "a recv_timeout wakes every 500 ms to answer a checkpoint request; frames arrive on the channel"),
        ("tester/mod.rs", "shutdown", "as Panoram closes, checks every 20 ms for the clip to finish (2 s at most) and sealing to end (10 s)"),
        ("tester/os/linux.rs", "start", "checks the X connection for events every 2 ms (non-blocking, to see quit); checks the keyboard's field 10 times a second"),
        ("tester/os/mac.rs", "start", "checks every second for Input Monitoring permission until granted; checks the keyboard's field 10 times a second"),
        ("tester/os/windows.rs", "watch_focus", "backup check of the field with the keyboard every 250 ms, beside the focus hooks"),
        ("tester/record.rs", "record_loop", "paces captures at the monitor's rate (or a slower look when idle); retries input or a clip after 5 s"),
        ("tester/upload.rs", "dry_run", "tool run only by hand (--tester-dry): waits up to 120 s for clips to finish sealing"),
        ("tester/upload.rs", "upload_loop", "waits for UPLOAD_NOW (a clip sealed, sentences kept, terms agreed, Projord confirming the agreement); the timeout retries a failed upload after 30 s, or prunes sent clips after 30 minutes"),
        ("touch.rs", "keep_cursor", "Windows parks the cursor a few ms after a gesture: watches 200 ms for that, then puts the cursor back"),
        ("touch.rs", "pen_taps", "paces pen hover, down and up so the target program sees each tap"),
        ("touch.rs", "post_scroll", "paces posted wheel messages 20 ms apart so the window sees each notch"),
        ("uncover.rs", "spawn", "looks about every 0.9 s whether the bar covers the sign-in code or the text box being typed in"),
        ("updater.rs", "remove_leftovers", "retries deleting the old version's files every 500 ms while its process may still be exiting, 10 tries"),
        ("voice.rs", "spawn", "recv_timeout checks running and bounds a streamed reply; every 15 ms while playing, checks for a hush or newer answer"),
        ("whisper.rs", "compare", "measuring tool run only by hand (--speech-compare): idle pauses and pokes as the listener does"),
    ];

    /// The text with comments, strings and character literals blanked (newlines kept), so braces
    /// and words are only code's.
    fn code_only(text: &str) -> Vec<u8> {
        let b = text.as_bytes();
        let mut out = b.to_vec();
        let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
            for c in &mut out[from..to] {
                if *c != b'\n' {
                    *c = b' ';
                }
            }
        };
        let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let mut i = 0;
        while i < b.len() {
            let rest = &b[i..];
            if rest.starts_with(b"//") {
                let end = rest.iter().position(|&c| c == b'\n').map_or(b.len(), |e| i + e);
                blank(&mut out, i, end);
                i = end;
            } else if rest.starts_with(b"/*") {
                let end = rest[2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |e| i + 2 + e + 2);
                blank(&mut out, i, end);
                i = end;
            } else if (rest.starts_with(b"r\"") || rest.starts_with(b"r#") || rest.starts_with(b"br\"") || rest.starts_with(b"br#"))
                && (i == 0 || !ident(b[i - 1]))
                && rest.iter().skip_while(|&&c| c == b'b' || c == b'r').skip_while(|&&c| c == b'#').next() == Some(&b'"')
            {
                let start = rest.iter().position(|&c| c == b'#' || c == b'"').unwrap();
                let hashes = rest[start..].iter().take_while(|&&c| c == b'#').count();
                let open = start + hashes + 1;
                let mut close = b"\"".to_vec();
                close.extend(std::iter::repeat_n(b'#', hashes));
                let end = rest[open..].windows(close.len()).position(|w| w == close.as_slice()).map_or(b.len(), |e| i + open + e + close.len());
                blank(&mut out, i, end);
                i = end;
            } else if b[i] == b'"' {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(b.len());
                blank(&mut out, i, end);
                i = end;
            } else if b[i] == b'\'' {
                // A character literal ('x', '\n', '\u{1F600}', 'é'); otherwise a lifetime.
                let len = if rest.get(1) == Some(&b'\\') {
                    rest.iter().skip(2).position(|&c| c == b'\'').map(|e| e + 3).filter(|&l| l <= 12)
                } else {
                    let ch = std::str::from_utf8(&rest[1..rest.len().min(5)]).ok().or_else(|| {
                        (2..5).rev().find_map(|n| std::str::from_utf8(&rest[1..rest.len().min(n)]).ok())
                    });
                    ch.and_then(|s| s.chars().next()).map(|c| c.len_utf8() + 1).filter(|&l| rest.get(l) == Some(&b'\'')).map(|l| l + 1)
                };
                let end = len.map_or(i + 1, |l| i + l);
                if len.is_some() {
                    blank(&mut out, i, end);
                }
                i = end;
            } else {
                i += 1;
            }
        }
        out
    }

    #[derive(Clone, PartialEq)]
    enum Block {
        Fn(String),
        Loop,
        Test,
        Other,
    }

    fn has_word(s: &str, w: &str) -> bool {
        s.match_indices(w).any(|(at, _)| {
            let before = s[..at].chars().next_back();
            let after = s[at + w.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    }

    /// What a `{` opens, from the code before it (since the last `;`, `{` or `}`).
    fn block(head: &str) -> Block {
        let h = head.split_whitespace().collect::<Vec<_>>().join(" ");
        if (h.contains("#[cfg(test)]") && has_word(&h, "mod")) || (h.contains("#[test]") && has_word(&h, "fn")) {
            return Block::Test;
        }
        if h == "loop" || h.ends_with(" loop") || h.ends_with(":loop") || h.ends_with("|loop") || has_word(&h, "while") {
            return Block::Loop;
        }
        if let Some(at) = h.find("for ").filter(|&at| at == 0 || !h.as_bytes()[at - 1].is_ascii_alphanumeric()) {
            if let Some(range) = h[at..].split_once(" in ").map(|(_, r)| r.trim_start_matches('(')) {
                let lead = range.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).unwrap_or(range.len());
                if range[..lead].contains("..") || range[lead..].starts_with("..") {
                    return Block::Loop;
                }
            }
        }
        if let Some(at) = h.rfind("fn ").filter(|&at| at == 0 || !h.as_bytes()[at - 1].is_ascii_alphanumeric()) {
            let name: String = h[at + 3..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if !name.is_empty() {
                return Block::Fn(name);
            }
        }
        Block::Other
    }

    /// The functions in this file's text with a loop that waits on a timer, and each loop's line.
    fn timer_loops(text: &str) -> BTreeMap<String, Vec<usize>> {
        let code = code_only(text);
        let s = String::from_utf8_lossy(&code).into_owned();
        let b = s.as_bytes();
        let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut stack: Vec<(Block, usize)> = vec![];
        let (mut head, mut line) = (0, 1);
        let waits = ["sleep(", ".recv_timeout(", ".wait_timeout(", ".wait_timeout_while(", ".wait_timeout_until("];
        for i in 0..b.len() {
            match b[i] {
                b'\n' => line += 1,
                b';' => head = i + 1,
                b'{' => {
                    stack.push((block(&s[head..i]), line));
                    head = i + 1;
                }
                b'}' => {
                    stack.pop();
                    head = i + 1;
                }
                _ => {
                    let Some(w) = waits.iter().find(|w| b[i..].starts_with(w.as_bytes())) else { continue };
                    if *w == "sleep(" && (i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') || s[..i].trim_end().ends_with("fn")) {
                        continue;
                    }
                    if stack.iter().any(|(k, _)| *k == Block::Test) {
                        continue;
                    }
                    let f = stack.iter().rposition(|(k, _)| matches!(k, Block::Fn(_)));
                    // In a `while` condition (`while rx.recv_timeout(..).is_err() {`), its `{` is still ahead.
                    let in_condition = block(&s[head..i]) == Block::Loop;
                    let l = stack.iter().rposition(|(k, _)| *k == Block::Loop);
                    let at = if in_condition { Some(line) } else { l.filter(|&l| f.is_some_and(|f| l > f)).map(|l| stack[l].1) };
                    if let (Some(f), Some(at)) = (f, at) {
                        let Block::Fn(name) = &stack[f].0 else { unreachable!() };
                        let lines = found.entry(name.clone()).or_default();
                        if !lines.contains(&at) {
                            lines.push(at);
                        }
                    }
                }
            }
        }
        found
    }

    fn sources() -> Vec<(String, String)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((rel, std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// Each loop that waits on a timer has its reason in `LOOPS`, and each entry still names one.
    #[test]
    fn every_timer_loop_has_a_reason() {
        let mut bad = vec![];
        let mut seen = vec![];
        for (rel, text) in sources().iter().filter(|(rel, _)| rel != "waits.rs") {
            for (f, lines) in timer_loops(text) {
                seen.push((rel.clone(), f.clone()));
                if !LOOPS.iter().any(|(file, func, _)| file == rel && *func == f) {
                    bad.push(format!("{rel}:{}: a loop in {f} waits on a timer", lines[0]));
                }
            }
        }
        for (file, func, why) in LOOPS {
            if why.trim().is_empty() {
                bad.push(format!("LOOPS: ({file}, {func}) needs a reason"));
            } else if !seen.iter().any(|(r, f)| r == file && f == func) {
                bad.push(format!("LOOPS: ({file}, {func}) names no loop that waits on a timer any more: remove it"));
            }
        }
        assert!(
            bad.is_empty(),
            "wait for the event or the completion notice instead (a channel, a signal, a window or device notice, \
             a process's end), or add the loop to LOOPS in waits.rs with why no event can wake it:\n{}",
            bad.join("\n")
        );
    }

    #[test]
    fn the_scan_finds_timer_loops_only() {
        let text = r#"
fn polls() {
    // loop { sleep(x) } in a comment
    let s = "while { sleep( }";
    loop {
        std::thread::sleep(Duration::from_secs(5));
    }
}
fn retries() -> u8 {
    for attempt in 0..3 {
        thread::sleep(delay(attempt));
    }
    for item in items {
        thread::sleep(PACE);
    }
    let c = '{';
    while let Err(_) = rx.recv_timeout(TICK) {}
    0
}
fn once() {
    std::thread::sleep(Duration::from_millis(5));
}
fn sleep(ms: u64) {}
#[cfg(test)]
mod tests {
    fn waits() {
        loop {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
"#;
        let found = timer_loops(text);
        assert_eq!(found.keys().collect::<Vec<_>>(), ["polls", "retries"]);
        assert_eq!(found["polls"], [5]);
        assert_eq!(found["retries"], [10, 17]);
    }
}

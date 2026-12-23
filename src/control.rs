//! Pano marks when it takes the mouse and keyboard and when it hands them back (owner, Dec 23,
//! 2026), so you always know whose they are.
//!
//! A stretch of control starts with the first input Pano is about to send in a task: a click,
//! typing, a key press, switching windows. Looking at the screen, zooming and waiting don't count.
//! It ends when Pano moves on to its reply or to a question, when the task ends (finished, stopped
//! by Esc or by voice, an error), or when you take over. The fast player (player.rs) holds it from
//! its first input until it stops, so a game is one stretch however many keys it presses.
//!
//! Each start plays [`Sound::TakeControl`] and shows and says [`TAKE`]; each end plays
//! [`Sound::HandBack`] and shows and says [`BACK`]. When you took over (a key or a click),
//! engine.rs says "Stopped: you took over…" as before and nothing is added. With spoken replies
//! off, the line shows and the sound plays. While a stretch lasts, a ring goes round the inside of
//! the bubble (orb.rs `in_control`).

use crate::chime::Sound;
use crate::ui_state::UiHandle;
use crate::voice::Speak;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Shown and said when Pano takes the mouse and keyboard.
pub const TAKE: &str = "I'm using your mouse and keyboard now.";
/// Shown and said when it hands them back.
pub const BACK: &str = "You have your mouse and keyboard back.";

/// Why a stretch may end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Pano moves on to its reply (or a line such as "too many steps").
    Reply,
    /// Pano asks for a spoken yes.
    Asking,
    /// The fast player stopped.
    PlayerStopped,
    /// The task ended, however it ended.
    TaskEnded,
}

struct Task {
    ui: UiHandle,
    speak: Speak,
    cancel: Arc<AtomicBool>,
}

struct State {
    task: Option<Task>,
    /// Fast players running: while any is, only the task's end or the player's stopping ends the
    /// stretch.
    players: usize,
}

static STATE: Mutex<State> = Mutex::new(State { task: None, players: 0 });
/// Pano holds the mouse and keyboard now. Read on every input the fast player sends, so an atomic.
static HOLDING: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether Pano holds the mouse and keyboard now.
pub fn holding() -> bool {
    HOLDING.load(Ordering::SeqCst)
}

/// A task started (agent.rs `run_task`). A stretch held by the task it replaced carries on
/// without a sound: the new task starts where the old one was stopped.
pub fn begin(ui: &UiHandle, speak: &Speak, cancel: &Arc<AtomicBool>) {
    state().task = Some(Task { ui: ui.clone(), speak: speak.clone(), cancel: cancel.clone() });
}

/// A task ended: the stretch ends with it. A task that ends after a newer one started leaves the
/// newer one's stretch alone.
pub fn task_ended(cancel: &Arc<AtomicBool>) {
    let mine = state().task.as_ref().is_some_and(|t| Arc::ptr_eq(&t.cancel, cancel));
    if mine {
        end(End::TaskEnded);
        let mut s = state();
        if s.task.as_ref().is_some_and(|t| Arc::ptr_eq(&t.cancel, cancel)) {
            s.task = None;
        }
    }
}

/// Pano is about to send input for the running task (takeover.rs `hands_used`, on every input).
/// The first of a stretch plays the sound and shows and says [`TAKE`], and waits for the sound,
/// so the first click comes after it. Nothing happens outside a task, or once it was stopped.
pub fn taking() {
    if HOLDING.load(Ordering::SeqCst) {
        return;
    }
    let (ui, speak, cancel) = {
        let s = state();
        let Some(t) = s.task.as_ref() else { return };
        if t.cancel.load(Ordering::SeqCst) || crate::takeover::taking_over() || HOLDING.swap(true, Ordering::SeqCst) {
            return;
        }
        (t.ui.clone(), t.speak.clone(), t.cancel.clone())
    };
    crate::orb::in_control(true);
    ui.log("Pano is using the mouse and keyboard.");
    announce(Sound::TakeControl, TAKE, &ui, &speak, Some(&cancel));
}

/// The stretch ends, if one is held and `why` ends it. Says [`BACK`] unless you took over.
pub fn end(why: End) {
    let (ui, speak) = {
        let s = state();
        // The fast player is still pressing keys: its stopping ends the stretch.
        if !HOLDING.load(Ordering::SeqCst) || (matches!(why, End::Reply | End::Asking) && s.players > 0) {
            return;
        }
        if !HOLDING.swap(false, Ordering::SeqCst) {
            return;
        }
        crate::orb::in_control(false);
        // You took over: engine.rs says so, and nothing is added on top.
        if crate::takeover::taking_over() {
            return;
        }
        match s.task.as_ref() {
            Some(t) => (t.ui.clone(), t.speak.clone()),
            None => return,
        }
    };
    ui.log("Pano handed the mouse and keyboard back.");
    announce(Sound::HandBack, BACK, &ui, &speak, None);
}

/// The fast player started (player.rs): its first input starts a stretch, if none is held.
pub fn player_started() {
    state().players += 1;
}

/// The fast player stopped: the stretch ends once no player is left.
pub fn player_stopped() {
    let left = {
        let mut s = state();
        s.players = s.players.saturating_sub(1);
        s.players
    };
    if left == 0 {
        end(End::PlayerStopped);
    }
}

/// The running task was stopped (Esc, "stop", you took over): its input must not go ahead, even
/// input that waited for the take-control sound.
pub fn stopped() -> bool {
    state().task.as_ref().is_some_and(|t| t.cancel.load(Ordering::SeqCst))
}

/// The sound, then the line shown and said. Waits for the sound (`cancel` cuts the wait short),
/// so the line isn't said over it.
fn announce(sound: Sound, line: &str, ui: &UiHandle, speak: &Speak, cancel: Option<&AtomicBool>) {
    #[cfg(test)]
    {
        tests::record(sound);
        let _ = cancel;
    }
    #[cfg(not(test))]
    {
        use std::time::{Duration, Instant};
        let until = Instant::now() + crate::chime::play(sound) + Duration::from_millis(crate::chime::LEAD_MS as u64);
        while Instant::now() < until && !cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    ui.message(line);
    let _ = speak.send(line.to_string());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    static SOUNDS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    /// The tests here share the one stretch, so they take turns.
    static TURN: Mutex<()> = Mutex::new(());

    pub(super) fn record(sound: Sound) {
        SOUNDS.lock().unwrap_or_else(|e| e.into_inner()).push(match sound {
            Sound::TakeControl => "take",
            Sound::HandBack => "back",
            _ => "other",
        });
    }

    fn sounds() -> Vec<&'static str> {
        std::mem::take(&mut *SOUNDS.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// A fresh task, with nothing held.
    fn task() -> (Arc<AtomicBool>, crossbeam_channel::Receiver<String>) {
        let ui = UiHandle::new(eframe::egui::Context::default());
        let (speak, said) = crate::voice::test_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        HOLDING.store(false, Ordering::SeqCst);
        state().players = 0;
        crate::orb::in_control(false);
        begin(&ui, &speak, &cancel);
        sounds();
        (cancel, said)
    }

    fn lines(said: &crossbeam_channel::Receiver<String>) -> Vec<String> {
        said.try_iter().map(|l| l.split('\u{6}').next().unwrap_or_default().to_string()).collect()
    }

    /// One sound and line at each end of a stretch, however many inputs it holds; the ring
    /// follows the stretch.
    #[test]
    fn once_each_way_per_stretch() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (cancel, said) = task();
        // Read-only steps (a screenshot, a wait) send no input, so the reply marks nothing.
        end(End::Reply);
        assert!(sounds().is_empty() && !holding() && !crate::orb::read().control);
        for _ in 0..5 {
            taking();
        }
        assert_eq!(sounds(), ["take"]);
        assert!(holding() && crate::orb::read().control, "the ring shows while Pano holds them");
        assert_eq!(lines(&said), [TAKE]);
        // The reply ends it; the task's end adds nothing more.
        end(End::Reply);
        task_ended(&cancel);
        assert_eq!(sounds(), ["back"]);
        assert!(!holding() && !crate::orb::read().control);
        assert_eq!(lines(&said), [BACK]);
        // Two stretches in one task: input, a question, input again, the reply.
        let (cancel, _said) = task();
        taking();
        end(End::Asking);
        taking();
        taking();
        end(End::Reply);
        task_ended(&cancel);
        assert_eq!(sounds(), ["take", "back", "take", "back"]);
    }

    /// Esc or "stop", and an error, end the stretch with the hand-back when the task ends; no
    /// input goes ahead after the stop.
    #[test]
    fn a_stopped_task_hands_back() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (cancel, _said) = task();
        taking();
        cancel.store(true, Ordering::SeqCst);
        assert!(stopped(), "input waiting behind the sound doesn't go ahead");
        taking();
        task_ended(&cancel);
        assert_eq!(sounds(), ["take", "back"]);
        // An error ends the task the same way.
        let (cancel, _said) = task();
        taking();
        task_ended(&cancel);
        assert_eq!(sounds(), ["take", "back"]);
        // Outside any task, input marks nothing (the self-test's own clicks).
        state().task = None;
        taking();
        assert!(sounds().is_empty() && !holding());
    }

    /// You took over with a key or click: engine.rs's own line, and no hand-back on top.
    #[test]
    fn taking_over_doesnt_double_up() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let _k = crate::takeover::tests::TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (cancel, _said) = task();
        crate::takeover::task_started(&cancel);
        crate::takeover::hands_used();
        assert_eq!(sounds(), ["take"]);
        crate::takeover::tests::touch();
        assert!(crate::takeover::taking_over());
        task_ended(&cancel);
        assert!(sounds().is_empty(), "no hand-back after you took over");
        assert!(!holding() && !crate::orb::read().control, "the ring still goes");
        assert!(crate::takeover::task_ended(&cancel));
    }

    /// The fast player: once when it starts, once when it stops, whatever the task does between.
    #[test]
    fn the_fast_player_once_each_way() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (cancel, _said) = task();
        player_started();
        for _ in 0..50 {
            taking();
        }
        // The coach replies and asks meanwhile: the player still holds the keys.
        end(End::Reply);
        end(End::Asking);
        assert!(holding());
        player_stopped();
        assert!(!holding());
        task_ended(&cancel);
        assert_eq!(sounds(), ["take", "back"]);
    }
}

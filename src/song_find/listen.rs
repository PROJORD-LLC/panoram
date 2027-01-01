//! The listening window of a song lookup: a few seconds of what the computer plays (playback.rs,
//! already recorded, so the song playing as the person asks is there at once) or of the
//! microphone after the echo canceller (aec.rs: Pano's own sound and the computer's taken out),
//! for someone singing, humming or whistling, or a song on another device in the room.
//!
//! While the microphone's window is open the ears hand it what they hear instead of listening
//! for speech ([`take_mic`], ears.rs), so the tune isn't taken for words.

use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static OPEN: AtomicBool = AtomicBool::new(false);
static MIC: Mutex<Option<Sender<Vec<f32>>>> = Mutex::new(None);

/// The ears' sound while a window is open: true when it was taken (the ears then don't listen
/// for speech in it).
pub fn take_mic(chunk: &[f32]) -> bool {
    if !OPEN.load(Ordering::Relaxed) {
        return false;
    }
    if let Ok(m) = MIC.lock() {
        if let Some(tx) = m.as_ref() {
            let _ = tx.send(chunk.to_vec());
            return true;
        }
    }
    false
}

/// Closes the window however the listening ends.
struct Window;

impl Drop for Window {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::Relaxed);
        if let Ok(mut m) = MIC.lock() {
            *m = None;
        }
    }
}

/// `secs` of the microphone from now, at the ears' rate (aec.rs `OUT_RATE`). Less when the
/// microphone isn't heard (none, or the ears not running): the window still ends on time.
pub fn microphone(secs: f32) -> Vec<f32> {
    let rate = crate::aec::OUT_RATE;
    let want = (secs * rate as f32) as usize;
    let (tx, rx) = crossbeam_channel::unbounded();
    if let Ok(mut m) = MIC.lock() {
        *m = Some(tx);
    }
    OPEN.store(true, Ordering::Relaxed);
    let _window = Window;
    let end = Instant::now() + Duration::from_secs_f32(secs);
    let mut got = Vec::with_capacity(want);
    while got.len() < want {
        match rx.recv_deadline(end) {
            Ok(chunk) => got.extend(chunk),
            Err(_) => break,
        }
    }
    got.truncate(want);
    got
}

/// The last `secs` the computer played, and its rate; None where Panoram can't record the
/// speakers (playback.rs says where).
pub fn computer(secs: f32) -> Option<(Vec<f32>, usize)> {
    let pb = crate::playback::shared()?;
    let now = Instant::now();
    let x = pb.between(now - Duration::from_secs_f32(secs), now);
    Some((x, pb.rate()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One window at a time: the tests share it.
    static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn the_window_takes_the_ears_sound_only_while_open() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!take_mic(&[0.1; 10]));
        let t = std::thread::spawn(|| microphone(0.5));
        // The ears' chunks, as they come, until the window has what it needs.
        let started = Instant::now();
        let mut taken = 0;
        while taken < 4 && started.elapsed() < Duration::from_secs(5) {
            if take_mic(&vec![0.2; crate::aec::OUT_RATE / 8]) {
                taken += 1;
            } else {
                std::thread::yield_now();
            }
        }
        let got = t.join().unwrap();
        assert_eq!(got.len(), crate::aec::OUT_RATE / 2);
        assert!(!take_mic(&[0.1; 10]), "closed once it has the sound");
    }

    #[test]
    fn a_silent_microphone_ends_on_time() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let t = Instant::now();
        assert!(microphone(0.3).is_empty());
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(!take_mic(&[0.1; 10]));
    }
}

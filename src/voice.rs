//! Spoken confirmations through the OS text-to-speech engine. While speaking, the microphone is
//! muted so the assistant never transcribes (and obeys) its own voice.

use crossbeam_channel::{RecvTimeoutError, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn spawn(running: Arc<AtomicBool>, muted: Arc<AtomicBool>) -> Sender<String> {
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || {
            let mut tts = tts::Tts::default().ok();
            while running.load(Ordering::Relaxed) {
                let text = match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(t) => t,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let Some(engine) = tts.as_mut() else { continue };
                muted.store(true, Ordering::Relaxed);
                if engine.speak(text, true).is_ok() {
                    std::thread::sleep(Duration::from_millis(250));
                    let start = Instant::now();
                    while engine.is_speaking().unwrap_or(false)
                        && start.elapsed() < Duration::from_secs(30)
                        && running.load(Ordering::Relaxed)
                    {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                // Let the room echo die down before listening again.
                std::thread::sleep(Duration::from_millis(350));
                muted.store(false, Ordering::Relaxed);
            }
            if let Some(engine) = tts.as_mut() {
                let _ = engine.stop();
            }
            muted.store(false, Ordering::Relaxed);
        })
        .expect("spawn voice thread");
    tx
}

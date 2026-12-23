//! Safe listening: keeps sound at a safe level without changing how it sounds. On by default;
//! turned off and on by voice (the main model's [`TOOL`]) or from the tray icon's menu.
//! docs/safe-listening.md has the research behind the numbers and what a computer can and can't
//! know about how loud sound is at the ear.
//!
//! - **Panoram's own sound** passes through a [`Guard`] (guard.rs) on its way to the speakers:
//!   one steady gain from the clip's measured loudness, a hold on sudden extreme jumps, and a
//!   true-peak limiter for peaks that would clip. It only ever lowers. Every output stream must
//!   use one (`every_output_is_guarded` fails otherwise), so a new sound can't skip it.
//! - **Other apps' sound** is measured from what the speakers play (apps.rs), in memory only,
//!   and an app that stays far above the target, or jumps suddenly, has its own volume slider
//!   lowered gently and put back afterwards. A slider the person turns back up is left alone for
//!   the rest of that app's session.
//!
//! Audio is analysed in memory as it plays: no sound is recorded, kept or sent.

pub mod apps;
mod guard;
pub mod meter;

pub use guard::{Guard, Steady};

use std::sync::atomic::{AtomicU8, Ordering};

/// The loudness Panoram keeps sound at or under, in LUFS: the owner's middle ground (Dec 23,
/// 2026) between AES77-2023's -16 for music streaming and Spotify's and YouTube's -14. Louder
/// sound is lowered to it; quieter sound is never raised.
pub const TARGET: f64 = -15.0;
/// Sound measured more than this many LU over the target is lowered. Within it, nothing changes
/// (Spotify's and YouTube's -14 LUFS sit inside it).
pub const TOLERANCE: f64 = 2.0;
/// The most Panoram lowers anything by, dB.
pub const MAX_CUT: f64 = 24.0;
/// A jump is a rise of more than this many LU over the three seconds before...
pub const JUMP_RISE: f64 = 20.0;
/// ...that also goes past this loudness (measured over the 5 ms about to play), LUFS: 10 LU over the target,
/// about as loud as the loudest moments of a loudly mastered song.
pub const JUMP_FLOOR: f64 = TARGET + 10.0;
/// The most a louder level class (an alert, such as the timer's ring) may sit above the target,
/// dB ([`Guard::allow_louder`]).
#[allow(dead_code)] // for the alert class (chime.rs), landing separately
pub const ALERT_HEADROOM: f64 = 6.0;
/// The true-peak limiter's ceiling, dBTP: peaks above it would clip in the speakers' converter
/// or the system's resampler (0.5 dB of room for the latter).
pub const CEILING_DBTP: f32 = -0.5;

/// The cut, in dB (0 or less), for sound measured at `lufs`.
pub fn cut_for(lufs: f64) -> f64 {
    if lufs > TARGET + TOLERANCE { (TARGET - lufs).max(-MAX_CUT) } else { 0.0 }
}

/// 0 not read yet, 1 on, 2 off.
static ON: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
thread_local! {
    static TEST_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Sets it on or off for this test thread only.
#[cfg(test)]
pub fn set_for_test(on: bool) {
    TEST_ON.with(|t| t.set(Some(on)));
}

/// Whether safe listening is on (it is unless the person turned it off).
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ON.with(|t| t.get()) {
        return on;
    }
    match ON.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = !crate::profile::safe_listening_off();
            ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// Turns it on or off, and remembers that on this computer. Other apps' volumes Panoram lowered
/// go back as it turns off.
pub fn set(on: bool) {
    ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
    crate::profile::set_safe_listening_off(!on);
    if !on {
        apps::restore_all();
    }
    crate::tray::refresh();
}

/// Milliseconds since Panoram started (a clock for "when did that last happen").
pub(crate) fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Measures a clip's whole sound before it plays: its gated loudness and true peak. None when it
/// has no sound, is silent, or takes longer than `budget` to read (it's then measured as it
/// plays instead).
pub fn measure_clip(path: &std::path::Path, budget: std::time::Duration) -> Option<meter::Measured> {
    use crate::clip::decode::{self, Packet};
    let started = std::time::Instant::now();
    let mut dec = decode::open(path).ok()?;
    let (rate, ch) = dec.info().audio?;
    let mut m = meter::Measure::new(rate, ch as usize);
    loop {
        if started.elapsed() > budget {
            return None;
        }
        match dec.next() {
            Ok(Some(Packet::Audio { samples, .. })) => m.push(&samples),
            Ok(Some(Packet::Video(_))) => {}
            Ok(None) => break,
            Err(_) => return None,
        }
    }
    m.finish()
}

// ───────────────────────────── The main model's switch ─────────────────────────────

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until
/// then (projord-ai `python -m describe safe_listening`).
pub const TOOL: &str = "safe_listening";

/// Descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The tool's input: on or off. Kept to types: words describing it steer the model.
pub fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": { "on": { "type": "boolean" } },
        "required": ["on"]
    })
}

/// Carries out the tool call; the result for the model.
pub fn call(input: &serde_json::Value) -> Result<String, String> {
    let on = input["on"].as_bool().ok_or("safe_listening: missing `on` (true or false)")?;
    set(on);
    Ok(if on { "Safe listening is on." } else { "Safe listening is off." }.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_only_what_is_far_over() {
        assert_eq!(cut_for(-23.0), 0.0);
        assert_eq!(cut_for(-14.0), 0.0);
        assert!((cut_for(-8.0) + 7.0).abs() < 1e-9);
        assert_eq!(cut_for(20.0), -MAX_CUT);
    }

    /// The rule: every place that opens the speakers passes its sound through a Guard. A new
    /// sound (a widget's, a game's) that opens its own output fails here until it does.
    #[test]
    fn every_output_is_guarded() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut unguarded = vec![];
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            // Opening the speakers for output, outside this module and tests.
            let opens = text.lines().filter(|l| l.contains("build_output_stream(")).count();
            if opens == 0 || f.components().any(|c| c.as_os_str() == "safe_listening") {
                continue;
            }
            let guarded = text.matches("guard.next(").count();
            if guarded < opens {
                unguarded.push(format!("{} ({opens} outputs, {guarded} guarded)", f.display()));
            }
        }
        assert!(unguarded.is_empty(), "sound that skips safe listening (pass each sample through safe_listening::Guard::next): {unguarded:?}");
    }

    /// Null test (run by hand): `PANORAM_NULL_DIR=<folder of recordings> cargo test --profile
    /// quick null_test -- --ignored --nocapture`. Each recording is measured whole, played through
    /// the guard with its gain, and the output compared with the input times that gain: what's
    /// left is anything the guard did besides the gain. Also times the guard.
    #[test]
    #[ignore]
    fn null_test() {
        use crate::clip::decode::{self, Packet};
        set_for_test(true);
        let dir = std::env::var("PANORAM_NULL_DIR").expect("PANORAM_NULL_DIR");
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        println!("| Recording | Length | Loudness | True peak | Gain | Largest difference | Limiter | Jump guard | Measuring | Guard per second of sound |");
        println!("|---|---|---|---|---|---|---|---|---|---|");
        for f in files {
            let mut dec = decode::open(&f).unwrap();
            let (rate, ch) = dec.info().audio.unwrap();
            let ch = ch as usize;
            let mut x = vec![];
            while let Ok(Some(p)) = dec.next() {
                if let Packet::Audio { samples, .. } = p {
                    x.extend(samples);
                }
            }
            let t = std::time::Instant::now();
            let m = measure_clip(&f, std::time::Duration::from_secs(600)).unwrap();
            let measuring = t.elapsed();
            let gain_db = cut_for(m.lufs) as f32;
            let steady = Steady::new();
            steady.set(gain_db);
            let mut g = Guard::new(rate, ch).measured(steady);
            let mut y = x.clone();
            let t = std::time::Instant::now();
            for part in y.chunks_mut(480 * ch) {
                g.process(part);
            }
            let took = t.elapsed();
            let k = 10f32.powf(gain_db / 20.0);
            let la = g.delay() * ch;
            let worst = y[la..].iter().zip(&x).map(|(a, b)| (a - b * k).abs()).fold(0f32, f32::max);
            let secs = x.len() as f64 / ch as f64 / rate as f64;
            println!(
                "| {} | {:.0} s | {:.1} LUFS | {:.1} dBTP | {:.1} dB | {} | {} frames | {} frames | {:.2} s | {:.3} ms |",
                f.file_name().unwrap().to_string_lossy(),
                secs,
                m.lufs,
                20.0 * m.true_peak.log10(),
                gain_db,
                if worst > 0.0 { format!("{:.1} dBFS", 20.0 * worst.log10()) } else { "none (bit-exact)".into() },
                g.stats.limited,
                g.stats.jumped,
                measuring.as_secs_f64(),
                took.as_secs_f64() * 1000.0 / secs,
            );
        }
    }
}

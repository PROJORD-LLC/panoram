//! The speakers and microphones: every audio device Panoram opens comes from here, never from
//! `cpal::default_host()` elsewhere (`tests::every_device_is_here` fails otherwise).
//!
//! Under `cargo test` there are none: each call returns no device, as on a computer without
//! speakers or a microphone, so no test plays a sound or listens (Dec 23, 2026: a test run played
//! solitaire's card cascade on the owner's speakers with Panoram closed). Tests of audio work on
//! samples in memory.

#[cfg(not(test))]
use cpal::traits::HostTrait;

/// The default speakers.
pub fn output() -> Option<cpal::Device> {
    #[cfg(test)]
    return None;
    #[cfg(not(test))]
    cpal::default_host().default_output_device()
}

/// The default microphone.
pub fn input() -> Option<cpal::Device> {
    #[cfg(test)]
    return None;
    #[cfg(not(test))]
    cpal::default_host().default_input_device()
}

/// Every input device (on Linux, the speakers' monitor is one: playback.rs).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub fn inputs() -> Vec<cpal::Device> {
    #[cfg(test)]
    return Vec::new();
    #[cfg(not(test))]
    cpal::default_host().input_devices().map(|d| d.collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Under tests there's no device to open.
    #[test]
    fn no_device_under_tests() {
        assert!(super::output().is_none() && super::input().is_none() && super::inputs().is_empty());
    }

    /// No code opens an audio device except through this file.
    #[test]
    fn every_device_is_here() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if rel == "audio_devices.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, line) in text.lines().enumerate() {
                    for pat in ["default_host(", "host_from_id(", "available_hosts(", "default_output_device(", "default_input_device(", "output_devices(", ".input_devices("] {
                        if line.contains(pat) {
                            bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "open audio devices through audio_devices.rs, so tests open none:\n{}", bad.join("\n"));
    }
}

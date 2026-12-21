//! Thinning a clip before it's sent. The Training Program captures every new picture the screen
//! shows, up to the monitor's refresh rate (meta.json's "fps"); what's sent keeps every frame
//! around busy moments and about 20 a second elsewhere.
//!
//! A moment is busy when the keys or mouse buttons held change, something is pressed, or the mouse
//! moves fast. Every frame from half a second before it to a quarter second after is kept, so the
//! trainer sees what led up to it. Inputs of the frames left out (mouse movement, the wheel, what
//! was pressed) go to the next frame kept, so nothing the player did is lost, and so do who made
//! them ("actor") and whether the person was correcting Pano ("correction").
//!
//! A clip's detail squares (detail.h264, one per frame) are thinned the same way.
//!
//! The thinned files are written next to the originals, sealed for Projord (lock.rs) as they're
//! written, and swapped in at the end, with meta.json last (tester.rs `prepare`). The originals are
//! read with the clip's key, which is held in memory only.

use anyhow::{anyhow, bail, Result};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode};
use openh264::OpenH264API;
use serde_json::{json, Value};
use crate::lock::{read_file, FileOut, To};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The calm rate: a frame is kept when this long has passed since the last kept one.
const CALM_MS: f64 = 45.0;
/// Around a busy moment, every frame from this long before to this long after is kept.
const BEFORE_MS: f64 = 500.0;
const AFTER_MS: f64 = 250.0;
/// Mouse movement this fast (counts per 50 ms, the trainer's unit) makes a moment busy.
const FAST_MOUSE: f64 = 24.0;

/// Which rows to keep, from the rows alone (gap lines are None).
fn keep_mask(rows: &[Option<Value>]) -> (Vec<bool>, u64) {
    let frames: Vec<(usize, &Value)> = rows.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|r| (i, r))).collect();
    let t = |r: &Value| r["t"].as_f64().unwrap_or(0.0);
    let held = |r: &Value| {
        // Buttons are told apart from keys: the arrow key and the mouse button are both "left".
        let mut v: Vec<String> = ["keys", "buttons"]
            .iter()
            .flat_map(|k| r[*k].as_array().cloned().unwrap_or_default().into_iter().map(move |x| (k, x)))
            .filter_map(|(k, x)| x.as_str().map(|s| format!("{k}:{s}")))
            .collect();
        v.sort();
        v
    };
    // Busy moments, and where each segment (between gaps) starts.
    let mut busy_t = vec![];
    let mut starts = vec![false; rows.len()];
    let mut prev: Option<(f64, Vec<String>)> = None;
    let mut after_gap = true;
    for (i, row) in rows.iter().enumerate() {
        let Some(r) = row else {
            after_gap = true;
            continue;
        };
        starts[i] = after_gap;
        let (now, h) = (t(r), held(r));
        if !after_gap {
            let (pt, ph) = prev.as_ref().map(|(a, b)| (*a, b.clone())).unwrap_or((now, h.clone()));
            let dt = (now - pt).clamp(10.0, 500.0);
            let speed = r["dx"].as_f64().unwrap_or(0.0).abs().max(r["dy"].as_f64().unwrap_or(0.0).abs()) * 50.0 / dt;
            let pressed = r["pressed"].as_array().is_some_and(|p| !p.is_empty());
            if h != ph || pressed || speed >= FAST_MOUSE {
                busy_t.push(now);
            }
        }
        prev = Some((now, h));
        after_gap = false;
    }
    let mut keep = vec![false; rows.len()];
    let (mut last_kept, mut b, mut busy_kept) = (f64::NEG_INFINITY, 0usize, 0u64);
    for &(i, r) in &frames {
        let now = t(r);
        while b < busy_t.len() && busy_t[b] + AFTER_MS < now {
            b += 1;
        }
        let busy = b < busy_t.len() && busy_t[b] - BEFORE_MS <= now;
        if starts[i] {
            last_kept = f64::NEG_INFINITY;
        }
        if busy || starts[i] || now - last_kept >= CALM_MS {
            keep[i] = true;
            last_kept = now;
            busy_kept += busy as u64;
        }
    }
    (keep, busy_kept)
}

/// Who acted in a frame (crate::actor): its "actors" when there were several, else its "actor".
fn actors_of(r: &Value) -> Vec<String> {
    match r["actors"].as_array() {
        Some(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        None => r["actor"].as_str().map(|a| vec![a.to_string()]).unwrap_or_default(),
    }
}

fn set_actors(out: &mut Value, who: &[String]) {
    if let [one] = who {
        out["actor"] = json!(one);
        if let Some(o) = out.as_object_mut() {
            o.remove("actors");
        }
    } else {
        out["actor"] = json!("mixed");
        out["actors"] = json!(who);
    }
}

fn encoder(bitrate: u32, kept_fps: f64, capture_fps: f64) -> Result<Encoder> {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps((bitrate as f64 * (kept_fps / 20.0).max(1.0)) as u32))
        .max_frame_rate(FrameRate::from_hz(capture_fps as f32))
        .rate_control_mode(RateControlMode::Quality)
        .skip_frames(false);
    Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| anyhow!("video encoder: {e}"))
}

/// Thins a plain clip in `dir` in place, unless that's done already (tests). Returns frames before
/// and after.
#[cfg(test)]
pub fn thin(dir: &Path, bitrate: u32, detail_bitrate: u32) -> Result<Option<(u64, u64)>> {
    if dir.join("meta.thin.json").exists() {
        finish(dir)?;
        return Ok(None);
    }
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json"))?)?;
    if meta.get("thinned").is_some() {
        return Ok(None);
    }
    let (meta, before, after) = thin_to(dir, &meta, bitrate, detail_bitrate, None, &To::Plain, &AtomicBool::new(false))?;
    std::fs::write(dir.join("meta.thin.json"), serde_json::to_string_pretty(&meta)?)?;
    finish(dir)?;
    Ok(Some((before, after)))
}

/// Thins the clip in `dir`, whose files are locked with `key` (or plain, from before locking),
/// into `*.thin.*` files written as `to` says. Returns the new meta.json (not written: the caller
/// writes it last) and frames before and after. Stops early, with an error, once `stop` is set.
/// `bitrate` and `detail_bitrate` are for about 20 frames a second, raised when more are kept.
pub fn thin_to(dir: &Path, meta: &Value, bitrate: u32, detail_bitrate: u32, key: Option<&[u8; 32]>, to: &To, stop: &AtomicBool) -> Result<(Value, u64, u64)> {
    let mut meta = meta.clone();
    // Clips from before capture followed the screen say 40.
    let capture_fps = meta["fps"].as_f64().filter(|f| *f > 0.0).unwrap_or(40.0);
    let rows: Vec<Option<Value>> = String::from_utf8(read_file(&dir.join("frames.jsonl"), key)?)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).ok().filter(|v| v["gap"] != true))
        .collect();
    let (keep, busy_kept) = keep_mask(&rows);
    let captured = rows.iter().filter(|r| r.is_some()).count() as u64;
    let kept = keep.iter().filter(|k| **k).count() as u64;
    let seconds = meta["seconds_recorded"].as_f64().unwrap_or(captured as f64 / capture_fps).max(1.0);
    let kept_fps = kept as f64 / seconds;

    // The video, re-encoded with only the kept frames.
    let stream = read_file(&dir.join("video.h264"), key)?;
    let mut dec = openh264::decoder::Decoder::new().map_err(|e| anyhow!("video decoder: {e}"))?;
    let mut enc = encoder(bitrate, kept_fps, capture_fps)?;
    let mut video = FileOut::create(&dir.join("video.thin.h264"), to)?;
    // The detail squares, decoded in step with the frames.
    let squares = match dir.join("detail.h264").exists() {
        true => Some(read_file(&dir.join("detail.h264"), key)?),
        false => None,
    };
    let mut detail = match &squares {
        Some(bytes) => Some((
            openh264::nal_units(bytes),
            openh264::decoder::Decoder::new().map_err(|e| anyhow!("video decoder: {e}"))?,
            encoder(detail_bitrate, kept_fps, capture_fps)?,
            FileOut::create(&dir.join("detail.thin.h264"), to)?,
        )),
        None => None,
    };
    let mut lines = FileOut::create(&dir.join("frames.thin.jsonl"), to)?;

    // Row indexes of the frames, in video order.
    let order: Vec<usize> = rows.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|_| i)).collect();
    let mut picture = 0usize;
    let mut written = 0u64;
    // Inputs of frames left out since the last kept one.
    let (mut dx, mut dy, mut wheel, mut pressed) = (0i64, 0i64, 0i64, Vec::<Value>::new());
    // Who made those inputs, and the correction they were part of.
    let (mut folded, mut correction) = (Vec::<String>::new(), Value::Null);
    let mut gap_before = vec![false; rows.len()];
    let mut g = false;
    for (i, r) in rows.iter().enumerate() {
        if r.is_none() {
            g = true;
        } else {
            gap_before[i] = g;
            g = false;
        }
    }
    let mut pending_gap: Option<Value> = None;
    for nal in openh264::nal_units(&stream) {
        if stop.load(Ordering::Relaxed) {
            bail!("Panoram is closing");
        }
        let Ok(Some(pic)) = dec.decode(nal) else { continue };
        let Some(&i) = order.get(picture) else { break };
        picture += 1;
        let r = rows[i].as_ref().expect("a frame row");
        if gap_before[i] {
            // What was left out before a gap belongs to frames before it.
            (dx, dy, wheel) = (0, 0, 0);
            pressed.clear();
            folded.clear();
            correction = Value::Null;
            pending_gap = Some(json!({ "gap": true, "t": r["t"] }));
        }
        let rdx = r["dx"].as_i64().unwrap_or(0);
        let rdy = r["dy"].as_i64().unwrap_or(0);
        let rwheel = r["wheel"].as_i64().unwrap_or(0);
        let rpressed = r["pressed"].as_array().cloned().unwrap_or_default();
        if let Some(gap) = pending_gap.as_ref().filter(|_| keep[i]) {
            if written > 0 {
                writeln!(lines, "{gap}")?;
                enc.force_intra_frame();
                if let Some((_, _, denc, _)) = detail.as_mut() {
                    denc.force_intra_frame();
                }
            }
            pending_gap = None;
        }
        // This frame's square: decoded either way, to stay in step; written if the frame is kept.
        if let Some((nals, ddec, denc, dout)) = detail.as_mut() {
            loop {
                let Some(nal) = nals.next() else { bail!("detail.h264 has fewer pictures than video.h264") };
                if let Ok(Some(sq)) = ddec.decode(nal) {
                    if keep[i] {
                        let encoded = denc.encode(&sq).map_err(|e| anyhow!("video encoder: {e}"))?;
                        dout.write_all(&encoded.to_vec())?;
                    }
                    break;
                }
            }
        }
        if !keep[i] {
            if rdx != 0 || rdy != 0 || rwheel != 0 || !rpressed.is_empty() {
                for a in actors_of(r) {
                    if !folded.contains(&a) {
                        folded.push(a);
                    }
                }
                if correction.is_null() {
                    correction = r["correction"].clone();
                }
            }
            dx += rdx;
            dy += rdy;
            wheel += rwheel;
            for p in rpressed {
                if !pressed.contains(&p) {
                    pressed.push(p);
                }
            }
            continue;
        }
        let encoded = enc.encode(&pic).map_err(|e| anyhow!("video encoder: {e}"))?;
        video.write_all(&encoded.to_vec())?;
        let mut out = r.clone();
        out["i"] = json!(written);
        out["dx"] = json!(dx + rdx);
        out["dy"] = json!(dy + rdy);
        out["wheel"] = json!(wheel + rwheel);
        for p in rpressed {
            if !pressed.contains(&p) {
                pressed.push(p);
            }
        }
        out["pressed"] = Value::Array(std::mem::take(&mut pressed));
        if !folded.is_empty() && r.get("actor").is_some() {
            let mut who = actors_of(r);
            for a in folded.drain(..) {
                if !who.contains(&a) {
                    who.push(a);
                }
            }
            set_actors(&mut out, &who);
        }
        folded.clear();
        if out.get("correction").is_none() && !correction.is_null() {
            out["correction"] = std::mem::take(&mut correction);
        }
        correction = Value::Null;
        (dx, dy, wheel) = (0, 0, 0);
        writeln!(lines, "{out}")?;
        written += 1;
    }
    video.finish()?;
    lines.finish()?;
    if let Some((_, _, _, dout)) = detail.take() {
        dout.finish()?;
    }

    meta["frames"] = json!(written);
    meta["fps_kept"] = json!((written as f64 / seconds * 10.0).round() / 10.0);
    meta["thinned"] = json!({
        "captured_frames": captured,
        "captured_fps": capture_fps,
        "busy_frames": busy_kept,
    });
    Ok((meta, captured, written))
}

/// Swaps the thinned files in, meta.json last.
pub fn finish(dir: &Path) -> Result<()> {
    for (from, to) in [
        ("video.thin.h264", "video.h264"),
        ("detail.thin.h264", "detail.h264"),
        ("frames.thin.jsonl", "frames.jsonl"),
        ("keyframes.thin.bin", "keyframes.bin"),
        ("meta.thin.json", "meta.json"),
    ] {
        if dir.join(from).exists() {
            std::fs::rename(dir.join(from), dir.join(to))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(t: f64, keys: &[&str], dx: i64) -> Option<Value> {
        Some(json!({ "t": t, "keys": keys, "buttons": [], "pressed": [], "dx": dx, "dy": 0, "wheel": 0 }))
    }

    #[test]
    fn calm_is_halved_and_busy_kept() {
        // 40 a second (a 40 Hz monitor), calm for 2 s, a key goes down at 2 s, calm again.
        let mut rows = vec![];
        for i in 0..160 {
            let t = i as f64 * 25.0;
            rows.push(row(t, if (2000.0..2100.0).contains(&t) { &["a"] } else { &[] }, 0));
        }
        let (keep, _) = keep_mask(&rows);
        let kept_at = |a: f64, b: f64| (0..160).filter(|&i| keep[i] && (a..b).contains(&(i as f64 * 25.0))).count();
        assert_eq!(kept_at(0.0, 1000.0), 20, "calm: about 20 a second");
        assert_eq!(kept_at(1500.0, 2350.0), 34, "around the press: every frame");
    }

    #[test]
    fn gap_starts_are_kept() {
        let rows = vec![row(0.0, &[], 0), row(25.0, &[], 0), None, row(5000.0, &[], 0), row(5025.0, &[], 0)];
        let (keep, _) = keep_mask(&rows);
        assert_eq!(keep, vec![true, false, false, true, false]);
    }

    /// A real clip through the encoder, thinned, decoded again: frames and lines must still pair up.
    /// `PANORAM_THIN_DIR` keeps it there (to load it in the trainer). `cargo test --release thin -- --ignored`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_clip() {
        let dir = std::env::var("PANORAM_THIN_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("panoram-thin-test"));
        let _ = std::fs::remove_dir_all(&dir);
        let (w, h) = (256u32, 144u32);
        let mut clip = crate::recorder::Clip::create_at(&dir, w, h, 320_000, 40.0).unwrap().with_detail(&dir, 128, 160_000).unwrap();
        let n = 400; // 10 s at 40 a second
        for i in 0..n {
            if i == 200 {
                clip.gap();
            }
            let rgb: Vec<u8> = (0..w * h).flat_map(|p| [((p % w + i * 3) % 256) as u8, ((p / w + i) % 256) as u8, (i % 256) as u8]).collect();
            let sq: Vec<u8> = (0..128 * 128).flat_map(|p| [(p % 128) as u8, (i % 256) as u8, 200]).collect();
            clip.add_with(&rgb, Some((&sq, [0.5, 0.5])), &Default::default(), None).unwrap();
        }
        clip.finish().unwrap();
        // Inputs: a key held from 3 s to 3.5 s, a tap at 8 s, mouse movement throughout.
        let text = std::fs::read_to_string(dir.join("frames.jsonl")).unwrap();
        let mut frame = 0;
        let lines: Vec<String> = text
            .lines()
            .map(|l| {
                let mut v: Value = serde_json::from_str(l).unwrap();
                let t = frame as f64 * 25.0;
                v["t"] = json!(t);
                if v["gap"] == true {
                    return v.to_string();
                }
                v["keys"] = json!(if (3000.0..3500.0).contains(&t) { vec!["d"] } else { vec![] });
                v["pressed"] = json!(if t == 8000.0 { vec!["space"] } else { vec![] });
                v["dx"] = json!(2);
                frame += 1;
                v.to_string()
            })
            .collect();
        std::fs::write(dir.join("frames.jsonl"), lines.join("\n") + "\n").unwrap();
        std::fs::write(dir.join("meta.json"), json!({ "program": "thin-test", "seconds_recorded": 10.0, "fps": 40.0 }).to_string()).unwrap();

        let (before, after) = thin(&dir, 160_000, 80_000).unwrap().unwrap();
        assert_eq!(before, n as u64);
        assert!(after > 200 && after < 300, "kept {after}");
        // Thinning again does nothing.
        assert!(thin(&dir, 160_000, 80_000).unwrap().is_none());
        // Every kept line has its picture, and movement adds up.
        let rows: Vec<Value> = std::fs::read_to_string(dir.join("frames.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let frames: Vec<&Value> = rows.iter().filter(|r| r["gap"] != true).collect();
        assert_eq!(frames.len() as u64, after);
        assert_eq!(rows.iter().filter(|r| r["gap"] == true).count(), 1);
        let stream = std::fs::read(dir.join("video.h264")).unwrap();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let pictures = openh264::nal_units(&stream).filter(|nal| matches!(dec.decode(nal), Ok(Some(_)))).count();
        assert_eq!(pictures as u64, after);
        let squares = std::fs::read(dir.join("detail.h264")).unwrap();
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let count = openh264::nal_units(&squares).filter(|nal| matches!(dec.decode(nal), Ok(Some(_)))).count();
        assert_eq!(count as u64, after, "a square for every kept frame");
        assert!(frames.iter().all(|r| r["detail"] == json!([0.5, 0.5])));
        let moved: i64 = frames.iter().map(|r| r["dx"].as_i64().unwrap()).sum();
        // All movement is kept except what came before the gap after the last frame kept there.
        assert!(moved >= 2 * (n as i64) - 4, "movement {moved}");
        assert!(frames.iter().any(|r| r["pressed"].as_array().unwrap().iter().any(|p| p == "space")));
        let meta: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["frames"], json!(after));
        println!("kept {after} of {before} frames; meta {meta}");
    }

    #[test]
    fn fast_mouse_is_busy() {
        let rows: Vec<_> = (0..40).map(|i| row(i as f64 * 25.0, &[], if i == 20 { 30 } else { 0 })).collect();
        let (keep, busy) = keep_mask(&rows);
        assert!(busy > 0);
        assert!(keep[19] && keep[20] && keep[21]);
    }
}

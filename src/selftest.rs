//! `panoram --self-test [speech.wav]`: checks the local pieces without moving the mouse or calling
//! any AI service. Screen capture, the change detector, key parsing, the mel filterbank, and
//! (with a WAV file) local Whisper transcription.

use crate::ui_state::UiHandle;
use crate::{hands, screen, whisper};
use anyhow::{bail, Context, Result};
use std::time::Instant;

pub fn run(wav: Option<String>) -> Result<()> {
    println!("Panoram self-test");
    overlay_check()?;
    pointer_check();

    let t = Instant::now();
    let shot = screen::capture()?;
    println!(
        "  screen: {}x{} physical -> {}x{} for the model (scale {:.3}), {} KB PNG, {:?}",
        shot.full.width(),
        shot.full.height(),
        shot.width,
        shot.height,
        shot.scale,
        shot.png_b64.len() * 3 / 4 / 1024,
        t.elapsed()
    );
    let z = screen::zoom(&shot, [0, 0, (shot.width / 4) as i64, (shot.height / 4) as i64])?;
    println!("  zoom: top-left quarter -> {} KB PNG", z.len() * 3 / 4 / 1024);

    for combo in ["ctrl+shift+t", "Return", "alt+Tab", "super", "Page_Down", "F5", "a"] {
        let keys = hands::parse_combo(combo)?;
        println!("  key {combo:?} -> {keys:?}");
    }
    let a = hands::parse("left_click", &serde_json::json!({"coordinate": [10, 20], "text": "ctrl"}))?;
    println!("  action: {}", a.describe());

    let f = whisper::mel_filters(80, 400, 16000);
    let row_sums: Vec<f32> = f.chunks(201).map(|r| r.iter().sum()).collect();
    println!(
        "  mel filters: {} values, row 0 peak {:.5}, every row non-empty: {}",
        f.len(),
        f[..201].iter().cloned().fold(0.0, f32::max),
        row_sums.iter().all(|s| *s > 0.0)
    );

    let Some(path) = wav else {
        println!("  (pass a 16-bit PCM WAV file to also test speech recognition)");
        return Ok(());
    };
    let (pcm, rate) = read_wav(&path)?;
    println!("  wav: {:.1}s at {rate} Hz", pcm.len() as f32 / rate as f32);
    let pcm16: Vec<f32> = if rate == 16_000 {
        pcm
    } else {
        let ratio = rate as f64 / 16_000.0;
        (0..(pcm.len() as f64 / ratio) as usize)
            .map(|i| pcm[((i as f64 * ratio) as usize).min(pcm.len() - 1)])
            .collect()
    };
    // Stretches of 30 ms with a voice's pitch: the on-screen bubble shows from 4 (ears.rs TALKING_FRAMES).
    let pitched = pcm16
        .chunks(480)
        .filter(|f| {
            let rms = (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt();
            rms > 0.008 && crate::meter::estimate_pitch(f, 16_000).is_some()
        })
        .count();
    println!("  pitched 30 ms frames: {pitched} (the bubble shows from 4)");
    let ui = UiHandle::new(eframe::egui::Context::default());
    let dir = whisper::ready(&ui)?;
    let t = Instant::now();
    let mut stt = whisper::Stt::load(&dir)?;
    let _ = stt.set_language(crate::lang::default());
    println!("  whisper loaded in {:?}", t.elapsed());
    let t = Instant::now();
    let text = stt.transcribe(&pcm16)?;
    println!("  transcript ({:?}): {text:?}, no speech {:.2}", t.elapsed(), stt.no_speech_prob());
    Ok(())
}

fn read_wav(path: &str) -> Result<(Vec<f32>, u32)> {
    let b = std::fs::read(path).with_context(|| format!("read {path}"))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        bail!("not a WAV file");
    }
    let (mut pos, mut channels, mut rate, mut bits) = (12usize, 1u16, 16_000u32, 16u16);
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes(b[pos + 4..pos + 8].try_into()?) as usize;
        let body = &b[pos + 8..(pos + 8 + len).min(b.len())];
        if id == b"fmt " {
            channels = u16::from_le_bytes(body[2..4].try_into()?);
            rate = u32::from_le_bytes(body[4..8].try_into()?);
            bits = u16::from_le_bytes(body[14..16].try_into()?);
        } else if id == b"data" {
            if bits != 16 {
                bail!("only 16-bit PCM WAV is supported");
            }
            let ch = channels.max(1) as usize;
            let samples: Vec<f32> = body
                .chunks_exact(2 * ch)
                .map(|f| {
                    f.chunks_exact(2)
                        .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                        .sum::<f32>()
                        / ch as f32
                })
                .collect();
            return Ok((samples, rate));
        }
        pos += 8 + len + (len & 1);
    }
    bail!("WAV has no data chunk")
}

/// Show the voice bubble (driven by a fake "talking" reading) and confirm it never shows up in
/// captures.
fn overlay_check() -> Result<()> {
    let corner = |img: &image::RgbaImage| -> Vec<u8> {
        let (w, size) = (img.width(), 240u32);
        image::imageops::crop_imm(img, (w - size) / 2, 0, size, size).to_image().into_raw()
    };
    let before = corner(&screen::capture_full()?);
    let voice = crate::meter::VoiceMeter::new();
    voice.set(0.7, 0.5, true, true);
    let captions = std::sync::Arc::new(crate::ui_state::Captions::default());
    captions.set("Typing \u{201c}hello world\u{201d}".into());
    let overlay = crate::overlay::Overlay::show(voice, captions);
    std::thread::sleep(std::time::Duration::from_millis(800));
    let visible = overlay_window_visible();
    let after = corner(&screen::capture_full()?);
    overlay.hide();
    let differing = before.chunks(4).zip(after.chunks(4)).filter(|(a, b)| a != b).count();
    println!(
        "  overlay: window on screen: {visible}; top-center pixels that changed in the capture: {differing} of {}",
        before.len() / 4
    );
    if differing > 0 {
        println!("    (some change is expected only if that part of the screen was itself changing)");
    }
    Ok(())
}

/// Plays one glide and double click with the on-screen pointer.
fn pointer_check() {
    let p = crate::pointer::Pointer::show();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t = Instant::now();
    p.glide((200, 200), (600, 400));
    p.click((600, 400), 2);
    let glide = t.elapsed();
    std::thread::sleep(std::time::Duration::from_millis(500));
    println!("  pointer: glide took {glide:?}; window on screen: {}", window_visible("PanoramPointer"));
    std::thread::sleep(std::time::Duration::from_millis(900));
    p.hide();
}

#[cfg(windows)]
fn window_visible(class: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible};
    let class: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = FindWindowW(class.as_ptr(), std::ptr::null());
        !h.is_null() && IsWindowVisible(h) != 0
    }
}

#[cfg(not(windows))]
fn window_visible(_class: &str) -> bool {
    false
}

#[cfg(windows)]
fn overlay_window_visible() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible};
    let class: Vec<u16> = "PanoramOverlay".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = FindWindowW(class.as_ptr(), std::ptr::null());
        !h.is_null() && IsWindowVisible(h) != 0
    }
}

#[cfg(not(windows))]
fn overlay_window_visible() -> bool {
    false
}

/// `panoram --tap-test X Y`: click and scroll at physical pixel (X, Y) the way the agent does,
/// and report whether your mouse cursor moved.
pub fn tap_test(x: i64, y: i64) -> Result<()> {
    let mut hands = crate::hands::Hands::new()?;
    crate::touch::set_cursor_pos((1200, 900));
    std::thread::sleep(std::time::Duration::from_millis(50));
    let before = crate::touch::cursor_pos();
    println!("  touch device: {}", crate::touch::Touch::new().is_some());
    let t = Instant::now();
    hands.perform(
        &crate::hands::Action::Click { button: enigo::Button::Left, count: 1, at: Some((x, y)), mods: vec![] },
        1.0,
    )?;
    println!("  click took {:?}; cursor before {before:?}, after {:?}", t.elapsed(), crate::touch::cursor_pos());
    for i in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        println!("  +{}ms cursor {:?}", 50 * (i + 1), crate::touch::cursor_pos());
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    hands.perform(
        &crate::hands::Action::Click { button: enigo::Button::Right, count: 1, at: Some((x, y)), mods: vec![] },
        1.0,
    )?;
    println!("  right-click: cursor after {:?}", crate::touch::cursor_pos());
    Ok(())
}

/// `panoram --loopback-test [seconds]`: records what this computer plays for a few seconds (play
/// something with speech meanwhile), then transcribes it. Shows whether Panoram can hear the
/// computer's own sound, which it uses to ignore voices in videos.
pub fn loopback_test(secs: u64) -> Result<()> {
    let Some(pb) = crate::playback::Playback::start() else {
        bail!("can't record this computer's sound here");
    };
    println!("Recording what this computer plays for {secs} s (rate {} Hz)…", pb.rate());
    let from = Instant::now();
    std::thread::sleep(std::time::Duration::from_secs(secs));
    let played = pb.between(from, Instant::now());
    println!("  {} samples, audible: {}", played.len(), crate::playback::audible(&played));
    let mut stt = whisper::Stt::load(&whisper::hearing_dir())?;
    let _ = stt.set_language(crate::lang::default());
    let t = Instant::now();
    let text = stt.transcribe(&crate::ears::resample_to_16k(&played, pb.rate()))?;
    println!("  heard: {text:?} ({:?})", t.elapsed());
    let mic = "Open Chrome. Panoram, scroll down.";
    println!("  if the mic heard {mic:?}, Panoram keeps: {:?}", crate::voice::strip_echo(mic, &[text]));
    Ok(())
}

/// Runs one action the way the AI would ask for it (`left_click`, `{"coordinate":[x,y]}`, in
/// physical pixels), and reports whether your cursor moved: `Panoram --act-test <action> <json>`.
pub fn act_test(action: &str, input: &str) -> Result<()> {
    let input: serde_json::Value = serde_json::from_str(input)?;
    let a = crate::hands::parse(action, &input)?;
    let mut hands = crate::hands::Hands::new()?;
    let before = crate::touch::cursor_pos();
    let t = Instant::now();
    hands.perform(&a, 1.0)?;
    let took = t.elapsed();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let after = crate::touch::cursor_pos();
    println!(
        "  {}: took {took:?}; cursor {before:?} -> {after:?} ({})",
        a.describe(),
        if before == after { "yours, untouched" } else { "MOVED" }
    );
    Ok(())
}

/// `Panoram --focus-test [secs]`: notes the window in front as Panoram's, waits `secs` (default
/// 5) for you to click another window, then types a line. Panoram should bring its window back,
/// type there, and hand focus back to yours. Also shows that Panoram's own keystrokes aren't
/// counted as yours.
pub fn focus_test(secs: u64) -> Result<()> {
    let mut hands = crate::hands::Hands::new()?;
    let start = crate::desktop::foreground();
    println!("  Panoram's window: {start:?} ({})", crate::desktop::front_window());
    println!("  click another window within {secs} s (or don't, to test plain typing)…");
    std::thread::sleep(std::time::Duration::from_secs(secs));
    let before = crate::desktop::foreground();
    println!("  in front now: {before:?} ({}); you clicked or typed: {}", crate::desktop::front_window(), crate::userinput::last_any().is_some());
    let a = crate::hands::Action::Type("Typed by the Panoram focus test. ".into());
    let typed = Instant::now();
    hands.perform(&a, 1.0)?;
    println!(
        "  typed; in front after: {:?} ({}); your last input after typing began: {}",
        crate::desktop::foreground(),
        crate::desktop::front_window(),
        crate::userinput::last_any().is_some_and(|t| t > typed)
    );
    Ok(())
}

/// `panoram --esc-test`: Panoram's own Escape must be ignored, a "user" Escape must stop it.
pub fn esc_test() -> Result<()> {
    if !crate::input_gate::allowed() {
        return Err(anyhow::anyhow!("the keyboard isn't used under tests"));
    }
    use enigo::{Direction, Enigo, Key, Keyboard};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    let running = Arc::new(AtomicBool::new(true));
    let fired = Arc::new(AtomicBool::new(false));
    let f = fired.clone();
    crate::hotkey::watch_escape(running.clone(), move || f.store(true, Ordering::SeqCst));
    // Escape counts only while Pano acts: a task stands in for one.
    let task = crate::actor::task_begin("Escape test", None);
    std::thread::sleep(Duration::from_millis(200));
    let mut e = Enigo::new(&crate::actor::enigo_settings()).map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::hotkey::note_self_escape();
    e.key(Key::Escape, Direction::Click).map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::hotkey::note_self_escape();
    std::thread::sleep(Duration::from_millis(300));
    println!("  Panoram's own Escape ignored: {}", !fired.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(700));
    // Held like a real keypress (~60 ms); the watcher checks every 15 ms.
    let t = Instant::now();
    e.key(Key::Escape, Direction::Press).map_err(|e| anyhow::anyhow!("{e}"))?;
    std::thread::sleep(Duration::from_millis(60));
    e.key(Key::Escape, Direction::Release).map_err(|e| anyhow::anyhow!("{e}"))?;
    while !fired.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("  your Escape turned it off: {} (after {:?})", fired.load(Ordering::SeqCst), t.elapsed());
    crate::actor::task_end(task, "test");
    // With no task, Escape is left to the program in front.
    fired.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    e.key(Key::Escape, Direction::Press).map_err(|e| anyhow::anyhow!("{e}"))?;
    std::thread::sleep(Duration::from_millis(60));
    e.key(Key::Escape, Direction::Release).map_err(|e| anyhow::anyhow!("{e}"))?;
    std::thread::sleep(Duration::from_millis(300));
    println!("  Escape with no task left alone: {}", !fired.load(Ordering::SeqCst));
    running.store(false, Ordering::SeqCst);
    Ok(())
}

// Panoram: hands-free, voice-driven PC control.
// Copyright (c) 2026 PROJORD LLC. Licensed under the MIT License (see LICENSE).
#![cfg_attr(any(not(debug_assertions), feature = "local-servers"), windows_subsystem = "windows")]

mod about;
mod answering;
mod actor;
#[cfg(test)]
mod reply_speed;
mod lang;
mod legal_links;
mod account;
mod account_settings;
mod agreement;
mod ask;
#[cfg(feature = "local-servers")]
mod local_servers;
mod autostart;
mod agent;
#[cfg(test)]
mod app_icon;
mod backdrop;
#[cfg(test)]
mod bar_snapshots;
#[cfg(not(windows))]
mod bar_window;
mod bar_media;
mod bar_style;
mod brain;
mod chime;
mod control;
mod ripple;
mod clip;
mod fade;
mod chat;
mod claude_code;
mod config;
mod connect;
mod connectors;
mod conversation;
mod settings;
mod setup_ai;
mod setup_model;
mod setup_topic;
mod sleep;
mod history;
mod home;
mod tray;
mod care;
mod training_voice;
mod understand;
mod data;
mod descriptions;
mod desktop;
mod door;
mod device;
mod ears;
mod e2e;
mod engine;
mod clock;
mod exact;
mod flights;
mod found_sounds;
mod gate;
mod game_host;
mod game_sound;
mod games;
mod greet;
mod neural;
mod eyes;
mod guard;
mod hands;
mod hotkey;
mod icons;
mod ingame;
mod items;
mod intonation;
mod keys;
mod link;
mod llm;
mod lessons;
mod local;
mod local_trust;
mod lock;
mod logs;
mod looks;
mod media;
mod meter;
mod model_stops;
mod models;
mod name;
mod orb;
mod overlay;
mod aec;
mod playback;
mod player;
mod pointer;
mod popup;
mod recorder;
mod redact;
mod router;
mod safe_listening;
mod screen;
mod search;
mod screen_guard;
mod selftest;
mod shortcut;
mod sign;
mod sheets;
mod skill;
mod skip_ads;
mod stop_signs;
mod start;
mod stream;
mod takeover;
mod taskset;
mod telemetry;
mod tester;
mod truth;
mod theme;
mod touch;
mod ui_state;
mod updater;
mod usage;
mod userinput;
mod vault;
mod voice;
mod voices;
mod speaker;
mod spoken;
mod daisy;
mod uncover;
mod moments;
mod tone;
mod usage_notice;
mod heard_fixes;
mod corrections;
mod taskbar_thumb;
mod interrupt;
mod interruptions;
mod permissions;
mod wallet;
mod whisper;
mod pronounce;
mod profile;
mod projord;
mod voice_check;
mod voiceprint;
mod wake;
mod fetch;
mod bundle;
mod free_model;
mod free_split;
mod widgets;

use config::{Config, Provider};
use eframe::egui;
use engine::Engine;
use ui_state::UiHandle;

/// The Panoram mark (256 px, transparent), used for the window/taskbar icon and the header.
const LOGO_PNG: &[u8] = include_bytes!("../assets/panoram-256.png");

fn main() -> eframe::Result {
    // Started by a panoram:// link, which any web page can open: ignore every argument (no
    // developer flags) and just open, or bring the running copy forward.
    if link::started_by_link() {
        return gui();
    }
    // Claude Code's permission hook (claude_code.rs): decide one tool call and exit, before
    // anything else starts.
    if std::env::args().nth(1).as_deref() == Some("--claude-code-hook") {
        claude_code::hook_main();
        return Ok(());
    }
    // Claude Code's key helper (claude_code.rs): print the Anthropic key from the credential
    // store and exit.
    if std::env::args().nth(1).as_deref() == Some("--key-helper") {
        std::process::exit(claude_code::key_helper_main());
    }
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--self-test") {
        if let Err(e) = selftest::run(args.next()) {
            eprintln!("self-test failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // The release workflow's steps for the full build (bundle.rs): download what it carries into a
    // folder, and add that folder to the end of Panoram.exe.
    if std::env::args().nth(1).as_deref() == Some("--fetch-models") {
        let dir = std::env::args().nth(2).unwrap_or_else(|| "models".into());
        if let Err(e) = bundle::fetch_into(std::path::Path::new(&dir)) {
            eprintln!("--fetch-models failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // Searches this network for devices and lists what it found (home/), for trying discovery.
    if std::env::args().nth(1).as_deref() == Some("--home-scan") {
        let (found, heard) = home::discover::all(home::discover::WAIT);
        println!("heard the network: {}", if heard { "yes" } else { "no" });
        for d in found {
            println!("{:<14} {:<30} {}:{} {}", d.brand.name(), d.name, d.host, d.port, if d.brand.controllable() { "controllable" } else { "found only" });
        }
        println!("Everything that answered:");
        for line in home::discover::survey(home::discover::WAIT) {
            println!("  {line}");
        }
        return Ok(());
    }
    // Opens the island bar's window and checks it (macOS and Linux; CI runs it on both).
    #[cfg(not(windows))]
    if std::env::args().nth(1).as_deref() == Some("--bar-check") {
        #[cfg(target_os = "macos")]
        bar_window::prepare();
        match overlay::check() {
            Ok(notes) => println!("{notes}\nthe bar's window: all checks passed"),
            Err(e) => {
                eprintln!("--bar-check failed:\n{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--bundle-check") {
        let dir = std::env::args().nth(2).unwrap_or_else(|| "bundle-check".into());
        match bundle::check(std::path::Path::new(&dir)) {
            Ok((n, bytes)) => println!("{n} files, {bytes} bytes, all checked"),
            Err(e) => {
                eprintln!("--bundle-check failed: {e:#}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--pack-models") {
        let a: Vec<String> = std::env::args().skip(2).collect();
        let result = match (std::env::current_exe(), a.first(), a.get(1)) {
            (Ok(exe), Some(dir), Some(out)) => bundle::pack(&exe, std::path::Path::new(dir), std::path::Path::new(out)),
            _ => Err(anyhow::anyhow!("usage: Panoram --pack-models <folder> <out.exe>")),
        };
        match result {
            Ok(n) => println!("{n} bytes"),
            Err(e) => {
                eprintln!("--pack-models failed: {e:#}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    if std::env::args().nth(1).as_deref() == Some("--focus-test") {
        let secs = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(5);
        if let Err(e) = selftest::focus_test(secs) {
            eprintln!("focus test failed: {e:#}");
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--act-test") {
        let arg = |i: usize| std::env::args().nth(i).unwrap_or_default();
        if let Err(e) = selftest::act_test(&arg(2), &arg(3)) {
            eprintln!("act test failed: {e:#}");
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--esc-test") {
        if let Err(e) = selftest::esc_test() {
            eprintln!("escape test failed: {e:#}");
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--sheets-test") {
        if let Err(e) = sheets::excel_selftest() {
            eprintln!("sheets test failed: {e:#}");
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--tap-test") {
        let n = |i: usize| std::env::args().nth(i).and_then(|v| v.parse().ok()).unwrap_or(0);
        if let Err(e) = selftest::tap_test(n(2), n(3)) {
            eprintln!("tap test failed: {e:#}");
        }
        return Ok(());
    }

    if std::env::args().nth(1).as_deref() == Some("--loopback-test") {
        let secs = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(6);
        if let Err(e) = selftest::loopback_test(secs) {
            eprintln!("loopback test failed: {e:#}");
        }
        return Ok(());
    }

    // What Projord's AI is trained on: the request Panoram sends, as templates.
    if std::env::args().nth(1).as_deref() == Some("--dump-request") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        if let Err(e) = taskset::dump_request(&args) {
            eprintln!("dump request failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // What Projord Gate is trained on: the router request Panoram sends (projord-ai/training/gate).
    if std::env::args().nth(1).as_deref() == Some("--dump-router-spec") {
        if let Err(e) = taskset::dump_router_spec() {
            eprintln!("dump router spec failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--dump-router") {
        if let Err(e) = taskset::dump_router() {
            eprintln!("dump router failed: {e:#}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // The task set (tests/tasks): `Panoram --task-check <service> <model>`, `--route-check`.
    if matches!(std::env::args().nth(1).as_deref(), Some("--task-check" | "--route-check")) {
        let args: Vec<String> = std::env::args().skip(2).collect();
        let r = if std::env::args().nth(1).as_deref() == Some("--task-check") { taskset::check(&args) } else { taskset::route_check(&args) };
        if let Err(e) = r {
            eprintln!("task check failed: {e:#}");
            // A script running it (training/describe) must see that it failed.
            std::process::exit(1);
        }
        return Ok(());
    }

    // Checks that the AI service accepts Panoram's tools: `Panoram --tool-check`.
    if std::env::args().nth(1).as_deref() == Some("--tool-check") {
        let cfg = Config::load();
        projord::set_own_model(!cfg.projord_model_off);
        let s = cfg.run_settings();
        match agent::tool_check(&s) {
            Ok(r) => println!("{} accepted the tools. {r}", s.provider.label()),
            Err(e) => eprintln!("tool check failed: {e:#}"),
        }
        return Ok(());
    }

    // Records a game for a few seconds and prints where it went: `Panoram --record minecraft 10`.
    if std::env::args().nth(1).as_deref() == Some("--record") {
        let game = std::env::args().nth(2).unwrap_or_default();
        let secs: u64 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(10);
        if let Err(e) = recorder::start(&game) {
            eprintln!("can't record: {e:#}");
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(secs));
        recorder::stop();
        while recorder::is_active() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let s = recorder::status().unwrap_or_default();
        println!(
            "window: {:?}\nframes: {}\nbytes: {}\nfolder: {:?}\nerror: {:?}",
            s.window, s.frames, s.bytes, s.folder, s.error
        );
        return Ok(());
    }

    // Tester recorder checks, neither joining nor uploading: which windows would be recorded, or
    // a short recording of one window only (`Panoram --tester-dry <title> <secs>`).
    if std::env::args().nth(1).as_deref() == Some("--tester-windows") {
        for line in tester::windows_report() {
            println!("{line}");
        }
        return Ok(());
    }
    // Projord sign-in, end to end against the live service (account.rs).
    if std::env::args().nth(1).as_deref() == Some("--account-check") {
        match account::check() {
            Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
            Err(e) => println!("account check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--check-bench") {
        for line in tester::check_bench() {
            println!("{line}");
        }
        return Ok(());
    }
    // Decodes a recording and counts frames that differ from the one before:
    // `Panoram --video-check <folder>`.
    if std::env::args().nth(1).as_deref() == Some("--video-check") {
        use openh264::formats::YUVSource;
        let dir = std::path::PathBuf::from(std::env::args().nth(2).unwrap_or_default());
        let stream = std::fs::read(dir.join("video.h264")).unwrap_or_default();
        let mut dec = openh264::decoder::Decoder::new().expect("decoder");
        let (mut pictures, mut changed, mut prev): (u32, u32, Vec<u8>) = (0, 0, vec![]);
        for nal in openh264::nal_units(&stream) {
            if let Ok(Some(pic)) = dec.decode(nal) {
                pictures += 1;
                let y = pic.y().to_vec();
                if !prev.is_empty() && y.iter().zip(&prev).filter(|(a, b)| a.abs_diff(**b) > 8).count() > 20 {
                    changed += 1;
                }
                prev = y;
            }
        }
        println!("{pictures} pictures decoded, {changed} differ from the one before");
        return Ok(());
    }

    // Times each step of one recorded frame at full-screen size: `Panoram --frame-bench`.
    if std::env::args().nth(1).as_deref() == Some("--frame-bench") {
        let m = xcap::Monitor::from_point(0, 0).expect("monitor");
        let (w, h) = (m.width().unwrap_or(1920), m.height().unwrap_or(1080));
        let t = std::time::Instant::now();
        let mut img = None;
        for _ in 0..20 {
            img = m.capture_region(0, 0, w, h).ok();
        }
        let cap = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let img = img.expect("capture");
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = image::imageops::resize(&img, 256, 144, image::imageops::FilterType::Triangle);
        }
        let tri = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = recorder::shrink(&img, 256, 144);
        }
        let fast = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        #[cfg(windows)]
        let uia_ms = {
            let u = uiautomation::UIAutomation::new().expect("uia");
            let t = std::time::Instant::now();
            for _ in 0..20 {
                let _ = u.get_focused_element().and_then(|e| e.is_password());
            }
            t.elapsed().as_secs_f64() * 1000.0 / 20.0
        };
        #[cfg(not(windows))]
        let uia_ms = 0.0;
        println!("screen {w}x{h}: capture {cap:.1} ms, old shrink {tri:.1} ms, new shrink {fast:.1} ms, password check {uia_ms:.1} ms (a frame has 50 ms)");
        #[cfg(windows)]
        {
            // The recorder's own grabbing (GPU stream), paced like a recording.
            let mut g = recorder::Grabber::new();
            let _ = g.grab((0, 0, w, h), 256, 144);
            let (mut worst, mut total, mut got) = (0.0f64, 0.0f64, 0);
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let t = std::time::Instant::now();
                if g.grab((0, 0, w, h), 256, 144).is_some() {
                    got += 1;
                }
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                total += ms;
                worst = worst.max(ms);
            }
            println!("recorder grab: {:.1} ms on average, {worst:.1} ms at worst, {got}/40 frames", total / 40.0);
            // Whether the frames are real pictures: brightness and its spread, from the stream
            // and from an ordinary copy of the same screen.
            let stats = |rgb: &[u8]| {
                let n = rgb.len() as f64;
                let mean = rgb.iter().map(|&v| v as f64).sum::<f64>() / n;
                let sd = (rgb.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt();
                format!("mean {mean:.0}, spread {sd:.0}")
            };
            if let Some((rgb, _)) = g.grab((0, 0, w, h), 256, 144) {
                println!("stream frame: {}", stats(&rgb));
            }
            println!("ordinary copy: {}", stats(&recorder::shrink(&img, 256, 144)));
        }
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--ingame-check") {
        let a: Vec<String> = std::env::args().collect();
        let pid: u32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        let secs: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(6.0);
        println!("{}", ingame::check(pid, secs));
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--skill-bench") {
        let a: Vec<String> = std::env::args().collect();
        let secs: f64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(10.0);
        match skill::bench(a.get(2).map(String::as_str).unwrap_or(""), secs) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("skill bench failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--skill-compare") {
        match skill::compare(std::env::args().nth(2).as_deref().unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("skill compare failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--fullscreen-check") {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let f = desktop::fullscreen_in_front();
            println!("full screen in front: {f} ({:.1} ms) — {}", t.elapsed().as_secs_f64() * 1000.0, desktop::front_window());
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--router-check") {
        let rounds = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(1);
        match router::check(rounds, std::env::args().nth(3).as_deref().unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("router check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--voice-check") {
        match voice_check::run(std::env::args().nth(2).as_deref().unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("voice check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--follow-up-check") {
        let rounds = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(1);
        let r = ask::follow_up_check(rounds);
        free_model::stop();
        match r {
            Ok(s) => println!("{s}"),
            Err(e) => println!("follow-up check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--speech-filter-check") {
        let folders: Vec<String> = std::env::args().skip(2).collect();
        match voice_check::filter_check(&folders) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("speech filter check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--wake-check") {
        match sleep::wake_check(std::env::args().nth(2).as_deref().unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("wake check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--asleep-bench") {
        let secs = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(60);
        match sleep::asleep_bench(secs) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("asleep bench failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--wake-bench") {
        match sleep::wake_bench() {
            Ok(s) => println!("{s}"),
            Err(e) => println!("wake bench failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--speech-compare") {
        match whisper::compare(std::env::args().nth(2).as_deref().unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("speech compare failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--skill-check") {
        let a: Vec<String> = std::env::args().collect();
        match skill::check(a.get(2).map(String::as_str).unwrap_or(""), a.get(3).map(String::as_str).unwrap_or("")) {
            Ok(s) => println!("{s}"),
            Err(e) => println!("skill check failed: {e:#}"),
        }
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--takeover-check") {
        let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        println!("{}", takeover::check(secs));
        return Ok(());
    }
    #[cfg(windows)]
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--tester-upload-check") {
        match tester::upload_check() {
            Ok(r) => println!("{r}"),
            Err(e) => eprintln!("upload check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--tester-dry") {
        let title = std::env::args().nth(2).unwrap_or_default();
        let secs: u64 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(10);
        for p in tester::dry_run(&title, secs) {
            println!("{}  {}  {:.1}s  {} bytes  window: {}", p.id, p.program, p.seconds, p.bytes, p.window);
        }
        return Ok(());
    }

    gui()
}

/// Whether to show the old window (PANORAM_WINDOW=1), while it's still kept beside the bar.
fn window_wanted() -> bool {
    std::env::var_os("PANORAM_WINDOW").is_some_and(|v| v == "1")
}

/// Whether Panoram gets a taskbar button: opened by the user (not by the computer at sign-in), so it
/// can be pinned. The button shows nothing; clicking it turns Pano on, and closing it leaves Panoram
/// running by the clock. Not on a Mac, where the Dock already has Panoram's icon.
fn taskbar_button_wanted() -> bool {
    !window_wanted() && !cfg!(target_os = "macos") && !std::env::args().any(|a| a == autostart::AT_SIGN_IN)
}

/// Opens Panoram's window, unless a copy is already running: then that copy comes to the front
/// and this one exits.
fn gui() -> eframe::Result {
    if !link::claim() {
        return Ok(());
    }
    shortcut::ensure();

    // The app ID matches panoram.desktop (packaging/linux), so Linux taskbars show its icon.
    let mut viewport = egui::ViewportBuilder::default().with_title("Panoram").with_app_id("panoram");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG) {
        viewport = viewport.with_icon(icon);
    }
    // eframe shows the window after its first frame whatever it's told; off-screen, that one
    // frame isn't seen before the window hides again (`App::ui`).
    if !window_wanted() {
        viewport = viewport.with_position([-32000.0, -32000.0]);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            // No window (plan part M): everything is in the bar, by voice, and the tray icon.
            // The old window stays reachable with PANORAM_WINDOW=1 until the bar is confirmed.
            .with_visible(window_wanted() || taskbar_button_wanted())
            .with_taskbar(window_wanted() || taskbar_button_wanted())
            // A first guess: from the first frame on, the window sizes itself to its content.
            .with_inner_size([440.0, 400.0])
            .with_resizable(false)
            .with_maximize_button(false)
            // Panoram draws its own title bar (see `title_bar`).
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native("Panoram", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct App {
    cfg: Config,
    ui: UiHandle,
    engine: Option<Engine>,
    /// Before the terms are agreed: the bar and microphone, waiting for a clear "I agree".
    agreeing: Option<Engine>,
    error: Option<String>,
    /// The header logo and the display scale it was rendered for.
    logo: Option<(egui::TextureHandle, f32)>,
    /// Inner width of the card, measured from the settings grid on the previous frame (0 until then).
    /// Keeps the card, and so the window, exactly as wide as its content.
    content_w: f32,
    /// The refracted-light background is running (it needs the GPU renderer).
    backdrop: bool,
    /// Where the cards were on the last frame: the backdrop frosts the light behind them.
    glass: Vec<egui::Rect>,
    /// Asked Windows for rounded corners on the borderless window.
    rounded: bool,
    /// Checks for a newer release on start and installs it without asking.
    updater: updater::Updater,
    /// The models each service offers, for the Advanced dropdowns.
    models: models::Catalog,
    /// Looks for a model server on this computer, for "On this computer".
    local: local::Finder,
    /// The first screen: how to start, and the Projord sign-in form.
    first: start::Start,
    /// What happened to the last "Send log" (shown in the settings menu), if it was pressed.
    log_sent: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    /// The bar said an update is installed (once).
    update_said: bool,
    /// While an update downloads and installs: the orb split into six (which keeps the bar up)
    /// and the last percent shown.
    update_shown: Option<(orb::Activity, u64)>,
    /// Turned on once as Panoram started (no window to press Enable in).
    turned_on_at_start: bool,
    /// Started by the computer at sign-in, with setup done: it starts asleep (part K).
    start_asleep: bool,
    /// The taskbar button is showing (see [	askbar_button_wanted]), and it has been minimized
    /// once (so a restore after that is the user clicking it).
    taskbar_button: bool,
    taskbar_armed: bool,
    /// Quit was chosen: the window really closes.
    quitting: bool,
    /// Quitting from the tray: when the bar started closing and the quit chime started. Panoram
    /// closes once the bar is gone and the chime is over.
    leaving: Option<std::time::Instant>,
    /// Asleep: listening for Pano's name only (sleep.rs).
    sleeper: Option<sleep::Sleeper>,
    /// What the last "Delete my data" said, if it was used.
    forget_msg: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    /// What leaving the Training Program said (it runs off the UI thread). Joining and agreeing to
    /// new Training Terms are by voice only: they need Projord's receipt.
    /// Pictures of the recordings waiting to upload (None: none could be made).
    thumbs: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    tester_msg: std::sync::Arc<std::sync::Mutex<Option<(bool, String)>>>,
    /// The open popups, the front one last; each was opened from the one before it.
    popups: Vec<Pop>,
    /// Bottom of the front popup on the last frame (0: none open), and the card's width: the
    /// window makes room for the popup, which is as wide as the card.
    popup_bottom: f32,
    /// The window size the content needs, before easing toward it (set each frame).
    window_target: egui::Vec2,
    card_w: f32,
}

/// A popup (see popup.rs).
#[derive(Clone, PartialEq)]
enum Pop {
    Settings,
    /// Advanced settings, opened from settings: the models.
    Advanced,
    /// The Training Program: joining it, and what it's recording and sending.
    Training,
    /// One recording waiting to upload, by its id.
    Clip(String),
    /// "Leave the Training Program?"
    Leave,
    /// "Delete your data?" (usage data)
    DeleteData,
}

/// Space around the page, the width of the settings fields, and the main button's height.
const PAGE_MARGIN: f32 = 18.0;
const FIELD_W: f32 = 270.0;
const BUTTON_H: f32 = 46.0;

/// Said in the bar when the free model on this computer can't start.
const FREE_MODEL_FAILED: &str =
    "The free AI couldn't start. Close a few programs to free up memory, then turn me on again.";

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // A later start or a panoram:// link can now wake the window.
        link::set_ctx(&cc.egui_ctx);
        // The icon by the clock, with Turn on/off and Quit.
        // Read before any sound plays, so no sound thread reads it from disk.
        let _ = safe_listening::on();
        tray::show(&cc.egui_ctx);
        let mut cfg = Config::load();
        settings::publish(&cfg);
        // Turned on before the one-time question existed: that's already a yes.
        cfg.usage_asked |= cfg.share_usage;
        telemetry::set_enabled(cfg.share_usage);
        projord::set_own_model(!cfg.projord_model_off);
        voice::set_enabled(cfg.speak_replies);
        lang::set(&cfg.language);
        voice::set_voice(&cfg.voice);
        takeover::set_enabled(!cfg.no_takeover);
        // Projord's own connectors that work on this computer, as they were left.
        connectors::start_made();
        // Clock: timers and alarms kept from before, and the watch for alarms.
        clock::start();
        // The agreement record names this copy, so it has an ID from the start.
        if cfg.install_id.is_empty() {
            cfg.install_id = uuid::Uuid::new_v4().to_string();
            cfg.save();
        }
        // Agreed and confirmed, or agreed here with the record waiting to be sent (sent from now).
        let agreed = agreement::check_at_start(&mut cfg);
        // Connections kept in the Projord account: read now and every 5 minutes.
        connectors::in_account::start();
        // Settings kept in the Projord account (account_settings.rs): in step from now on.
        account_settings::start();
        if cfg.dev_upload_logs {
            if cfg.install_id.is_empty() {
                cfg.install_id = uuid::Uuid::new_v4().to_string();
                cfg.save();
            }
            logs::start_dev_upload(cfg.install_id.clone(), cfg.keys.values().cloned().collect());
        }
        telemetry::start_counting(cfg.dev_upload_logs);
        // A "Delete my data" that didn't go through last time is tried again.
        if telemetry::forget_waiting() {
            std::thread::spawn(|| {
                if let Err(e) = telemetry::forget_queued() {
                    logs::append("note", &format!("Delete my data is still waiting: {e:#}"));
                }
            });
        }
        // Shared notes are retired: drop the copy an earlier version downloaded.
        let _ = std::fs::remove_file(config::app_dir().join("notes.json"));
        // Names misheard and lessons from earlier versions move into the one store of corrections.
        corrections::migrate();
        // The one list of what's installed (items.rs): adopted the first time, removals cut short
        // finished, and what nobody owns swept, in the background.
        items::start();
        // "Can interrupt" (interruptions.rs): scheduled alerts fire, and the one connection to
        // Projord for live ones opens only while an allowed connector needs it.
        interruptions::start();
        // Testers record while Panoram is open.
        tester::start();
        let ui_handle = UiHandle::new(cc.egui_ctx.clone());
        // Started by the computer at sign-in (autostart.rs), with setup done and the user told it
        // would: it starts asleep, silent and with nothing on screen (part K).
        let start_asleep = std::env::args().any(|a| a == autostart::AT_SIGN_IN)
            && agreed
            && cfg.connected()
            && cfg.start_told
            && !window_wanted();
        // Panoram opens with a sound and the bar big in the middle of the screen: the intro the
        // first time (held until it ends, and kept as played only then), the start chime after
        // (straight to its spot, then a hello). Asleep, the same opening comes on waking.
        overlay::set_first_intro_done(cfg.intro_played);
        if !start_asleep && !overlay::opening() {
            greet::set_on_open();
        }
        // Starts with the computer unless turned off (part K), once the user has been told it
        // does (`start_notice`); kept in step each start.
        if let Err(e) = autostart::set(!cfg.autostart_off && cfg.start_told) {
            ui_handle.log(format!("Couldn't set Panoram to start with the computer: {e:#}"));
        }
        // Downloads wake the window, so the orb can show them (fetch.rs, plan part P).
        {
            let ctx = cc.egui_ctx.clone();
            fetch::on_change(move || ctx.request_repaint());
        }
        // The free model on this computer: its server starts with Panoram (free_model.rs).
        if cfg.provider == Provider::Local && cfg.free_model {
            let want = cfg.local_url.clone();
            let log = ui_handle.clone();
            std::thread::spawn(move || match free_model::start() {
                // Another program took its port: the new address is kept.
                Ok(url) if url != want => connect::deliver(connect::Connection::Local(url)),
                Ok(_) => {}
                Err(e) => log.log(format!("Couldn't start the free model: {e:#}")),
            });
        }
        // Not agreed yet, or no AI service yet: Pano asks by voice, in the bar.
        let agreeing = (!agreed || !cfg.connected())
            .then(|| Engine::start_agreement(cfg.install_id.clone(), ui_handle.clone(), cfg.connected()));
        Self {
            agreeing,
            updater: updater::Updater::spawn(cc.egui_ctx.clone()),
            cfg,
            ui: ui_handle,
            engine: None,
            error: None,
            logo: {
                theme::install(&cc.egui_ctx);
                load_logo(&cc.egui_ctx)
            },
            content_w: 0.0,
            backdrop: backdrop::install(cc),
            rounded: false,
            glass: vec![],
            models: models::Catalog::default(),
            local: local::Finder::default(),
            first: start::Start::default(),
            log_sent: Default::default(),
            update_said: false,
            update_shown: None,
            turned_on_at_start: false,
            start_asleep,
            taskbar_button: taskbar_button_wanted(),
            taskbar_armed: false,
            quitting: false,
            leaving: None,
            sleeper: None,
            forget_msg: Default::default(),
            thumbs: Default::default(),
            // For checking the popups: PANORAM_POPUPS=settings,training opens them at start.
            popups: std::env::var("PANORAM_POPUPS")
                .unwrap_or_default()
                .split(',')
                .filter_map(|p| match p.trim() {
                    "settings" => Some(Pop::Settings),
                    "advanced" => Some(Pop::Advanced),
                    "training" => Some(Pop::Training),
                    "leave" => Some(Pop::Leave),
                    "delete" => Some(Pop::DeleteData),
                    "clip" => tester::pending().last().map(|p| Pop::Clip(p.id.clone())),
                    _ => None,
                })
                .collect(),
            popup_bottom: 0.0,
            window_target: egui::Vec2::ZERO,
            card_w: 0.0,
            tester_msg: Default::default(),
        }
    }

    /// A game being recorded with "record me playing ..." (said aloud): what's being recorded, and
    /// Stop. Shows nothing otherwise.
    fn recording_line(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(r) = recorder::status() else { return };
        if r.active {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            let secs = r.frames as f64 / recorder::FPS;
            let size = format!("{}:{:02} \u{b7} {:.0} MB", (secs / 60.0) as u64, secs as u64 % 60, r.bytes as f64 / 1e6);
            let what = if r.game.is_empty() { String::new() } else { format!(" {}", r.game) };
            let (text, color) = match (&r.waiting, r.live) {
                (_, true) => (format!("\u{25cf} Recording{what} \u{b7} {size}"), pal.danger),
                (Some(w), _) => (format!("Recording: {w} \u{b7} {size}"), pal.muted),
                _ => (format!("Recording \u{b7} {size}"), pal.muted),
            };
            ui.label(egui::RichText::new(text).small().color(color));
            if button(ui, "Stop recording", Kind::Secondary, pal).clicked() {
                recorder::stop();
            }
        } else if let Some(e) = &r.error {
            ui.label(egui::RichText::new(format!("Recording stopped: {e}")).small().color(pal.danger));
        }
    }

    /// The Training Program popup: members let Panoram record what they do (with exclusions) for
    /// Projord to train Panoram on. Says plainly what's recorded, before and after joining.
    fn training_program(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let note = |ui: &mut egui::Ui, text: &str, color: egui::Color32| {
            ui.label(egui::RichText::new(text).small().color(color));
        };
        let msg = self.tester_msg.lock().ok().and_then(|m| m.clone());
        let busy = matches!(&msg, Some((true, _)));

        if !tester::joined() {
            ui.label(egui::RichText::new("Make Panoram better at the games and apps you use.").color(pal.text));
            note(
                ui,
                "Members let Panoram record what they do on this computer while Panoram is open. Projord trains Panoram's models on it, so Panoram learns to play and work the way people really do.",
                pal.muted,
            );
            note(
                ui,
                "Each recording is sent as soon as it's finished, and you can still delete it here for a week. Passwords, private windows and anything you block are never recorded.",
                pal.muted,
            );
            ui.add_space(4.0);
            note(ui, "To join, ask Pano to help train it. Pano asks you to agree by voice.", pal.text);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Joining means you agree to the").small().color(pal.muted));
                link_to(ui, egui::RichText::new("program terms").small(), tester::TERMS_URL);
            });
            if let Some((_, m)) = &msg {
                note(ui, m, pal.muted);
            }
            return;
        }

        // A member. The title bar's recording dot and this popup stay current.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        if !tester::terms_current() {
            note(ui, "The program terms changed. Nothing is recorded until you accept them.", pal.danger);
            link_to(ui, egui::RichText::new("Read the new terms").small(), tester::TERMS_URL);
            note(ui, "Pano asks you about them by voice.", pal.muted);
        }
        let live = tester::live();
        let paused = tester::paused();
        // Until the new terms are accepted nothing records, so there's nothing to pause or resume.
        if tester::terms_current() {
            match (&live.recording, &live.why_not) {
                (Some(p), _) => note(ui, &format!("\u{25cf} Recording {p}"), pal.danger),
                (None, Some(w)) => note(ui, &format!("Not recording: {w}"), pal.muted),
                (None, None) => note(ui, "Starting\u{2026}", pal.muted),
            }
            if button(ui, if paused { "Resume recording" } else { "Pause recording" }, Kind::Secondary, pal).on_hover_text(format!("{}, or ask Pano", tester::PAUSE_KEYS)).clicked() {
                tester::set_paused(!paused);
            }
        }
        let (clips, bytes, refused) = tester::sent();
        if let Some(r) = refused {
            note(ui, &format!("Uploads stopped: {r}"), pal.danger);
        } else {
            let up = live.upload.map(|u| format!(" \u{b7} {u}")).unwrap_or_default();
            note(ui, &format!("Sent so far: {clips} recordings, {:.0} MB{up}", bytes as f64 / 1e6), pal.muted);
        }

        // Recent recordings: a picture of each, newest first; click one for its details.
        let waiting = tester::pending();
        self.thumbs.retain(|id, _| waiting.iter().any(|p| &p.id == id));
        if !waiting.is_empty() {
            ui.add_space(6.0);
            note(ui, "Recent recordings", pal.text);
            ui.add_space(2.0);
            const COLS: usize = 3;
            const GAP: f32 = 8.0;
            let w = ((ui.available_width() - GAP * (COLS as f32 - 1.0)) / COLS as f32).floor().max(60.0);
            let h = (w * 9.0 / 16.0).round();
            let shown: Vec<&tester::Pending> = waiting.iter().rev().take(12).collect();
            for row in shown.chunks(COLS) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for p in row {
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let resp = match self.thumb(ui.ctx(), &p.id) {
                                Some(t) => ui.add(
                                    egui::Image::from_texture(&t)
                                        .fit_to_exact_size(egui::vec2(w, h))
                                        .corner_radius(8.0)
                                        .sense(egui::Sense::click()),
                                ),
                                None => {
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
                                    ui.painter().rect_filled(rect, 8.0, pal.field);
                                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, &p.program, egui::FontId::proportional(11.0), pal.muted);
                                    resp
                                }
                            };
                            if resp.hovered() {
                                ui.painter().rect_stroke(resp.rect, 8.0, egui::Stroke::new(1.5, pal.primary), egui::StrokeKind::Inside);
                            }
                            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                self.popups.push(Pop::Clip(p.id.clone()));
                            }
                            let secs = p.seconds as u64;
                            let when = if p.sent { "sent" } else { "sending" };
                            ui.label(egui::RichText::new(format!("{}:{:02} \u{b7} {when}", secs / 60, secs % 60)).small().color(pal.muted));
                        });
                    }
                });
                ui.add_space(4.0);
            }
            if waiting.len() > shown.len() {
                note(ui, &format!("and {} older (Open folder to see them all)", waiting.len() - shown.len()), pal.muted);
            }
        }

        // Programs never recorded (blocked from a recording's details).
        let blocked = tester::blocked();
        if !blocked.is_empty() {
            ui.add_space(4.0);
            note(ui, "Never recorded:", pal.text);
            let labels: Vec<String> = blocked.iter().map(|b| format!("Record {b} again")).collect();
            let items: Vec<(&str, Kind)> = labels.iter().map(|l| (l.as_str(), Kind::Secondary)).collect();
            for (b, r) in blocked.iter().zip(buttons(ui, &items, pal)) {
                if r.clicked() {
                    tester::unblock(b);
                }
            }
        }

        ui.add_space(4.0);
        if button(ui, "Open folder", Kind::Secondary, pal).clicked() {
            let dir = tester::folder();
            let _ = std::fs::create_dir_all(&dir);
            #[cfg(windows)]
            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
        }
        if let Some((_, m)) = &msg {
            note(ui, m, pal.muted);
        }
        ui.add_space(6.0);
        let leave = egui::Link::new(egui::RichText::new("Leave the Training Program").small().color(pal.muted));
        if ui.add_enabled(!busy, leave).clicked() {
            self.popups.push(Pop::Leave);
        }
    }

    /// "Leave the Training Program?" Returns true when it should close.
    fn leave_confirm(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) -> bool {
        ui.label(
            egui::RichText::new("Recording stops. Recordings waiting on this computer are deleted now, and the ones Projord still keeps within 30 days. Models already trained on them are kept.")
                .color(pal.text),
        );
        ui.label(egui::RichText::new("You can join again anytime.").small().color(pal.muted));
        ui.add_space(6.0);
        let mut close = false;
        let pressed = buttons(ui, &[("Stay", Kind::Secondary), ("Leave", Kind::Danger)], pal);
        if pressed[0].clicked() {
            close = true;
        }
        if pressed[1].clicked() {
            {
                let (out, ctx) = (self.tester_msg.clone(), ui.ctx().clone());
                if let Ok(mut m) = out.lock() {
                    *m = Some((true, "Leaving\u{2026}".into()));
                }
                std::thread::spawn(move || {
                    let r = tester::leave();
                    if let Ok(mut m) = out.lock() {
                        *m = Some((false, match r {
                            Ok(()) => "You've left the Training Program. Your recordings are being deleted.".into(),
                            Err(e) => format!("Couldn't leave: {e:#}"),
                        }));
                    }
                    ctx.request_repaint();
                });
            }
            close = true;
        }
        close
    }

    /// One recent recording: a bigger picture, what it is, and deleting it. Returns
    /// true when it should close.
    fn clip_details(&mut self, ui: &mut egui::Ui, pal: &theme::Palette, p: &tester::Pending) -> bool {
        let mut close = false;
        let w = ui.available_width();
        if let Some(t) = self.thumb(ui.ctx(), &p.id) {
            ui.add(egui::Image::from_texture(&t).fit_to_exact_size(egui::vec2(w, (w * 9.0 / 16.0).round())).corner_radius(10.0));
        }
        if !p.window.is_empty() {
            ui.label(egui::RichText::new(&p.window).small().color(pal.muted));
        }
        ui.add_space(2.0);
        let secs = p.seconds as u64;
        egui::Grid::new("clip-facts").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
            let mut fact = |k: &str, v: String| {
                ui.label(egui::RichText::new(k).small().color(pal.muted));
                ui.label(egui::RichText::new(v).small());
                ui.end_row();
            };
            fact("Recorded", p.started.get(..16).unwrap_or("").replace('T', " at "));
            fact("Length", format!("{}:{:02}", secs / 60, secs % 60));
            fact("Size", format!("{:.1} MB", p.bytes as f64 / 1e6));
            fact("Sent", if p.sent { "yes" } else { "sending now" }.to_string());
        });
        ui.add_space(6.0);
        let hover = "Deleted here and from Projord. If a model already learned from it, the model keeps what it learned.";
        if button(ui, "Delete recording", Kind::Danger, pal).on_hover_text(hover).clicked() {
            let (id, out, ctx) = (p.id.clone(), self.tester_msg.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let said = match tester::delete(&id) {
                    Ok(()) => "Deleted the recording, here and from Projord.".to_string(),
                    Err(e) => format!("Couldn't delete it: {e:#}"),
                };
                if let Ok(mut m) = out.lock() {
                    *m = Some((false, said));
                }
                ctx.request_repaint();
            });
            close = true;
        }
        if link(ui, egui::RichText::new(format!("Never record {} again", p.program)).small()).clicked() {
            tester::block(&p.program);
            close = true;
        }
        close
    }

    /// A waiting recording's picture, made once (None: none could be made).
    fn thumb(&mut self, ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
        self.thumbs
            .entry(id.to_string())
            .or_insert_with(|| {
                tester::thumbnail(id).map(|img| {
                    let size = [img.width() as usize, img.height() as usize];
                    ctx.load_texture(format!("thumb-{id}"), egui::ColorImage::from_rgb(size, img.as_raw()), egui::TextureOptions::LINEAR)
                })
            })
            .clone()
    }

    /// The open popups: the front one in full, the ones behind it peeking out above it.
    fn show_popups(&mut self, ctx: &egui::Context, pal: &theme::Palette) {
        let Some(front) = self.popups.last().cloned() else {
            self.popup_bottom = 0.0;
            popup::reset(ctx);
            return;
        };
        let behind = self.popups.len() - 1;
        let top = TITLE_H + PAGE_MARGIN + popup::PEEK_ROOM;
        let w = if self.card_w > 0.0 { self.card_w } else { 380.0 };
        let (close, rect) = match &front {
            Pop::Settings => {
                let s = popup::show(ctx, "settings", "Settings", top, w, TITLE_H, behind, pal, |ui| self.settings_menu(ui, pal));
                (s.close, s.rect)
            }
            Pop::Advanced => {
                let s = popup::show(ctx, "advanced", "Advanced settings", top, w, TITLE_H, behind, pal, |ui| self.model_settings(ui, pal));
                (s.close, s.rect)
            }
            Pop::Training => {
                let s = popup::show(ctx, "training", "Training Program", top, w, TITLE_H, behind, pal, |ui| self.training_program(ui, pal));
                (s.close, s.rect)
            }
            Pop::DeleteData => {
                let s = popup::show(ctx, "delete-data", "Delete your data?", top, w, TITLE_H, behind, pal, |ui| self.delete_data_confirm(ui, pal));
                (s.close || s.inner, s.rect)
            }
            Pop::Leave => {
                let s = popup::show(ctx, "leave", "Leave the Training Program?", top, w, TITLE_H, behind, pal, |ui| self.leave_confirm(ui, pal));
                (s.close || s.inner, s.rect)
            }
            Pop::Clip(id) => {
                let Some(p) = tester::pending().into_iter().find(|p| &p.id == id) else {
                    self.popups.pop();
                    return;
                };
                let title = p.program.clone();
                let s = popup::show(ctx, "clip", &title, top, w, TITLE_H, behind, pal, |ui| self.clip_details(ui, pal, &p));
                (s.close || s.inner, s.rect)
            }
        };
        self.popup_bottom = rect.bottom();
        // Closes the front one only if nothing was opened on top of it this frame.
        if close && self.popups.last() == Some(&front) {
            self.popups.pop();
        }
    }

    fn start(&mut self) {
        self.start_with(None, None);
    }

    /// Starts Pano: in the agreement mode's bar if given, saying `greeting` first if given.
    fn start_with(&mut self, bar: Option<(std::sync::Arc<overlay::Overlay>, std::sync::Arc<meter::VoiceMeter>)>, greeting: Option<String>) {
        self.start_full(bar, greeting, None);
    }

    /// Like `start_with`, handling `first` (what was asked with Pano's name while asleep) first.
    fn start_full(
        &mut self,
        bar: Option<(std::sync::Arc<overlay::Overlay>, std::sync::Arc<meter::VoiceMeter>)>,
        greeting: Option<String>,
        first: Option<ears::Heard>,
    ) {
        // Nothing but setup until the terms are agreed and an AI is connected (setup_ai.rs).
        if !setup_ai::ai_ready(&self.cfg) {
            self.error = Some("Finish setting up first: agree to the terms and connect an AI.".into());
            return;
        }
        let mut s = self.cfg.run_settings();
        if s.provider.needs_key() && s.api_key.is_empty() && !s.projord {
            self.error = Some("Enter an API key first.".into());
            return;
        }
        if s.provider == Provider::Local {
            if s.base_url.is_empty() {
                self.error = Some("Start a model server on this computer (Ollama, LM Studio or llama.cpp) first.".into());
                return;
            }
            // Auto: the model the server has (the first it lists).
            if s.agent_model.is_empty() {
                match models::first_local(&s.base_url) {
                    Some(m) => {
                        if s.router_model.is_empty() {
                            s.router_model = m.clone();
                        }
                        s.agent_model = m;
                    }
                    // Panoram's own free model, not started yet or still loading: start it, and
                    // turn on when it answers (the update loop watches for that). Said in the bar,
                    // so Pano isn't silent while it waits.
                    None if self.cfg.free_model => {
                        self.ui.status("Starting the free AI on this computer");
                        let ui = self.ui.clone();
                        free_model::start_for_pano(move |e| {
                            ui.error(FREE_MODEL_FAILED);
                            ui.log(format!("Couldn't start the free model: {e}"));
                            ui.status("Off");
                        });
                        return;
                    }
                    None => {
                        self.error = Some(format!("No model is loaded at {}. Load one in your model server, then try again.", s.base_url));
                        self.ui.error(format!("No model is loaded at {}. Load one in your model server, then turn me on again.", s.base_url));
                        return;
                    }
                }
            }
        }
        // Projord's AI: simple requests on the model on this computer, when one is installed and
        // has a model loaded (projord.rs `pick`).
        if s.projord && crate::projord::pick(crate::projord::Level::Simple, !self.cfg.local_url.trim().is_empty()) == crate::projord::Pick::Local {
            let url = self.cfg.local_url.trim().trim_end_matches('/').to_string();
            if let Some(m) = models::first_local(&url) {
                s.simple_local = Some(Box::new(config::RunSettings {
                    provider: Provider::Local,
                    api_key: String::new(),
                    base_url: url,
                    agent_model: m.clone(),
                    fast_model: None,
                    router_model: m,
                    projord: false,
                    simple_local: None,
                }));
            }
        }
        self.error = None;
        if self.cfg.install_id.is_empty() {
            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        }
        self.cfg.save();
        self.ui.clear();
        usage::reset();
        // Sends nothing: usage data is part of the Training Program now (telemetry SENDS_EVENTS).
        telemetry::start_session(&s, &self.cfg.install_id);
        self.ui.status("Starting…");
        let greeting = self.start_notice(greeting);
        self.engine = Some(match first {
            Some(first) => Engine::start_woken(s, self.ui.clone(), bar, greeting, Some(first)),
            None => Engine::start_with(s, self.ui.clone(), bar, greeting),
        });
    }

    /// Turns usage sharing on or off and saves. Only "Delete my data" turns it off now: usage data
    /// is part of the Training Program, and the switch goes with the old path (telemetry.rs).
    fn set_share_usage(&mut self, on: bool) {
        self.cfg.share_usage = on;
        self.cfg.usage_asked = true;
        if on && self.cfg.install_id.is_empty() {
            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        }
        telemetry::set_enabled(on);
        self.cfg.save();
    }

    /// The settings popup. Usage sharing can be changed at any time, also while running.
    fn settings_menu(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        ui.spacing_mut().item_spacing.y = 6.0;
        start::account_row(&mut self.first, ui, pal);
        // The Training Program opens on top of settings.
        let (line, accent) = if !tester::joined() {
            ("Help make Panoram better at your games and apps.".to_string(), None)
        } else if !tester::terms_current() {
            ("The terms changed: accept them to keep recording".to_string(), Some(pal.danger))
        } else if tester::paused() {
            ("You're a member \u{b7} paused".to_string(), None)
        } else if let Some(p) = tester::live().recording {
            (format!("\u{25cf} Recording {p}"), Some(pal.danger))
        } else {
            ("You're a member. Thank you for helping!".to_string(), None)
        };
        if popup::nav_row(ui, "Training Program", &line, accent, Some(popup::grad_cap), pal).clicked() {
            self.popups.push(Pop::Training);
        }
        ui.add_space(4.0);
        // Spoken replies: on by default. Saying "turn on voice replies" or "be quiet" flips it too.
        let mut speak = self.cfg.speak_replies;
        if ui
            .checkbox(&mut speak, "Speak replies")
            .on_hover_text("Read Panoram's replies and questions aloud. They always show as text too. You can also ask Pano to turn them on or off.")
            .changed()
        {
            voice::set_enabled(speak);
            self.cfg.speak_replies = speak;
            self.cfg.save();
        }
        let mut takeover = !self.cfg.no_takeover;
        if ui
            .checkbox(&mut takeover, "Stop when I use the keyboard or mouse")
            .on_hover_text("Press a key or click while Panoram is doing something and it stops, so you can take over. Panoram stays on, and carries on when you ask it to. Mouse movement, scrolling, Shift/Ctrl/Alt alone and volume keys don't count.")
            .changed()
        {
            takeover::set_enabled(takeover);
            self.cfg.no_takeover = !takeover;
            self.cfg.save();
        }
        // Usage data is part of the Training Program (the row above) since Dec 23, 2026: no switch
        // of its own.
        ui.add_space(4.0);
        ui.separator();
        // Opens on top of settings. A plain row: only the Training Program gets a card.
        if popup::plain_row(ui, "Advanced settings", pal).clicked() {
            self.popups.push(Pop::Advanced);
        }
        ui.separator();
        ui.add_space(4.0);
        // Something went wrong: send this session's log, once, on purpose. And what Panoram learned
        // about the user's apps: plain files, one per app.
        let sent = self.log_sent.lock().ok().and_then(|s| s.clone());
        let sending = sent.as_deref() == Some("Sending…");
        let pressed = ui.add_enabled_ui(!sending, |ui| buttons(ui, &[("Send log", Kind::Secondary), ("Lessons", Kind::Secondary)], pal)).inner;
        let log_button = pressed[0].clone().tip("If something went wrong, send us what happened: this session's log, with what Panoram heard, what it did, and the names of the windows it worked in. Never screenshots, audio or your API key.");
        if log_button.clicked() && !sending {
            self.send_log(ui.ctx());
        }
        if pressed[1]
            .clone()
            .tip("What Panoram learned from your corrections, in one file: names it misheard and lessons about your apps. Delete an entry, or the whole file, to make it forget.")
            .clicked()
        {
            corrections::show();
        }
        if let Some(s) = &sent {
            ui.label(egui::RichText::new(s).small().color(pal.muted));
        }
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            link_to(ui, egui::RichText::new("Privacy").small(), config::PRIVACY_URL);
            link_to(ui, egui::RichText::new("Terms").small(), config::TERMS_URL);
            if link(ui, egui::RichText::new("Delete my data").small()).clicked() {
                self.popups.push(Pop::DeleteData);
            }
        });
        if let Some(m) = self.forget_msg.lock().ok().and_then(|m| m.clone()) {
            ui.label(egui::RichText::new(m).small().color(pal.muted));
        }
    }

    /// The Advanced popup: which models the chosen AI service uses. Read when Panoram is
    /// enabled, so they're locked while it runs.
    fn model_settings(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let p = self.cfg.provider;
        let running = self.engine.is_some();
        ui.label(egui::RichText::new(format!("Models for {}", p.label())).color(pal.text));
        let key = match p {
            Provider::Local => self.cfg.base_url(),
            _ => self.cfg.keys.get(&p).cloned().unwrap_or_default(),
        };
        let list = self.models.get(p, &key, ui.ctx());
        let mut changed = false;
        ui.add_enabled_ui(!running, |ui| {
            let auto = "Auto (recommended)";
            // A fixed label column, so both dropdowns line up and reach the right edge.
            const LABEL_W: f32 = 56.0;
            for (label, id, which) in [("Action", "action_model", 0), ("Router", "router_model", 1)] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.allocate_ui_with_layout(egui::vec2(LABEL_W, BUTTON_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_size(egui::vec2(LABEL_W, BUTTON_H));
                        ui.label(egui::RichText::new(label).color(pal.muted));
                    });
                    let width = ui.available_width();
                    let models = if which == 0 { &mut self.cfg.agent_models } else { &mut self.cfg.router_models };
                    changed |= model_picker(ui, id, models.entry(p).or_default(), auto, &list, width);
                });
            }
        });
        if changed {
            self.cfg.save();
        }
        let note = if running {
            Some("Disable Panoram to change models.")
        } else {
            match list {
                None if p == Provider::Local => Some("Start a model server on this computer to see its models."),
                None => Some("Paste your API key to see every model it can use."),
                Some(models::List::Failed) => Some("Couldn't load the model list. Check your key and connection."),
                _ => None,
            }
        };
        if let Some(note) = note {
            ui.label(egui::RichText::new(note).small().color(pal.muted));
        }
    }

    /// "Delete your data?" Deletes everything this computer sent to Projord's usage database.
    /// Returns true when it should close.
    fn delete_data_confirm(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) -> bool {
        ui.label(
            egui::RichText::new("Everything this computer sent to Projord is deleted: what Panoram heard, whether your commands worked, logs you sent and lessons it learned.")
                .color(pal.text),
        );
        ui.label(
            egui::RichText::new("Training Program recordings are separate: leaving the Training Program deletes those.")
                .small()
                .color(pal.muted),
        );
        ui.add_space(6.0);
        let pressed = buttons(ui, &[("Cancel", Kind::Secondary), ("Delete", Kind::Danger)], pal);
        if pressed[1].clicked() {
            self.delete_data(ui.ctx());
        }
        pressed[0].clicked() || pressed[1].clicked()
    }

    /// Deletes everything this computer sent to Projord's usage database and turns sharing off
    /// (from the window, or "delete my data" by voice). The terms agreement is kept (by law): it
    /// stays tied to the id it was given under.
    fn delete_data(&mut self, ctx: &egui::Context) {
        let (out, ctx, bar) = (self.forget_msg.clone(), ctx.clone(), self.ui.clone());
        // The old id is kept in forget.json until Projord confirms the delete (tried again at each
        // start if it fails), so it's written down before it's replaced.
        if let Err(e) = telemetry::queue_forget(&self.cfg.install_id) {
            let said = format!("Couldn't delete your data: {e}");
            bar.warning(said.clone());
            if let Ok(mut m) = out.lock() {
                *m = Some(said);
            }
            return;
        }
        // Nothing more is sent under the old id, and anything sent later can't be tied to it.
        // An agreement still waiting to be sent goes under the ID it was given under too.
        if self.cfg.agreed_install_id.is_empty() && (!self.cfg.terms_receipt.is_empty() || agreement::agreed_here()) {
            self.cfg.agreed_install_id = self.cfg.install_id.clone();
        }
        let sent_any = !std::mem::take(&mut self.cfg.install_id).is_empty();
        // Every item's Can interrupt goes too, here and in the account (interruptions.rs).
        interruptions::revoke_all();
        self.set_share_usage(false);
        self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        self.cfg.save();
        if let Ok(mut m) = out.lock() {
            *m = Some("Deleting your data\u{2026}".into());
        }
        std::thread::spawn(move || {
            let (said, ok) = if !sent_any {
                ("Nothing was ever sent from this computer.".to_string(), true)
            } else {
                match telemetry::forget_queued() {
                    Ok(_) => ("Your data was deleted.".to_string(), true),
                    Err(e) => (format!("Couldn't delete your data yet: {e:#}. I'll try again each time I start."), false),
                }
            };
            if ok {
                bar.success(said.clone());
            } else {
                bar.warning(said.clone());
            }
            if let Ok(mut m) = out.lock() {
                *m = Some(said);
            }
            ctx.request_repaint();
        });
    }

    /// Turns Panoram on, from the tray icon or by starting it again: Pano starts listening, or
    /// asks for the terms or an AI service first if those aren't done.
    /// The first time Pano starts after first setup (or in a copy updated from before part K),
    /// it says plainly that Panoram starts with the computer, and only then sets it to (part K).
    fn start_notice(&mut self, greeting: Option<String>) -> Option<String> {
        // Not when the name question comes first: the greeting isn't said then (engine.rs).
        if self.cfg.start_told || self.cfg.autostart_off || !profile::name_asked() {
            return greeting;
        }
        self.cfg.start_told = true;
        self.cfg.save();
        if let Err(e) = autostart::set(true) {
            self.ui.log(format!("Couldn't set Panoram to start with the computer: {e:#}"));
        }
        Some(sleep::start_notice(greeting.as_deref()))
    }

    /// Asleep (part K): the bar closes and Panoram listens for its name only. Started asleep by
    /// the computer before setup is done, it turns off instead. `sound`: the sleep chime, for
    /// going to sleep when asked (not when the computer started Panoram asleep).
    fn go_to_sleep(&mut self, ctx: &egui::Context, sound: bool) {
        if let Some(e) = self.agreeing.take() {
            e.stop();
        }
        self.stop();
        // Before the terms, only when asked (turned off by voice while they waited): sleeping
        // listens for its name on this computer, as waiting for "I agree" does, and waking asks
        // for the terms again. Started asleep by the computer before them, it stays off.
        if !(self.cfg.terms_accepted() && self.cfg.connected()) && !sound {
            self.ui.status("Off");
            return;
        }
        if self.sleeper.is_none() {
            if sound {
                chime::play(chime::Sound::Sleep);
            }
            self.sleeper = Some(sleep::Sleeper::spawn(self.ui.clone(), ctx.clone()));
        }
        tester::set_asleep(true);
        self.ui.status("Asleep");
    }

    /// The taskbar button (see [	askbar_button_wanted]). The window behind it stays minimized and
    /// off screen: clicking the button restores it, which turns Pano on and minimizes it again.
    /// Closing it takes the button away; Panoram keeps running by the clock.
    fn taskbar_button(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // The picture over the button: the bubble, not the empty window (taskbar_thumb.rs).
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = frame.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    taskbar_thumb::install(w.hwnd.get());
                }
            }
        }
        #[cfg(not(windows))]
        let _ = frame;
        let (close, minimized) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized));
        if close && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.taskbar_button = false;
            taskbar_thumb::stop();
            self.ui.log("Taskbar button closed: Panoram keeps running by the clock.");
            return;
        }
        match minimized {
            Some(true) => self.taskbar_armed = true,
            Some(false) => {
                if std::mem::take(&mut self.taskbar_armed) {
                    self.ui.log("Taskbar button clicked: turning on.");
                    self.turn_on();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            None => {}
        }
    }

    fn turn_on(&mut self) {
        // Asleep: waking up (the tray icon, starting Panoram again, a panoram:// link).
        tester::set_asleep(false);
        let woken = self.sleeper.take().map(|s| s.stop()).is_some();
        if self.engine.is_some() || self.agreeing.is_some() {
            return;
        }
        // Woken from the tray or by starting Panoram again: it opens as at start.
        if woken {
            overlay::opening();
        }
        if self.cfg.terms_accepted() && self.cfg.connected() {
            self.start();
        } else {
            self.agreeing = Some(Engine::start_agreement(self.cfg.install_id.clone(), self.ui.clone(), self.cfg.connected()));
        }
    }

    /// Sends this session's log to Projord, once, on purpose (the window's button, or "send my
    /// log" by voice).
    fn send_log(&mut self, ctx: &egui::Context) {
        let state = self.log_sent.clone();
        let ctx = ctx.clone();
        let bar = self.ui.clone();
        let id = self.cfg.install_id.clone();
        let keys: Vec<String> = self.cfg.keys.values().cloned().collect();
        if let Ok(mut s) = state.lock() {
            *s = Some("Sending…".into());
        }
        std::thread::spawn(move || {
            let msg = match logs::send_current(&id, &keys) {
                Ok(()) => "Sent. Thank you!".to_string(),
                Err(e) => format!("Couldn't send: {e}"),
            };
            bar.message(if msg.starts_with("Sent") { "Log sent. Thank you!".to_string() } else { msg.clone() });
            if let Ok(mut s) = state.lock() {
                *s = Some(msg);
            }
            ctx.request_repaint();
        });
    }

    fn stop(&mut self) {
        if let Some(e) = self.engine.take() {
            e.stop();
        }
        // A clip Pano was playing stops with it, and the metronome.
        crate::clip::stop();
        crate::connectors::metronome::stop();
        self.ui.status("Idle");
    }
}

/// Shows the pointing hand over anything clickable: buttons, links, checkboxes, drop-downs,
/// "Advanced" headers and Panoram's own round buttons alike. Things that are also dragged (the
/// title bar, sliders, text fields) keep their own cursor, and so does any widget that sets one
/// later in the frame.
fn pointer_on_clickables(ctx: &egui::Context) {
    let hovered = ctx.viewport(|v| v.interact_widgets.hovered.clone());
    let clickable = hovered.into_iter().filter_map(|id| ctx.read_response(id)).any(|r| {
        r.enabled() && r.sense.senses_click() && !r.sense.senses_drag()
    });
    if clickable {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

impl App {
    /// Puts a setting changed in the Projord account (on accounts.projord.com or another
    /// computer) into effect here, the same way a change by voice is.
    fn setting_from_account(&mut self, key: &str, value: &serde_json::Value) {
        use serde_json::Value;
        match (key, value) {
            ("speak_replies", Value::Bool(on)) => {
                voice::set_enabled(*on);
                self.cfg.speak_replies = *on;
                self.cfg.save();
            }
            ("takeover", Value::Bool(on)) => {
                takeover::set_enabled(*on);
                self.cfg.no_takeover = !on;
                self.cfg.save();
            }
            ("safe_listening", Value::Bool(on)) => safe_listening::set(*on),
            ("pano_name", Value::String(n)) if n.is_empty() => name::set(None),
            ("pano_name", Value::String(n)) => {
                if let Some(n) = name::clean(n) {
                    name::set(Some(&n));
                }
            }
            ("language", Value::String(code)) => {
                let Some(l) = lang::by_code(code) else { return };
                let change = settings::Change::Language(l.code);
                let restart = settings::apply(&mut self.cfg, &change);
                self.cfg.save();
                if restart {
                    if let Some(engine) = self.engine.take() {
                        self.start_with(Some(engine.hand_over()), settings::restart_line(&change));
                    }
                }
            }
            ("voice", Value::String(id)) if voices::VOICES.iter().chain(voices::OTHER_VOICES).any(|v| v.id == id) => {
                voice::set_voice(id);
                self.cfg.voice = voice::voice();
                self.cfg.save();
            }
            _ => crate::logs::append("settings", &format!("left a setting from the Projord account alone: {key}")),
        }
    }
}

impl eframe::App for App {
    /// Everything that isn't drawing: runs even while the window is hidden (eframe calls it on
    /// its own then), so the bar, the tray icon and changes made by voice work without it.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Projord confirmed the agreement: keep its receipt, and the agreement mode hands over.
        if let Some(r) = agreement::take_delivered() {
            if agreement::store_receipt(&mut self.cfg, &r).is_ok() {
                self.cfg.save();
                self.ui.log("Projord confirmed the agreement to the terms.");
            }
        }
        // Projord turned down an agreement given here while offline, or the terms changed: Pano
        // stops and asks again, as at the first start.
        if let Some(why) = agreement::take_revoked() {
            self.ui.log(format!("Projord didn't confirm the agreement given here ({why:?}): asking again."));
            if why == agreement::Outcome::KeyChanged {
                // Projord knows this copy's ID with another sealing key: agree again under a new one.
                self.cfg.install_id = uuid::Uuid::new_v4().to_string();
                self.cfg.save();
            }
            // Turned off, it asks the next time it's turned on.
            let was_on = self.engine.is_some() || self.agreeing.is_some();
            if let Some(e) = self.agreeing.take() {
                e.stop();
            }
            self.stop();
            if was_on {
                self.agreeing = Some(Engine::start_agreement(self.cfg.install_id.clone(), self.ui.clone(), self.cfg.connected()));
            }
        }
        // Asked for by voice (care.rs): sending the log, deleting your data.
        for request in care::take_requests() {
            match request {
                care::Request::SendLog => self.send_log(ctx),
                care::Request::DeleteData => self.delete_data(ctx),
            }
        }
        // An update on its way: the bar stays up with the six orbs and how far it is.
        match self.updater.state() {
            updater::State::Installing(v) => {
                let n = updater::percent() / 10 * 10;
                if self.update_shown.as_ref().is_none_or(|(_, shown)| *shown != n) {
                    let guard = self.update_shown.take().map(|(g, _)| g).unwrap_or_else(orb::transfer);
                    self.ui.caption(format!("Updating Panoram to {v}\u{2026} {n}%"));
                    self.update_shown = Some((guard, n));
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
            _ if self.update_shown.take().is_some() => self.ui.clear_caption(),
            _ => {}
        }
        // An update installed: said once, in green.
        if let updater::State::Ready(v) = self.updater.state() {
            if !self.update_said {
                self.update_said = true;
                self.ui.success(format!("Panoram {v} is installed. It starts the next time Panoram starts."));
            }
        }
        if self.taskbar_button {
            self.taskbar_button(ctx, frame);
        }
        if let Some(t) = self.leaving {
            let chimed = t.elapsed() >= chime::Sound::Quit.length();
            // At most a second past the chime, in case the bar can't finish closing.
            let late = t.elapsed() >= chime::Sound::Quit.length() + std::time::Duration::from_secs(1);
            if !self.quitting && (chimed && !overlay::showing() || late) {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if !self.quitting {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }
        }
        // The first intro played to its end: from now on Panoram opens with the start chime.
        if overlay::take_first_intro_finished() && !self.cfg.intro_played {
            self.cfg.intro_played = true;
            self.cfg.save();
        }
        // The tray icon's menu (tray.rs): Turn on, Wake up, Go to sleep, Quit.
        for action in tray::take_actions() {
            match action {
                tray::Action::Quit if self.leaving.is_none() => {
                    if overlay::showing() {
                        // The bar closes as it always does while the chime plays, then Panoram quits.
                        overlay::leave();
                        chime::play(chime::Sound::Quit);
                        self.leaving = Some(std::time::Instant::now());
                    } else {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                tray::Action::Quit => {}
                tray::Action::TurnOn | tray::Action::Wake => self.turn_on(),
                tray::Action::Sleep => self.go_to_sleep(ctx, true),
                tray::Action::SafeListening(on) => safe_listening::set(on),
            }
        }
        // Asleep: the name was heard (the bar is already open), or listening failed.
        if let Some(woke) = self.sleeper.as_ref().and_then(|s| s.take()) {
            self.sleeper = None;
            tester::set_asleep(false);
            match woke {
                sleep::Woke::Name { bar, first } => self.start_full(Some(bar), None, first),
                sleep::Woke::Failed(e) => {
                    self.ui.error(format!("Couldn't listen for Pano's name: {e}"));
                    self.ui.status("Off");
                }
            }
        }
        // Without the window there's no Enable button: Pano turns on as Panoram starts, or goes
        // to sleep when the computer started it.
        if !self.turned_on_at_start {
            self.turned_on_at_start = true;
            if self.start_asleep {
                self.go_to_sleep(ctx, false);
            } else if !window_wanted() {
                self.turn_on();
            }
        }
        // The free model finished starting for a Pano that was waiting on it.
        if free_model::take_ready_for_pano() && self.engine.is_none() {
            self.turn_on();
        }
        // Without the window, starting Panoram again (or a panoram:// link) turns it on.
        if !window_wanted() && link::take_show() {
            self.turn_on();
        }
        tray::set_state(if self.sleeper.is_some() {
            tray::State::Asleep
        } else if self.engine.is_some() || self.agreeing.as_ref().is_some_and(|e| e.is_running()) {
            tray::State::Awake
        } else {
            tray::State::Off
        });
        // Settings changed by voice (settings.rs): save them, and restart the engine in the same
        // bar for a different AI service.
        // Pano told someone who shared usage data that it's part of the Training Program now.
        if usage_notice::take_told() {
            self.cfg.usage_merge_told = true;
            self.cfg.save();
        }
        for change in settings::take_changes() {
            if let settings::Change::ShareUsage(on) = change {
                self.set_share_usage(on);
            } else if settings::apply(&mut self.cfg, &change) {
                self.cfg.save();
                if let Some(engine) = self.engine.take() {
                    self.start_with(Some(engine.hand_over()), settings::restart_line(&change));
                }
            } else {
                self.cfg.save();
            }
        }
        // AI keys from the Projord account (connectors/in_account.rs): added, changed or removed
        // on another computer or the website. Pano starts again when the one in use changed.
        let from_account = connectors::in_account::take_ai_keys();
        if !from_account.is_empty() {
            let in_use = from_account.iter().any(|(p, _)| *p == self.cfg.provider);
            for (p, key) in from_account {
                match key {
                    Some(k) => {
                        self.cfg.keys.insert(p, k);
                    }
                    None => {
                        self.cfg.keys.remove(&p);
                    }
                }
            }
            self.cfg.save();
            connectors::in_account::ai_keys_saved();
            if in_use {
                if let Some(engine) = self.engine.take() {
                    self.start_with(Some(engine.hand_over()), None);
                }
            }
        }
        // An AI service connected by voice: keep it.
        if let Some(c) = connect::take_delivered() {
            let before = self.cfg.provider;
            connect::apply(&mut self.cfg, &c);
            self.cfg.save();
            // Connected from settings while running: start again on it, in the same bar.
            let p = self.cfg.provider;
            if let Some(engine) = self.engine.take() {
                let line = (p != before).then(|| settings::switched_line(p));
                self.start_with(Some(engine.hand_over()), line);
            }
        }
        if self.agreeing.as_ref().is_some_and(|e| !e.is_running()) {
            let done = self.agreeing.take().expect("checked above");
            // Agreed, with an AI service ready: Pano starts at once in the same bar and asks what
            // to do. Otherwise the bar closes (turned off by voice or from the tray icon).
            if self.cfg.terms_accepted() && self.cfg.connected() && self.engine.is_none() {
                // Projord accounts don't have a name yet: "Thanks!" until they do.
                self.start_with(Some(done.hand_over()), Some(agreement::ready_line(None)));
            } else if done.went_to_sleep() {
                // Turned off by voice while the terms waited: asleep, and they're asked again on
                // waking (wake()).
                done.stop();
                self.go_to_sleep(ctx, true);
            }
        }
        // Escape (pressed anywhere) or "disable the program" already stopped the engine: catch
        // the window up.
        if let Some((reason, sleep)) = self.engine.as_ref().filter(|e| !e.is_running()).map(|e| (e.off_reason(), e.went_to_sleep())) {
            if sleep {
                // "Pano, go to sleep" (part K).
                self.go_to_sleep(ctx, true);
            } else {
                self.stop();
                self.ui.status(format!("Off ({reason})"));
            }
        }
        // Voice replies switched by voice: keep the checkbox and the saved setting in step.
        if voice::voice() != self.cfg.voice {
            self.cfg.voice = voice::voice();
            self.cfg.save();
        }
        if voice::enabled() != self.cfg.speak_replies {
            self.cfg.speak_replies = voice::enabled();
            self.cfg.save();
        }
        // Settings kept in the Projord account: changes made here go up, the account's come in.
        let cfg = &self.cfg;
        for (key, value) in account_settings::step(|| account_settings::local(cfg)) {
            self.setting_from_account(&key, &value);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // No window (plan part M): eframe showed it after the first frame; hide it again.
        if !window_wanted() {
            if !self.taskbar_button {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            return;
        }
        pointer_on_clickables(ui.ctx());
        if !self.rounded {
            self.rounded = true;
            round_corners(frame);
        }
        let running = self.engine.is_some();
        // A new version installed in the background is already in place of this copy: it's used
        // the next time Panoram opens. Panoram never closes itself to switch.
        let update = self.updater.state();
        let snap = self.ui.snapshot();
        let pal = theme::palette(ui.visuals().dark_mode);
        // Re-render the logo if the window moved to a display with different scaling.
        if self.logo.as_ref().is_some_and(|l| l.1 != ui.ctx().pixels_per_point()) {
            self.logo = load_logo(ui.ctx());
        }

        // The light behind everything; the panels are see-through so it shows around the cards.
        let page_fill = if self.backdrop {
            backdrop::paint(ui, ui.max_rect(), &self.glass, pal.card);
            egui::Color32::TRANSPARENT
        } else {
            ui.visuals().panel_fill
        };
        let logo = self.logo.as_ref().map(|l| l.0.clone());
        // Cards are glass over the light (the backdrop draws their fill), or plain without it.
        let (card_fill, card_edge) = if self.backdrop {
            (egui::Color32::TRANSPARENT, backdrop::glass_edge(ui.visuals().dark_mode))
        } else {
            (pal.card, egui::Stroke::NONE)
        };
        let mut glass = vec![];
        title_bar(ui, &pal, logo.as_ref(), |ui| {
            // Settings: the usage-data switch and the legal links.
            if gear_button(ui, pal.muted, pal.card).tip("Settings").clicked() && self.popups.is_empty() {
                self.popups.push(Pop::Settings);
            }
            // Chat, left of the gear: opens the chat on the right of the window.
            if chat::button(ui, pal.muted, pal.card)
                .on_hover_text("Chat: what you said and what Panoram said back. Clicking a caption opens it too.")
                .clicked()
            {
                chat::toggle();
            }
            // Testers always see when they're being recorded.
            let recording = tester::live()
                .recording
                .map(|p| format!("Recording {p} for the Training Program. {} pauses.", tester::PAUSE_KEYS))
                .or_else(|| recorder::status().filter(|r| r.active && r.live).map(|r| format!("Recording {} (you asked to be recorded).", r.game)));
            if let Some(what) = recording {
                ui.label(egui::RichText::new("\u{25cf}").color(pal.danger).size(11.0)).on_hover_text(what);
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
        });

        // Right edge of the card and bottom of the content: the window is sized to these.
        let mut content_right = 0.0f32;
        let mut content_bottom = 0.0f32;
        let page = egui::Frame::new()
            .fill(page_fill)
            .inner_margin(egui::Margin::same(PAGE_MARGIN as i8));
        let chat_open = chat::is_open();
        let central = egui::CentralPanel::default().frame(page).show(ui, |ui| {
            // The panel spans the whole window, the chat's part too: keep everything to the card's
            // width (its content plus the 18-point margins), clear of the chat.
            if self.content_w > 0.0 {
                ui.set_max_width(self.content_w + 36.0);
            }
            match &update {
                updater::State::Installing(v) => {
                    ui.label(egui::RichText::new(format!("Updating to {v}…")).small().color(pal.muted));
                    ui.add_space(6.0);
                }
                updater::State::Ready(v) => {
                    ui.label(
                        egui::RichText::new(format!("Version {v} is installed. It starts the next time you open Panoram."))
                            .small()
                            .color(pal.muted),
                    );
                    ui.add_space(6.0);
                }
                updater::State::Idle => {}
            }

            // The card: settings, the main button, and the status line.
            let card = egui::Frame::new()
                .fill(card_fill)
                .stroke(card_edge)
                .corner_radius(egui::CornerRadius::same(backdrop::CARD_RADIUS))
                .inner_margin(egui::Margin::same(18))
                .show(ui, |ui| {
                    if self.content_w > 0.0 {
                        ui.set_max_width(self.content_w);
                    }
                    if !running && start::choosing(&self.cfg) {
                        // The settings grid isn't drawn: keep the card its usual width.
                        if self.content_w <= 0.0 {
                            self.content_w = 352.0;
                        }
                        start::show(&mut self.first, &mut self.cfg, ui, &pal);
                        // An error from an earlier start still shows.
                        if let Some(err) = self.error.clone() {
                            ui.label(egui::RichText::new(err).small().color(pal.danger));
                        }
                    } else {
                        ui.add_enabled_ui(!running, |ui| {
                            let grid = egui::Grid::new("settings").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                                ui.label(egui::RichText::new("AI service").color(pal.muted));
                                let before = self.cfg.provider;
                                dropdown(ui, "provider", self.cfg.provider.label(), FIELD_W, |ui| {
                                    for p in Provider::ALL {
                                        ui.selectable_value(&mut self.cfg.provider, p, p.label());
                                    }
                                });
                                if before != self.cfg.provider {
                                    self.cfg.save();
                                }
                                ui.end_row();
                            });
                            self.content_w = grid.response.rect.width();

                            // The key field: a pill the same size as the main button. With no key,
                            // that button is "Connect", which opens the service's key page.
                            ui.add_space(4.0);
                            ui.scope(|ui| {
                                let r = egui::CornerRadius::same((BUTTON_H / 2.0) as u8);
                                let w = &mut ui.visuals_mut().widgets;
                                for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.noninteractive] {
                                    v.corner_radius = r;
                                }
                                let local = self.cfg.provider == Provider::Local;
                                if local && self.cfg.local_url.trim().is_empty() {
                                    // Fill in a server found on this computer, so there's nothing to type.
                                    if let local::Found::Server(_, url) = self.local.get(ui.ctx()) {
                                        self.cfg.local_url = url.to_string();
                                        self.cfg.save();
                                    }
                                }
                                let (field, hint) = if local {
                                    (&mut self.cfg.local_url, "Model server address, e.g. http://localhost:11434/v1")
                                } else {
                                    (self.cfg.keys.entry(self.cfg.provider).or_default(), "Paste your API key")
                                };
                                let edited = ui.add(
                                    egui::TextEdit::singleline(field)
                                        .password(!local)
                                        .hint_text(hint)
                                        .font(egui::FontId::proportional(15.0))
                                        .align(egui::Align2::LEFT_CENTER)
                                        .margin(egui::Margin::symmetric(20, 0))
                                        .min_size(egui::vec2(ui.available_width(), BUTTON_H))
                                        // Excludes the side margins.
                                        .desired_width(ui.available_width() - 40.0),
                                );
                                // A key is saved the moment it's pasted or typed, so a crash can't
                                // lose it; the server address once the box is left.
                                if (!local && edited.changed()) || (local && edited.lost_focus()) {
                                    self.cfg.save();
                                }
                            });
                        });

                        ui.add_space(6.0);
                        // Pill button: "Connect" (brand blue, with a plug) until there's a key, then
                        // brand blue to enable and a soft neutral pill to disable.
                        let p = self.cfg.provider;
                        let has_key = self.cfg.connected();
                        if !running && !self.cfg.terms_accepted() {
                            // Asked once, and again whenever TERMS_VERSION is bumped.
                            start::terms(ui, &mut self.cfg, &pal);
                        } else if running {
                            if pill_button(ui, "Disable", false, pal.secondary, pal.on_secondary).clicked() {
                                self.stop();
                            }
                        } else if has_key {
                            if pill_button(ui, "Enable", false, pal.primary, pal.on_primary).clicked() {
                                self.start();
                            }
                        } else if pill_button(ui, "Connect", true, pal.primary, pal.on_primary)
                            .tip(p.key_steps())
                            .clicked()
                        {
                            self.error = None;
                            ui.ctx().open_url(egui::OpenUrl::new_tab(p.key_url()));
                        }

                        // Back to the first screen, while nothing is connected yet.
                        if !running && !self.cfg.connected() && self.cfg.terms_accepted() {
                            ui.vertical_centered(|ui| {
                                if link(ui, egui::RichText::new("Other ways to start").small()).clicked() {
                                    self.cfg.chose_start = false;
                                    self.cfg.save();
                                }
                            });
                        }

                        // A problem from starting, or the newest one from a running session.
                        if let Some(err) = self.error.clone().or_else(|| self.ui.last_error()) {
                            ui.label(egui::RichText::new(err).small().color(pal.danger));
                        }
                    }

                    // Not before Panoram can run: the terms, and the first screen, have no status.
                    if running || (self.cfg.terms_accepted() && !start::choosing(&self.cfg)) {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            let (dot, c) = if running { ("●", pal.title) } else { ("○", pal.muted) };
                            ui.colored_label(c, dot);
                            ui.label(egui::RichText::new(&snap.status).color(pal.text));
                        });
                    }
                    if running {
                        ui.label(
                            egui::RichText::new("Say what you want done. You can stop an action anytime.")
                                .small()
                                .color(pal.muted),
                        );
                    }
                    let t = usage::totals();
                    if running || t.requests > 0 {
                        let cached = if t.cached > 0 {
                            format!(" ({} cached)", usage::group(t.cached))
                        } else {
                            String::new()
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "Tokens: {} in{cached} · {} out · {} request{} · {}",
                                usage::group(t.input),
                                usage::group(t.output),
                                t.requests,
                                if t.requests == 1 { "" } else { "s" },
                                match t.usd {
                                    Some(usd) => format!("≈ {}", usage::dollars(usd)),
                                    None => "cost n/a".into(),
                                }
                            ))
                            .small()
                            .color(pal.muted),
                        )
                        .tip("Since you pressed Enable. Includes the speech router and the action model. For Claude the dollar figure is an estimate from Anthropic's standard API prices, and through OpenRouter it's what OpenRouter reports; your bill is the source of truth. Costs aren't built in for OpenAI and Gemini models. A model on this computer costs nothing.");
                    }
                    self.recording_line(ui, &pal);
                });
            content_right = card.response.rect.right();
            self.card_w = card.response.rect.width();
            glass.push(card.response.rect);
            // The card's bottom, not the panel's: the panel always fills the window, so the
            // window could grow but never shrink back.
            content_bottom = card.response.rect.bottom();
        });

        // The chat, right of the card, at its full size even while the window is still widening
        // to fit it: the window's edge uncovers it instead of it sliding in over the card. Once
        // closed, it stays until the window has narrowed past it, so the edge covers it again.
        let narrowing = popup::eased(ui.ctx(), egui::Id::unique("panoram-window-w")).is_some_and(|w| w > self.window_target.x + 1.0);
        if (chat_open || narrowing) && content_right > 0.0 {
            let top = central.response.rect.top() + PAGE_MARGIN;
            // The window's height as shown, so the chat keeps its height while the window shrinks.
            let shown_h = popup::eased(ui.ctx(), egui::Id::unique("panoram-window-h")).unwrap_or(0.0);
            let bottom = self.window_target.y.max(shown_h).max(chat::MIN_HEIGHT) - PAGE_MARGIN;
            let left = content_right + PAGE_MARGIN;
            let rect = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + chat::WIDTH - PAGE_MARGIN, bottom));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                let chat_card = egui::Frame::new()
                    .fill(card_fill)
                    .stroke(card_edge)
                    .corner_radius(egui::CornerRadius::same(backdrop::CARD_RADIUS))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        chat::panel(ui, &self.ui, &pal);
                    });
                glass.push(chat_card.response.rect);
            });
        }

        self.glass = glass;
        self.show_popups(ui.ctx(), &pal);
        // An open popup can need more room than the card.
        content_bottom = content_bottom.max(self.popup_bottom);

        // The window can't be resized by hand: it always matches its content exactly, growing and
        // shrinking as sections open and close.
        if content_right > 0.0 && content_bottom > 0.0 {
            let (chat_w, min_h) = if chat_open {
                (chat::WIDTH, chat::MIN_HEIGHT)
            } else {
                (0.0, 0.0)
            };
            let want = egui::vec2(
                (content_right + PAGE_MARGIN + chat_w).ceil(),
                (content_bottom + PAGE_MARGIN).max(min_h).ceil(),
            );
            self.window_target = want;
            // Eased, so opening or closing a popup or the chat resizes the window smoothly.
            let ctx = ui.ctx();
            let want = egui::vec2(
                popup::ease(ctx, egui::Id::unique("panoram-window-w"), want.x).ceil(),
                popup::ease(ctx, egui::Id::unique("panoram-window-h"), want.y).ceil(),
            );
            let have = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
            if have.is_none_or(|h| (h - want).abs().max_elem() > 0.5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
                ctx.request_repaint();
            }
        }
        // A caption was clicked: bring the window (and its chat) to the front.
        // A caption was clicked, Panoram was started again, or a panoram:// link was opened.
        let shown = link::take_show();
        if chat::take_focus() || shown {
            if shown {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        show_tip(ui.ctx(), &pal);
    }

    fn on_exit(&mut self) {
        tray::remove();
        self.cfg.save();
        if let Some(s) = self.sleeper.take() {
            s.stop();
        }
        self.stop();
        if let Some(e) = self.agreeing.take() {
            e.stop();
        }
        // The tester clip being recorded is finished, so it isn't lost.
        tester::shutdown();
        // The free model's server, if Panoram started it (and only that one).
        free_model::stop();
        // Closing normally ends on the quit chime (skipped if it can't play), unless it already
        // played while the bar closed.
        if self.leaving.is_none() {
            chime::play_and_wait(chime::Sound::Quit);
        }
    }
}

/// A dropdown, the same size and shape as the API key field: a pill [`BUTTON_H`] tall, 15-point
/// text, 20 points in from each side. Every dropdown in Panoram goes through this so they all
/// match the inputs. The menu that opens keeps the normal style.
fn dropdown<R>(ui: &mut egui::Ui, id: &str, selected: &str, width: f32, contents: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<Option<R>> {
    ui.scope(|ui| {
        let r = egui::CornerRadius::same((BUTTON_H / 2.0) as u8);
        let w = &mut ui.visuals_mut().widgets;
        for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open, &mut w.noninteractive] {
            v.corner_radius = r;
        }
        let s = ui.spacing_mut();
        s.interact_size.y = BUTTON_H;
        s.button_padding.x = 20.0;
        egui::ComboBox::from_id_salt(id)
            .selected_text(egui::RichText::new(selected).size(15.0))
            .width(width)
            .show_ui(ui, contents)
    })
    .inner
}

/// A dropdown of the service's models. An empty `model` means Auto, listed first as `auto`.
/// A model saved earlier that the list no longer has stays selectable. Returns true if changed.
fn model_picker(ui: &mut egui::Ui, id: &str, model: &mut String, auto: &str, list: &Option<models::List>, width: f32) -> bool {
    let before = model.clone();
    let shown = if model.is_empty() { auto.to_string() } else { model.clone() };
    dropdown(ui, id, &shown, width, |ui| {
        ui.selectable_value(model, String::new(), auto);
        if !before.is_empty() && !matches!(list, Some(models::List::Ready(l)) if l.contains(&before)) {
            ui.selectable_value(model, before.clone(), before.clone());
        }
        match list {
            Some(models::List::Ready(l)) => {
                for m in l {
                    ui.selectable_value(model, m.clone(), m);
                }
            }
            Some(models::List::Loading) => {
                ui.label(egui::RichText::new("Loading models…").weak());
            }
            _ => {}
        }
    });
    *model != before
}

/// A round, borderless gear button.
/// The logo's size in the title bar, in points.
const LOGO_SIZE: f32 = 18.0;
/// Height of Panoram's own title bar.
const TITLE_H: f32 = 40.0;

/// Panoram's title bar, in place of the system one: the mark and name on the left, minimize and
/// close on the right, as round buttons like the rest of the window. Drag it to move the window.
/// `buttons` adds Panoram's own buttons (chat, settings), right to left, left of minimize.
fn title_bar(ui: &mut egui::Ui, pal: &theme::Palette, logo: Option<&egui::TextureHandle>, buttons: impl FnOnce(&mut egui::Ui)) {
    egui::Panel::top("title_bar")
        .exact_size(TITLE_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin { left: (PAGE_MARGIN + 2.0) as i8, right: 10, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let bar = ui.max_rect();
            // The bar itself drags the window; the buttons, added after, take their own clicks.
            let drag = ui.interact(bar, ui.scope_id().with("drag"), egui::Sense::click_and_drag());
            if drag.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(logo) = logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE)));
                }
                ui.label(egui::RichText::new("Panoram").size(13.5).family(theme::semibold()).color(pal.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if title_button(ui, TitleIcon::Close, pal).on_hover_text("Close").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if title_button(ui, TitleIcon::Minimize, pal).on_hover_text("Minimize").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    buttons(ui);
                });
            });
        });
}

enum TitleIcon {
    Minimize,
    Close,
}

/// A round title-bar button. Close turns red on hover, as people expect.
fn title_button(ui: &mut egui::Ui, icon: TitleIcon, pal: &theme::Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let c = rect.center();
        let close = matches!(icon, TitleIcon::Close);
        let mut ink = pal.muted;
        if resp.hovered() {
            let fill = if close { egui::Color32::from_rgb(0xe5, 0x48, 0x4d) } else { pal.card };
            let fill = if resp.is_pointer_button_down_on() { fill.gamma_multiply(0.85) } else { fill };
            p.circle_filled(c, 15.0, fill);
            ink = if close { egui::Color32::WHITE } else { pal.text };
        }
        let s = egui::Stroke::new(1.6, ink);
        match icon {
            TitleIcon::Minimize => {
                p.line_segment([c + egui::vec2(-5.0, 0.0), c + egui::vec2(5.0, 0.0)], s);
            }
            TitleIcon::Close => {
                p.line_segment([c + egui::vec2(-4.5, -4.5), c + egui::vec2(4.5, 4.5)], s);
                p.line_segment([c + egui::vec2(-4.5, 4.5), c + egui::vec2(4.5, -4.5)], s);
            }
        }
    }
    resp
}

/// Windows 11 gives a borderless window square corners; ask for the usual rounded ones (and the
/// thin border that comes with them). Does nothing on older Windows and other systems.
fn round_corners(frame: &eframe::Frame) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
        if let Ok(h) = frame.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                let pref = DWMWCP_ROUND;
                unsafe {
                    DwmSetWindowAttribute(
                        w.hwnd.get() as _,
                        DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                        &pref as *const _ as *const core::ffi::c_void,
                        std::mem::size_of_val(&pref) as u32,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = frame;
}

fn gear_button(ui: &mut egui::Ui, ink: egui::Color32, hover: egui::Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if resp.hovered() {
            p.circle_filled(rect.center(), 16.0, hover);
        }
        let c = rect.center();
        // Eight teeth, a ring, and a hole.
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::TAU / 8.0;
            let dir = egui::vec2(a.cos(), a.sin());
            p.line_segment([c + dir * 6.0, c + dir * 9.5], egui::Stroke::new(3.2, ink));
        }
        p.circle_stroke(c, 6.2, egui::Stroke::new(2.6, ink));
        p.circle_filled(c, 2.0, ink);
    }
    resp
}

/// Clickable link text, like `ui.link`, underlined on hover or focus. egui puts its underline
/// under the lowest painted letter, so a link with a descender ("Privacy Policy") gets a gap
/// that one without ("Terms of Use") doesn't. This one sits a fixed distance below the
/// baseline, snapped to whole pixels, whatever the letters.
fn link(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    let label = egui::Label::new(text).sense(egui::Sense::click()).selectable(false);
    let (pos, galley, resp) = label.layout_in_ui(ui);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, ui.is_enabled(), galley.text()));
    if ui.is_rect_visible(resp.rect) {
        let color = ui.visuals().hyperlink_color;
        let underline = resp.hovered() || resp.has_focus();
        let painter = ui.painter();
        // The text lands on whole pixels (see epaint's tessellate_text); the line follows it.
        let ppp = ui.ctx().pixels_per_point();
        let origin = (pos * ppp).round() / ppp;
        painter.add(egui::epaint::TextShape::new(origin, galley.clone(), color));
        if underline {
            let px = ppp.round().max(1.0); // line width, in whole physical pixels
            for row in &galley.rows {
                let Some(g) = row.row.glyphs.first() else { continue };
                let baseline = origin.y + row.pos.y + g.pos.y;
                // ~1/10 of the font size under the baseline, where a browser would put it.
                let mut y = ((baseline + g.font_height * 0.1) * ppp).round();
                if px as i32 % 2 == 1 {
                    y += 0.5; // an odd-width line is centred on a pixel's middle
                }
                let y = y / ppp;
                // From the first letter to the end of the last, not the row's full width: in wrapped
                // text a row starts with blank space that puts the link after the words before it.
                let Some(last) = row.row.glyphs.last() else { continue };
                let x0 = origin.x + row.pos.x + g.pos.x;
                let x1 = origin.x + row.pos.x + last.pos.x + last.advance_width;
                painter.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], egui::Stroke::new(px / ppp, color));
            }
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A [`link`] that opens `url` in the browser.
fn link_to(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>, url: &str) -> egui::Response {
    let resp = link(ui, text);
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    resp
}

/// A full-width pill button with its label centered, optionally led by a plug icon.
fn pill_button(ui: &mut egui::Ui, label: &str, plug: bool, fill: egui::Color32, text: egui::Color32) -> egui::Response {
    let size = egui::vec2(ui.available_width(), BUTTON_H);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if resp.is_pointer_button_down_on() {
            fill.gamma_multiply(0.85)
        } else if resp.hovered() {
            fill.gamma_multiply(0.93)
        } else {
            fill
        };
        let fill = egui::Color32::from_rgb(fill.r(), fill.g(), fill.b());
        let p = ui.painter();
        p.rect_filled(rect, egui::CornerRadius::same((BUTTON_H / 2.0) as u8), fill);
        let galley = p.layout_no_wrap(label.into(), egui::FontId::new(16.0, theme::semibold()), text);
        let (icon, gap) = if plug { (12.0, 8.0) } else { (0.0, 0.0) };
        let left = rect.center().x - (icon + gap + galley.size().x) / 2.0;
        if plug {
            paint_plug(p, egui::pos2(left + icon / 2.0, rect.center().y), text);
        }
        p.galley(egui::pos2(left + icon + gap, rect.center().y - galley.size().y / 2.0), galley, text);
    }
    resp
}

/// What a button does, which sets its colors: the main action, an ordinary one, or one that
/// deletes or leaves.
#[derive(Clone, Copy)]
enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// Panoram's one button: a pill as tall as the main button, as wide as the room it's given.
fn button(ui: &mut egui::Ui, label: &str, kind: Kind, pal: &theme::Palette) -> egui::Response {
    let (fill, text) = match kind {
        Kind::Primary => (pal.primary, pal.on_primary),
        Kind::Secondary => (pal.secondary, pal.on_secondary),
        Kind::Danger => (pal.secondary, pal.danger),
    };
    pill_button(ui, label, false, fill, text)
}

/// Buttons that go together, two to a row and evenly split; an odd one out takes a row alone.
fn buttons(ui: &mut egui::Ui, items: &[(&str, Kind)], pal: &theme::Palette) -> Vec<egui::Response> {
    const GAP: f32 = 8.0;
    let w = ui.available_width();
    let mut out = vec![];
    for row in items.chunks(2) {
        let each = if row.len() == 2 { (w - GAP) / 2.0 } else { w };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (label, kind) in row {
                let r = ui.allocate_ui(egui::vec2(each, BUTTON_H), |ui| {
                    ui.set_width(each);
                    button(ui, label, *kind, pal)
                });
                out.push(r.inner);
            }
        });
    }
    out
}

/// A small upright plug: two prongs, a rounded body, and a short cord.
fn paint_plug(p: &egui::Painter, c: egui::Pos2, ink: egui::Color32) {
    let prong = egui::Stroke::new(2.0, ink);
    for dx in [-3.0, 3.0] {
        p.line_segment([egui::pos2(c.x + dx, c.y - 9.0), egui::pos2(c.x + dx, c.y - 4.5)], prong);
    }
    let body = egui::Rect::from_min_max(egui::pos2(c.x - 6.0, c.y - 5.0), egui::pos2(c.x + 6.0, c.y + 2.5));
    p.rect_filled(body, egui::CornerRadius::same(3), ink);
    let neck = egui::Rect::from_min_max(egui::pos2(c.x - 2.5, c.y + 2.0), egui::pos2(c.x + 2.5, c.y + 5.5));
    p.rect_filled(neck, egui::CornerRadius::ZERO, ink);
    p.line_segment([egui::pos2(c.x, c.y + 5.0), egui::pos2(c.x, c.y + 9.0)], prong);
}

/// The header logo, pre-scaled to the exact number of screen pixels it's drawn at. Shrinking the
/// 256 px mark on the GPU skips most of its pixels and leaves jagged edges; a Lanczos resize on
/// premultiplied colors keeps the curves smooth without dark fringes.
fn load_logo(ctx: &egui::Context) -> Option<(egui::TextureHandle, f32)> {
    let ppp = ctx.pixels_per_point();
    let px = (LOGO_SIZE * ppp).round().max(1.0) as u32;
    let mut img = image::load_from_memory(LOGO_PNG).ok()?.to_rgba8();
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
    let img = image::imageops::resize(&img, px, px, image::imageops::FilterType::Lanczos3);
    let color = egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], img.as_raw());
    Some((ctx.load_texture("panoram-logo", color, egui::TextureOptions::LINEAR), ppp))
}

const TIP_KEY: &str = "panoram_tip";
/// Hover text wraps at this width.
const TIP_WIDTH: f32 = 280.0;

/// Hover text in a small window of its own, so it can reach past the edges of Panoram's small
/// window instead of being cut off by them. Shown once the pointer rests on the widget.
trait Tip {
    fn tip(self, text: impl Into<String>) -> Self;
}

impl Tip for egui::Response {
    fn tip(self, text: impl Into<String>) -> Self {
        if self.hovered() {
            let ctx = &self.ctx;
            if ctx.input(|i| i.pointer.time_since_last_movement()) >= 0.35 {
                let origin = ctx
                    .input(|i| i.viewport().inner_rect)
                    .map(|r| r.min)
                    .unwrap_or_default();
                let at = origin + self.rect.left_bottom().to_vec2() + egui::vec2(0.0, 6.0);
                let text: String = text.into();
                ctx.data_mut(|d| d.insert_temp(egui::Id::unique(TIP_KEY), (text, at)));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(400));
            }
        }
        self
    }
}

/// Draws this frame's hover text, if any, in its own borderless, always-on-top window.
fn show_tip(ctx: &egui::Context, pal: &theme::Palette) {
    let Some((text, at)) =
        ctx.data_mut(|d| d.remove_temp::<(String, egui::Pos2)>(egui::Id::unique(TIP_KEY)))
    else {
        return;
    };
    let pad = egui::vec2(12.0, 8.0);
    let font = egui::TextStyle::Body.resolve(&ctx.global_style());
    let galley = ctx.fonts_mut(|f| f.layout(text, font, pal.text, TIP_WIDTH));
    let size = galley.size() + pad * 2.0;
    let (card, muted) = (pal.card, pal.muted);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(TIP_KEY),
        egui::ViewportBuilder::default()
            .with_title("Panoram tip")
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(false)
            .with_resizable(false)
            .with_position(at)
            .with_inner_size(size),
        move |ctx, _| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(card)
                        .stroke(egui::Stroke::new(1.0, muted.gamma_multiply(0.4))),
                )
                .show(ctx, |ui| {
                    let rect = ui.max_rect();
                    ui.painter()
                        .galley(rect.min + pad, galley.clone(), egui::Color32::WHITE);
                });
        },
    );
}

// Panoram: hands-free, voice-driven PC control.
// Copyright (c) 2026 PROJORD LLC. Licensed under the MIT License (see LICENSE).
#![cfg_attr(any(not(debug_assertions), feature = "local-servers"), windows_subsystem = "windows")]

mod about;
mod net;
mod computer_key;
mod answering;
mod actor;
#[cfg(test)]
mod reply_speed;
mod lang;
mod latency;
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
#[cfg(test)]
mod bar_snapshots;
#[cfg(not(windows))]
mod bar_window;
mod bar_media;
mod bar_style;
mod brain;
mod chime;
mod child;
mod waits;
mod ripple;
mod ease;
mod clip;
mod fade;
mod config;
mod connect;
mod connectors;
mod conversation;
mod settings;
mod setup_ai;
mod screen_lock;
mod setup_model;
mod model_update;
mod sleep;
mod history;
mod home;
mod tray;
mod care;
mod training_voice;
mod local_router;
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
mod closed_tasks;
mod exact;
mod flights;
mod weather;
mod found_sounds;
mod game;
mod game_remote;
mod gate;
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
mod lanes;
mod maths_reader;
mod lessons;
mod location;
mod lock;
mod local;
mod local_trust;
mod own_ai;
mod logs;
mod looks;
mod media;
mod meter;
mod name;
mod notices;
mod now;
mod input_gate;
mod other_apps;
mod audio_devices;
mod user_dirs;
mod one_account;
mod orb;
mod overlay;
mod aec;
mod playback;
mod player;
mod pointer;
mod recorder;
mod redact;
mod router;
mod router_model;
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
mod stream;
mod takeover;
mod taskset;
mod telemetry;
mod tester;
mod truth;
mod touch;
mod ui_state;
mod turn_wait;
mod give_way;
mod updater;
mod usage;
mod userinput;
mod vault;
mod voice;
mod voices;
mod speaker;
mod speaking;
mod turn_end;
mod spoken;
mod daisy;
mod uncover;
mod moments;
mod tone;
mod usage_notice;
mod heard_fixes;
mod hearing_tools;
mod corrections;
mod taskbar_thumb;
mod interrupt;
mod interruptions;
mod permissions;
mod wallet;
mod whisper;
mod pronounce;
mod phones;
mod own_words;
mod profile;
mod projord;
mod voice_check;
mod voiceprint;
mod wake;
mod wav;
mod fetch;
mod fonts;
mod bundle;
mod widgets;
#[cfg(windows)]
mod win32;

use config::Config;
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
    // `Panoram --quit` (link.rs): the running copy closes as Quit does, quietly, sealing the
    // Training Program's recording first; this waits for it. Exit code 0: no copy runs now.
    if std::env::args().nth(1).as_deref() == Some("--quit") {
        match link::quit_running(link::QUIT_WAIT) {
            Ok(closed) => {
                println!("{}", if closed { "Panoram closed." } else { "Panoram wasn't running." });
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{e:#}");
                std::process::exit(1);
            }
        }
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

    // What Projord's router model is trained on: the router request Panoram sends (projord-ai/training/gate).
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

    // Checks that Projord's AI accepts Panoram's tools: `Panoram --tool-check`.
    if std::env::args().nth(1).as_deref() == Some("--tool-check") {
        let s = Config::load().run_settings();
        match agent::tool_check(&s) {
            Ok(r) => println!("Projord's AI accepted the tools. {r}"),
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
    if std::env::args().nth(1).as_deref() == Some("--computer-key-check") {
        match computer_key::check() {
            Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
            Err(e) => println!("computer key check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--check-bench") {
        for line in tester::check_bench() {
            println!("{line}");
        }
        return Ok(());
    }
    // Reads a recording's video (an open one, from the manual recorder) and counts its frames,
    // their time span and size: `Panoram --video-check <folder>`.
    if std::env::args().nth(1).as_deref() == Some("--video-check") {
        let dir = std::path::PathBuf::from(std::env::args().nth(2).unwrap_or_default());
        let file = std::fs::read(dir.join(recorder::VIDEO_FILE)).unwrap_or_default();
        match panoram_av1::ivf::packets(&file) {
            Some(p) => {
                let ms = p.last().map(|l| l.0).unwrap_or(0).saturating_sub(p.first().map(|f| f.0).unwrap_or(0));
                println!("{} frames over {:.1} s, {} bytes", p.len(), ms as f64 / 1000.0, file.len());
            }
            None => println!("{} isn't a whole video", dir.join(recorder::VIDEO_FILE).display()),
        }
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
    if std::env::args().nth(1).as_deref() == Some("--model-check") {
        let a: Vec<String> = std::env::args().collect();
        let (name, dir) = (a.get(2).map(String::as_str).unwrap_or(""), a.get(3).map(String::as_str).unwrap_or(""));
        match model_update::engine_check(name, std::path::Path::new(dir)) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                println!("model check failed: {e:#}");
                std::process::exit(1);
            }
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
        match router::check(rounds) {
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
        match r {
            Ok(s) => println!("{s}"),
            Err(e) => println!("follow-up check failed: {e:#}"),
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("--search-check") {
        match ask::search_check() {
            Ok(s) => println!("{s}"),
            Err(e) => println!("search check failed: {e:#}"),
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
    if matches!(std::env::args().nth(1).as_deref(), Some("--say-lines" | "--say-mixed" | "--hear-list" | "--hear-words" | "--speech-quantize")) {
        let a: Vec<String> = std::env::args().collect();
        let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        let r = match arg(1) {
            "--say-lines" | "--say-mixed" => hearing_tools::say_lines(arg(2), arg(3)),
            "--hear-list" => hearing_tools::hear_list(arg(2), arg(3)),
            "--hear-words" => hearing_tools::hear_words(arg(2), arg(3)),
            _ => hearing_tools::quantize(arg(2), arg(3), a.get(4).map(String::as_str).unwrap_or(hearing_tools::DEFAULT_KIND)),
        };
        match r {
            Ok(s) => println!("{s}"),
            Err(e) => {
                println!("{} failed: {e:#}", arg(1));
                std::process::exit(1);
            }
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
    if std::env::args().nth(1).as_deref() == Some("--turn-clips-check") {
        let path = std::env::args().nth(2).unwrap_or_default();
        match tester::turn_clips::check_file(std::path::Path::new(&path)) {
            Ok(r) => println!("{r}"),
            Err(e) => eprintln!("pause clips check failed: {e:#}"),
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
    // An option this build doesn't have (a tool asked an older build for a newer flag): said and
    // refused, never Panoram opening with its microphone on (Dec 25, 2026).
    if let Some(a) = std::env::args().nth(1).filter(|a| unknown_option(a)) {
        eprintln!("Panoram: unknown option {a}");
        std::process::exit(2);
    }

    gui()
}

/// A first argument that looks like an option but isn't one the app itself starts with (at sign-in,
/// after an update). panoram:// links never get here (`link::started_by_link`).
fn unknown_option(a: &str) -> bool {
    a.starts_with("--") && a != autostart::AT_SIGN_IN && a != updater::UPDATED
}

/// Whether Panoram gets a taskbar button: opened by the user (not by the computer at sign-in), so it
/// can be pinned. The button shows nothing; clicking it turns Pano on or puts it to sleep, and
/// closing it quits Panoram. Not on a Mac, where the Dock icon does the same (link.rs).
fn taskbar_button_wanted() -> bool {
    !cfg!(target_os = "macos") && !std::env::args().any(|a| a == autostart::AT_SIGN_IN)
}

/// Starts Panoram, unless a copy is already running: then that copy turns on and this one exits.
/// eframe runs the program around a hidden window, which carries the taskbar button and wakes
/// the tray, links, the updater and sleep through its `egui::Context`.
fn gui() -> eframe::Result {
    // Started by the copy before an update (updater::restart): that copy closes first.
    if std::env::args().any(|a| a == updater::UPDATED) {
        if let Err(e) = link::quit_running(std::time::Duration::from_secs(20)) {
            crate::logs::append("event", &format!("after an update, the old copy didn't close: {e:#}"));
        }
    }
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
    viewport = viewport.with_position([-32000.0, -32000.0]);
    let options = eframe::NativeOptions {
        viewport: viewport
            // No window (plan part M): everything is in the bar, by voice, and the tray icon.
            .with_visible(taskbar_button_wanted())
            .with_taskbar(taskbar_button_wanted())
            .with_inner_size([440.0, 400.0])
            .with_resizable(false)
            .with_maximize_button(false)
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
    /// Checks for a newer release on start and installs it without asking.
    updater: updater::Updater,
    /// The bar said an update is installed (once).
    update_said: bool,
    /// The installed version was started to take over (updater::restart).
    update_restarted: bool,
    /// While an update downloads and installs: the orb split into six (which keeps the bar up)
    /// and the last percent shown.
    update_shown: Option<(orb::Activity, u64)>,
    /// Turned on once as Panoram started.
    turned_on_at_start: bool,
    /// Started by the computer at sign-in, with setup done: it starts asleep (part K).
    start_asleep: bool,
    /// The taskbar button is showing (see [`taskbar_button_wanted`]), and it has been minimized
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
    /// Closing for `Panoram --quit`: no quit chime.
    quiet_quit: bool,
}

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
        telemetry::start_counting();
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
        // The licences of others' work in Panoram, on disk beside its data (notices.rs).
        std::thread::spawn(notices::keep);
        // "Can interrupt" (interruptions.rs): scheduled alerts fire, and the one connection to
        // Projord for live ones opens only while an allowed connector needs it.
        interruptions::start();
        // Testers record while Panoram is open.
        tester::start();
        let ui_handle = UiHandle::new(cc.egui_ctx.clone());
        // Started by the computer at sign-in (autostart.rs), with setup done and the user told it
        // would: it starts asleep, silent and with nothing on screen (part K).
        // Restarted into a new version while asleep (updater.rs): it stays asleep.
        let start_asleep = (std::env::args().any(|a| a == updater::UPDATED)
            || std::env::args().any(|a| a == autostart::AT_SIGN_IN) && cfg.start_told)
            && agreed
            && cfg.set_up();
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
        // Not agreed yet, or no Projord account yet: Pano asks by voice, in the bar.
        let agreeing = (!agreed || !cfg.set_up())
            .then(|| Engine::start_agreement(cfg.install_id.clone(), ui_handle.clone(), account::is_signed_in()));
        Self {
            agreeing,
            updater: {
                // Checked again when the computer is locked or unlocked (screen_lock.rs). Model
                // updates follow the same events (model_update.rs).
                let u = updater::Updater::spawn(cc.egui_ctx.clone());
                // A Projord server that answers "too old" (426) starts a check at once (net.rs).
                let now = u.clone();
                net::on_too_old(move || now.check_now());
                model_update::check(true);
                let again = u.clone();
                screen_lock::on_change(move || {
                    again.check_again();
                    model_update::check(false);
                });
                u
            },
            cfg,
            ui: ui_handle,
            engine: None,
            update_said: false,
            update_restarted: false,
            update_shown: None,
            turned_on_at_start: false,
            start_asleep,
            taskbar_button: taskbar_button_wanted(),
            taskbar_armed: false,
            quitting: false,
            leaving: None,
            sleeper: None,
            quiet_quit: false,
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
        // Nothing but setup until it's finished: the terms agreed and the account made (setup_ai.rs).
        if !setup_ai::ai_ready(&self.cfg) {
            self.ui.log("Finish setting up first: agree to the terms.");
            return;
        }
        let s = self.cfg.run_settings();
        if self.cfg.install_id.is_empty() {
            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        }
        self.cfg.save();
        self.ui.clear();
        usage::reset();
        self.ui.status("Starting…");
        let greeting = self.start_notice(greeting);
        self.engine = Some(match first {
            Some(first) => Engine::start_woken(s, self.ui.clone(), bar, greeting, Some(first)),
            None => Engine::start_with(s, self.ui.clone(), bar, greeting),
        });
    }

    /// Keeps the old usage-sharing setting and saves; it sends nothing now (usage data is part of
    /// the Training Program) and only decides whether usage_notice.rs tells them so. Only "Delete
    /// my data" turns it off.
    fn set_share_usage(&mut self, on: bool) {
        self.cfg.share_usage = on;
        self.cfg.usage_asked = true;
        if on && self.cfg.install_id.is_empty() {
            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        }
        self.cfg.save();
    }

    /// Deletes everything this computer sent to Projord's usage database, forgets what Pano
    /// learned (pauses, pronunciations, and Pano's tone, here and in the account) and turns sharing off ("delete my data" by voice). The terms agreement is kept (by law): it
    /// stays tied to the id it was given under.
    fn delete_data(&mut self, ctx: &egui::Context) {
        let (ctx, bar) = (ctx.clone(), self.ui.clone());
        // The old id is kept in forget.json until Projord confirms the delete (tried again at each
        // start if it fails), so it's written down before it's replaced.
        if let Err(e) = telemetry::queue_forget(&self.cfg.install_id) {
            let said = format!("Couldn't delete your data: {e}");
            bar.warning(said);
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
        // What Pano learned on this computer goes too: how they pause and how they say words.
        turn_wait::forget_all();
        own_words::forget_all();
        // Pano's tone: here now, from the account at the next check, then every computer (tone.rs).
        tone::forget_all();
        self.set_share_usage(false);
        self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        self.cfg.save();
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
                bar.success(said);
            } else {
                bar.warning(said);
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
        if !self.cfg.set_up() && !sound {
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
        self.updater.check_again();
        model_update::check(false);
        // A version already installed takes over on the next frame (see update()).
        ctx.request_repaint();
    }

    /// Pano is on and listening (not asleep, not off): what the tray icon shows as awake.
    fn awake(&self) -> bool {
        self.sleeper.is_none() && (self.engine.is_some() || self.agreeing.as_ref().is_some_and(|e| e.is_running()))
    }

    /// The taskbar button, or the Dock icon on a Mac: turns Pano on, or when it's already on,
    /// brings the bar up listening. A click never puts Pano to sleep (that's by voice or the tray
    /// icon): before, a click on a Pano that had gone quiet put it to sleep with the stop sound
    /// (owner, Dec 25, 2026).
    fn clicked(&mut self, from: &str) {
        if self.awake() {
            self.ui.log(format!("{from} clicked: Pano is on; showing the bar."));
            self.ui.caption("Listening");
        } else {
            self.ui.log(format!("{from} clicked: turning on."));
            self.turn_on();
        }
    }

    /// The taskbar button (see [	askbar_button_wanted]). The window behind it stays minimized and
    /// off screen: clicking the button restores it, which turns Pano on (or shows the bar when it's
    /// on) and minimizes it again. Closing it quits Panoram.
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
            // Quits as the tray icon's Quit does: held open until the bar has closed and the
            // quit chime played.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ui.log("Taskbar button closed: quitting.");
            tray::queue(tray::Action::Quit);
            return;
        }
        match minimized {
            Some(true) => self.taskbar_armed = true,
            Some(false) => {
                if std::mem::take(&mut self.taskbar_armed) {
                    self.clicked("Taskbar button");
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
        if self.cfg.set_up() {
            self.start();
        } else {
            self.agreeing = Some(Engine::start_agreement(self.cfg.install_id.clone(), self.ui.clone(), account::is_signed_in()));
        }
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
            ("home_place", Value::String(p)) => crate::profile::set_home_place(p),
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
            ("ai", Value::String(v)) => {
                if own_ai::from_account(&mut self.cfg, v) {
                    self.cfg.save();
                    if let Some(engine) = self.engine.take() {
                        let line = own_ai::service_line(&self.cfg).map_or_else(|| own_ai::PROJORD_CHOSEN.to_string(), |s| format!("Connected to {s}."));
                        self.start_with(Some(engine.hand_over()), Some(line));
                    }
                }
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
                self.agreeing = Some(Engine::start_agreement(self.cfg.install_id.clone(), self.ui.clone(), account::is_signed_in()));
            }
        }
        // Asked for by voice (care.rs): deleting your data.
        for request in care::take_requests() {
            match request {
                care::Request::DeleteData => self.delete_data(ctx),
            }
        }
        // An update on its way: the bar stays up with the six orbs and how far it is. Asleep,
        // nothing shows: it installs quietly.
        match self.updater.state() {
            updater::State::Installing(v) if self.sleeper.is_none() => {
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
        // An update installed: while Pano is asleep, the new version takes over at once (asleep
        // too); while it's on, it's said once, in green, and waits for sleep.
        if let updater::State::Ready(v) = self.updater.state() {
            if self.sleeper.is_some() && !self.update_restarted {
                self.update_restarted = true;
                if let Err(e) = updater::restart() {
                    self.ui.log(format!("Couldn't start Panoram {v}: {e:#}"));
                }
            } else if self.sleeper.is_none() && !self.update_said {
                self.update_said = true;
                self.ui.success(format!("Panoram {v} is installed. It starts the next time Pano goes to sleep."));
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
        // `Panoram --quit` from another process (link.rs): closes now, without the chime.
        if link::take_quit() && !self.quitting {
            self.quiet_quit = true;
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
            } else {
                self.turn_on();
            }
        }
        // Without the window, starting Panoram again (or a panoram:// link) turns it on.
        if link::take_show() {
            self.turn_on();
        }
        // macOS: the Dock icon does what the taskbar button does elsewhere.
        link::listen_for_dock();
        if link::take_toggle() {
            self.clicked("Dock icon");
        }
        tray::set_state(if self.sleeper.is_some() {
            tray::State::Asleep
        } else if self.engine.is_some() || self.agreeing.as_ref().is_some_and(|e| e.is_running()) {
            tray::State::Awake
        } else {
            tray::State::Off
        });
        // Settings changed by voice (settings.rs): save them, and restart the engine in the same
        // bar when a change needs it.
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
        // Pano told someone whose own AI was removed (keys.rs): not said again.
        if keys::take_told() {
            self.cfg.old_ai_notice = false;
            self.cfg.save();
        }
        // The AI chosen by voice (own_ai.rs, in setup or while awake): kept, and Pano starts again
        // with it in the same bar, saying what it's connected to.
        for (choice, line) in own_ai::take_delivered() {
            let changed = own_ai::apply(&mut self.cfg, &choice);
            self.cfg.save();
            if changed {
                self.ui.log(format!("The AI is now {}.", own_ai::account_value(&self.cfg)));
                if let Some(engine) = self.engine.take() {
                    self.start_with(Some(engine.hand_over()), line);
                }
            }
        }
        if self.agreeing.as_ref().is_some_and(|e| !e.is_running()) {
            let done = self.agreeing.take().expect("checked above");
            // Set up: Pano starts at once in the same bar and asks what to do. Otherwise the bar
            // closes (turned off by voice or from the tray icon).
            if self.cfg.set_up() && self.engine.is_none() {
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

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // No window (plan part M): eframe showed it after the first frame; hide it again. Behind
        // the taskbar button it stays, minimized and off screen.
        if !self.taskbar_button {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    fn on_exit(&mut self) {
        // Projord's server hears the conversation ended (its card can sleep), sent while the rest
        // closes and waited on briefly at the end.
        let closing = projord::end_conversation("Panoram quit");
        tray::remove();
        self.cfg.save();
        if let Some(s) = self.sleeper.take() {
            s.stop();
        }
        self.stop();
        if let Some(e) = self.agreeing.take() {
            e.stop();
        }
        // Ollama or LM Studio's server, if Panoram started it for the paired model (local.rs).
        local::stop_started();
        // The tester clip being recorded is finished, so it isn't lost.
        tester::shutdown();
        // Closing normally ends on the quit chime (skipped if it can't play), unless it already
        // played while the bar closed.
        if self.leaving.is_none() && !self.quiet_quit {
            chime::play_and_wait(chime::Sound::Quit);
        }
        if let Some(rx) = closing {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod start_tests {
    #[test]
    fn an_unknown_option_never_opens_panoram() {
        assert!(super::unknown_option("--hear-words-v2"));
        assert!(!super::unknown_option(crate::autostart::AT_SIGN_IN));
        assert!(!super::unknown_option(crate::updater::UPDATED));
        assert!(!super::unknown_option("panoram://open"));
    }
}

// Panoram: hands-free, voice-driven PC control.
// Copyright (c) 2026 PROJORD LLC. Licensed under the MIT License (see LICENSE).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod brain;
mod chat;
mod config;
mod data;
mod desktop;
mod ears;
mod engine;
mod eyes;
mod hands;
mod hotkey;
mod knowledge;
mod llm;
mod lessons;
mod logs;
mod meter;
mod models;
mod overlay;
mod playback;
mod pointer;
mod router;
mod screen;
mod selftest;
mod sheets;
mod telemetry;
mod theme;
mod touch;
mod ui_state;
mod updater;
mod usage;
mod userinput;
mod voice;
mod whisper;

use config::{Config, Provider};
use eframe::egui;
use engine::Engine;
use ui_state::UiHandle;

/// The Panoram mark (256 px, transparent), used for the window/taskbar icon and the header.
const LOGO_PNG: &[u8] = include_bytes!("../assets/panoram-256.png");

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--self-test") {
        if let Err(e) = selftest::run(args.next()) {
            eprintln!("self-test failed: {e:#}");
            std::process::exit(1);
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

    // Checks that the AI service accepts Panoram's tools: `Panoram --tool-check`.
    if std::env::args().nth(1).as_deref() == Some("--tool-check") {
        let s = Config::load().run_settings();
        match agent::tool_check(&s) {
            Ok(r) => println!("{} accepted the tools. {r}", s.provider.label()),
            Err(e) => eprintln!("tool check failed: {e:#}"),
        }
        return Ok(());
    }

    // Shows which notes and live context a request would get: `Panoram --notes "open chrome"`.
    if std::env::args().nth(1).as_deref() == Some("--notes") {
        let text = std::env::args().skip(2).collect::<Vec<_>>().join(" ");
        println!("{}", knowledge::notes_for(&text, ""));
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default().with_title("Panoram");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            // A first guess: from the first frame on, the window sizes itself to its content.
            .with_inner_size([440.0, 400.0])
            .with_resizable(false)
            .with_maximize_button(false),
        ..Default::default()
    };
    eframe::run_native("Panoram", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct App {
    cfg: Config,
    ui: UiHandle,
    engine: Option<Engine>,
    error: Option<String>,
    /// The header logo and the display scale it was rendered for.
    logo: Option<(egui::TextureHandle, f32)>,
    /// Inner width of the card, measured from the settings grid on the previous frame (0 until then).
    /// Keeps the card, and so the window, exactly as wide as its content.
    content_w: f32,
    /// Checks for a newer release on start and installs it without asking.
    updater: updater::Updater,
    /// The models each service offers, for the Advanced dropdowns.
    models: models::Catalog,
    /// What happened to the last "Send log" (shown in the settings menu), if it was pressed.
    log_sent: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

/// Space around the page, the width of the settings fields, and the main button's height.
const PAGE_MARGIN: f32 = 18.0;
const FIELD_W: f32 = 270.0;
const BUTTON_H: f32 = 46.0;
/// Header logo size, in points.
const LOGO_SIZE: f32 = 34.0;

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut cfg = Config::load();
        // Turned on before the one-time question existed: that's already a yes.
        cfg.usage_asked |= cfg.share_usage;
        telemetry::set_enabled(cfg.share_usage);
        voice::set_enabled(cfg.speak_replies);
        telemetry::set_accepted(cfg.terms_accepted());
        if cfg.dev_upload_logs {
            if cfg.install_id.is_empty() {
                cfg.install_id = uuid::Uuid::new_v4().to_string();
                cfg.save();
            }
            logs::start_dev_upload(cfg.install_id.clone(), cfg.keys.values().cloned().collect());
            telemetry::set_dev(true);
        }
        Self {
            updater: updater::Updater::spawn(cc.egui_ctx.clone()),
            cfg,
            ui: UiHandle::new(cc.egui_ctx.clone()),
            engine: None,
            error: None,
            logo: {
                theme::install(&cc.egui_ctx);
                load_logo(&cc.egui_ctx)
            },
            content_w: 0.0,
            models: models::Catalog::default(),
            log_sent: Default::default(),
        }
    }

    fn start(&mut self) {
        let s = self.cfg.run_settings();
        if s.api_key.is_empty() {
            self.error = Some("Enter an API key first.".into());
            return;
        }
        self.error = None;
        if self.cfg.install_id.is_empty() {
            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
        }
        self.cfg.save();
        self.ui.clear();
        usage::reset();
        // Sends nothing unless usage sharing is on; ready in case it's turned on mid-session.
        telemetry::start_session(&s, &self.cfg.install_id);
        self.ui.status("Starting…");
        self.engine = Some(Engine::start(s, self.ui.clone()));
    }

    /// Turns usage sharing on or off (from the one-time question or settings) and saves.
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
        // Spoken replies: off by default. Saying "turn on voice replies" or "be quiet" flips it too.
        let mut speak = self.cfg.speak_replies;
        if ui
            .checkbox(&mut speak, "Speak replies")
            .on_hover_text("Read Panoram's replies and questions aloud. They always show as captions under the bubble. You can also say \"turn on voice replies\" or \"be quiet\".")
            .changed()
        {
            voice::set_enabled(speak);
            self.cfg.speak_replies = speak;
            self.cfg.save();
        }
        ui.add_space(4.0);
        let mut share = self.cfg.share_usage;
        if ui
            .checkbox(&mut share, "Share usage data")
            .on_hover_text("What Panoram heard and whether each command worked. Never screenshots, audio or your API key.")
            .changed()
        {
            self.set_share_usage(share);
        }
        ui.label(egui::RichText::new("Helps us find where commands fail.").small().color(pal.muted));
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        // Something went wrong: send this session's log, once, on purpose.
        let sent = self.log_sent.lock().ok().and_then(|s| s.clone());
        ui.horizontal(|ui| {
            let sending = sent.as_deref() == Some("Sending…");
            if ui
                .add_enabled(!sending, egui::Button::new("Send log"))
                .on_hover_text("Sends this session's log to Projord: what Panoram heard, what it did, and the names of the windows it worked in. Never screenshots, audio or your API key.")
                .clicked()
            {
                let state = self.log_sent.clone();
                let ctx = ui.ctx().clone();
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
                    if let Ok(mut s) = state.lock() {
                        *s = Some(msg);
                    }
                    ctx.request_repaint();
                });
            }
            if let Some(s) = &sent {
                ui.label(egui::RichText::new(s).small().color(pal.muted));
            }
        });
        ui.label(egui::RichText::new("If something went wrong, send us what happened.").small().color(pal.muted));
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        // What Panoram learned about the user's apps: plain files, one per app.
        if ui
            .button("Lessons")
            .on_hover_text("Opens the folder of what Panoram learned about your apps, one file per app. Delete a file to make it forget that app's lessons.")
            .clicked()
        {
            let dir = lessons::dir();
            let _ = std::fs::create_dir_all(&dir);
            let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let _ = std::process::Command::new(opener).arg(&dir).spawn();
        }
        ui.label(egui::RichText::new("What Panoram learned from your corrections.").small().color(pal.muted));
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.hyperlink_to(egui::RichText::new("Privacy").small(), config::PRIVACY_URL);
            ui.hyperlink_to(egui::RichText::new("Terms").small(), config::TERMS_URL);
            // Opens an email with this install's id filled in, so we can find its rows.
            let id = if self.cfg.install_id.is_empty() { "none".to_string() } else { self.cfg.install_id.clone() };
            let mail = format!(
                "mailto:contact@projord.com?subject=Delete%20my%20Panoram%20data&body=Install%20ID%3A%20{id}"
            );
            ui.hyperlink_to(egui::RichText::new("Delete my data").small(), mail);
        });
    }

    fn stop(&mut self) {
        if let Some(e) = self.engine.take() {
            e.stop();
        }
        self.ui.status("Idle");
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let running = self.engine.is_some();
        // A new version installed in the background is already in place of this copy: it's used
        // Escape (pressed anywhere) or "disable the program" already stopped the engine: catch
        // the window up.
        if let Some(reason) = self.engine.as_ref().filter(|e| !e.is_running()).map(|e| e.off_reason()) {
            self.stop();
            self.ui.status(format!("Off ({reason})"));
        }
        // Voice replies switched by voice: keep the checkbox and the saved setting in step.
        if voice::enabled() != self.cfg.speak_replies {
            self.cfg.speak_replies = voice::enabled();
            self.cfg.save();
        }
        // the next time Panoram opens. Panoram never closes itself to switch.
        let update = self.updater.state();
        let snap = self.ui.snapshot();
        let pal = theme::palette(ui.visuals().dark_mode);
        // Re-render the logo if the window moved to a display with different scaling.
        if self.logo.as_ref().is_some_and(|l| l.1 != ui.ctx().pixels_per_point()) {
            self.logo = load_logo(ui.ctx());
        }

        // Right edge of the card and bottom of the content: the window is sized to these.
        let mut content_right = 0.0f32;
        let mut content_bottom = 0.0f32;
        let page = egui::Frame::new()
            .fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::same(PAGE_MARGIN as i8));
        // The chat, on the right; the window widens to make room for it.
        let chat_open = chat::is_open();
        if chat_open {
            egui::Panel::right("chat")
                .exact_size(chat::WIDTH)
                .resizable(false)
                .show_separator_line(false)
                // Page background around a rounded card, like the settings card on the left.
                .frame(
                    egui::Frame::new()
                        .fill(ui.visuals().panel_fill)
                        .inner_margin(egui::Margin {
                            left: 0,
                            right: PAGE_MARGIN as i8,
                            top: PAGE_MARGIN as i8,
                            bottom: PAGE_MARGIN as i8,
                        }),
                )
                .show(ui, |ui| {
                    egui::Frame::new()
                        .fill(pal.card)
                        .corner_radius(egui::CornerRadius::same(22))
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            chat::panel(ui, &self.ui, &pal);
                        });
                });
        }
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            // Header: the mark, the name in brand blue, and a soft one-line description.
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(&logo.0).fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE)));
                }
                ui.label(egui::RichText::new("Panoram").size(24.0).family(theme::semibold()).color(pal.title));
                // Settings, top right: the usage-data switch and the legal links.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let gear = gear_button(ui, pal.muted, pal.card).on_hover_text("Settings");
                    egui::Popup::menu(&gear)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .align(egui::RectAlign::BOTTOM_END)
                        .layout(egui::Layout::top_down(egui::Align::Min))
                        .gap(6.0)
                        .frame(
                            egui::Frame::popup(ui.style())
                                .inner_margin(egui::Margin::symmetric(18, 16))
                                .corner_radius(egui::CornerRadius::same(16)),
                        )
                        .show(|ui| self.settings_menu(ui, &pal));
                    // Chat, left of the gear: opens the chat on the right of the window.
                    if chat::button(ui, pal.muted, pal.card)
                        .on_hover_text("Chat: what you said and what Panoram said back. Clicking a caption opens it too.")
                        .clicked()
                    {
                        chat::toggle();
                    }
                });
            });
            ui.label(egui::RichText::new("Hands-free PC control. Talk to your computer.").color(pal.muted));
            match &update {
                updater::State::Installing(v) => {
                    ui.label(egui::RichText::new(format!("Updating to {v}…")).small().color(pal.muted));
                }
                updater::State::Ready(v) => {
                    ui.label(
                        egui::RichText::new(format!("Version {v} is installed. It starts the next time you open Panoram."))
                            .small()
                            .color(pal.muted),
                    );
                }
                updater::State::Idle => {}
            }
            ui.add_space(10.0);

            // The card: settings, the main button, and the status line.
            let card = egui::Frame::new()
                .fill(pal.card)
                .corner_radius(egui::CornerRadius::same(22))
                .inner_margin(egui::Margin::same(18))
                .show(ui, |ui| {
                    if self.content_w > 0.0 {
                        ui.set_max_width(self.content_w);
                    }
                    ui.add_enabled_ui(!running, |ui| {
                        let grid = egui::Grid::new("settings").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                            ui.label(egui::RichText::new("AI service").color(pal.muted));
                            let before = self.cfg.provider;
                            egui::ComboBox::from_id_salt("provider")
                                .selected_text(self.cfg.provider.label())
                                .width(FIELD_W)
                                .show_ui(ui, |ui| {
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
                            let key = self.cfg.keys.entry(self.cfg.provider).or_default();
                            ui.add(
                                egui::TextEdit::singleline(key)
                                    .password(true)
                                    .hint_text("Paste your API key")
                                    .font(egui::FontId::proportional(15.0))
                                    .align(egui::Align2::LEFT_CENTER)
                                    .margin(egui::Margin::symmetric(20, 0))
                                    .min_size(egui::vec2(ui.available_width(), BUTTON_H))
                                    // Excludes the side margins.
                                    .desired_width(ui.available_width() - 40.0),
                            );
                        });

                        egui::CollapsingHeader::new(egui::RichText::new("Advanced: models").color(pal.muted))
                            .show(ui, |ui| {
                                let p = self.cfg.provider;
                                let key = self.cfg.keys.get(&p).cloned().unwrap_or_default();
                                let list = self.models.get(p, &key, ui.ctx());
                                let mut changed = false;
                                egui::Grid::new("models").num_columns(2).show(ui, |ui| {
                                    ui.label("Action model");
                                    let m = self.cfg.agent_models.entry(p).or_default();
                                    changed |= model_picker(ui, "action_model", m, p.default_agent_model(), &list);
                                    ui.end_row();
                                    ui.label("Router model");
                                    let m = self.cfg.router_models.entry(p).or_default();
                                    changed |= model_picker(ui, "router_model", m, p.default_router_model(), &list);
                                    ui.end_row();
                                });
                                if changed {
                                    self.cfg.save();
                                }
                                let note = match list {
                                    None => Some("Paste your API key to see every model it can use."),
                                    Some(models::List::Failed) => Some("Couldn't load the model list. Check your key and connection."),
                                    _ => None,
                                };
                                if let Some(note) = note {
                                    ui.label(egui::RichText::new(note).small().color(pal.muted));
                                }
                            });
                    });

                    ui.add_space(6.0);
                    // Pill button: "Connect" (brand blue, with a plug) until there's a key, then
                    // brand blue to enable and a soft neutral pill to disable.
                    let p = self.cfg.provider;
                    let has_key = self.cfg.keys.get(&p).is_some_and(|k| !k.trim().is_empty());
                    if !running && !self.cfg.terms_accepted() {
                        // Asked once, and again whenever TERMS_VERSION is bumped.
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let words = |s: &str| egui::RichText::new(s).color(pal.muted);
                            ui.label(words("To use Panoram, accept the "));
                            ui.hyperlink_to("Terms of Use", config::TERMS_URL);
                            ui.label(words(" and "));
                            ui.hyperlink_to("Privacy Policy", config::PRIVACY_URL);
                            ui.label(words("."));
                        });
                        ui.add_space(6.0);
                        if pill_button(ui, "I accept", false, pal.primary, pal.on_primary).clicked() {
                            self.cfg.accepted_terms = config::TERMS_VERSION;
                            telemetry::set_accepted(true);
                            self.cfg.save();
                        }
                    } else if !running && !self.cfg.usage_asked {
                        // Asked once, right after accepting. Off unless they say yes; changeable
                        // later in settings.
                        ui.label(egui::RichText::new("Share usage data to help improve Panoram?").color(pal.text));
                        ui.label(
                            egui::RichText::new(
                                "What Panoram heard and whether each command worked. Never screenshots, audio or your API key.",
                            )
                            .small()
                            .color(pal.muted),
                        );
                        ui.add_space(6.0);
                        ui.columns(2, |cols| {
                            if pill_button(&mut cols[0], "No", false, pal.secondary, pal.on_secondary).clicked() {
                                self.set_share_usage(false);
                            }
                            // Same style as No: refusing must be as easy as agreeing.
                            if pill_button(&mut cols[1], "Yes", false, pal.secondary, pal.on_secondary).clicked() {
                                self.set_share_usage(true);
                            }
                        });
                    } else if running {
                        if pill_button(ui, "Disable", false, pal.secondary, pal.on_secondary).clicked() {
                            self.stop();
                        }
                    } else if has_key {
                        if pill_button(ui, "Enable", false, pal.primary, pal.on_primary).clicked() {
                            self.start();
                        }
                    } else if pill_button(ui, "Connect", true, pal.primary, pal.on_primary)
                        .on_hover_text(p.key_steps())
                        .clicked()
                    {
                        self.error = None;
                        ui.ctx().open_url(egui::OpenUrl::new_tab(p.key_url()));
                    }

                    // A problem from starting, or the newest one from a running session.
                    if let Some(err) = self.error.clone().or_else(|| self.ui.last_error()) {
                        ui.label(egui::RichText::new(err).small().color(pal.danger));
                    }

                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let (dot, c) = if running { ("●", pal.title) } else { ("○", pal.muted) };
                        ui.colored_label(c, dot);
                        ui.label(egui::RichText::new(&snap.status).color(pal.text));
                    });
                    // No on-screen overlay on macOS/Linux yet: show the current action here.
                    #[cfg(not(windows))]
                    if running {
                        let (_, caption) = self.ui.captions().get();
                        if !caption.is_empty() {
                            ui.label(egui::RichText::new(caption).color(pal.title));
                        }
                    }
                    if running {
                        ui.label(
                            egui::RichText::new("Say what you want done. Say \"stop\" to halt an action.")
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
                        .on_hover_text("Since you pressed Enable. Includes the speech router and the action model. The dollar figure is an estimate from Anthropic's standard API prices; your bill is the source of truth. Costs aren't built in for OpenAI and Gemini models.");
                    }
                });
            content_right = card.response.rect.right();

            content_bottom = ui.min_rect().bottom();
        });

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
            let ctx = ui.ctx();
            let have = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
            if have.is_none_or(|h| (h - want).abs().max_elem() > 0.5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
                ctx.request_repaint();
            }
        }
        // A caption was clicked: bring the window (and its chat) to the front.
        if chat::take_focus() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn on_exit(&mut self) {
        self.cfg.save();
        self.stop();
    }
}

/// A dropdown of the service's models. An empty `model` means the default, which is listed first.
/// A model saved earlier that the list no longer has stays selectable. Returns true if changed.
fn model_picker(ui: &mut egui::Ui, id: &str, model: &mut String, default: &str, list: &Option<models::List>) -> bool {
    let before = model.clone();
    let shown = if model.is_empty() { format!("{default} (default)") } else { model.clone() };
    egui::ComboBox::from_id_salt(id).selected_text(shown).width(FIELD_W - 90.0).show_ui(ui, |ui| {
        ui.selectable_value(model, String::new(), format!("{default} (default)"));
        if !before.is_empty() && !matches!(list, Some(models::List::Ready(l)) if l.contains(&before)) {
            ui.selectable_value(model, before.clone(), before.clone());
        }
        match list {
            Some(models::List::Ready(l)) => {
                for m in l.iter().filter(|m| *m != default) {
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

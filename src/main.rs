// Panoram: hands-free, voice-driven PC control.
// Copyright (c) 2026 PROJORD LLC. Licensed under the MIT License (see LICENSE).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod brain;
mod config;
mod desktop;
mod ears;
mod engine;
mod eyes;
mod hands;
mod knowledge;
mod llm;
mod meter;
mod overlay;
mod pointer;
mod router;
mod screen;
mod selftest;
mod telemetry;
mod theme;
mod touch;
mod ui_state;
mod updater;
mod usage;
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

    if std::env::args().nth(1).as_deref() == Some("--tap-test") {
        let n = |i: usize| std::env::args().nth(i).and_then(|v| v.parse().ok()).unwrap_or(0);
        if let Err(e) = selftest::tap_test(n(2), n(3)) {
            eprintln!("tap test failed: {e:#}");
        }
        return Ok(());
    }

    // Shows which notes and live context a request would get: `Panoram --notes "open chrome"`.
    if std::env::args().nth(1).as_deref() == Some("--notes") {
        let text = std::env::args().skip(2).collect::<Vec<_>>().join(" ");
        println!("{}", knowledge::notes_for(&text));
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
}

/// Space around the page, the width of the settings fields, and the main button's height.
const PAGE_MARGIN: f32 = 18.0;
const FIELD_W: f32 = 270.0;
const BUTTON_H: f32 = 46.0;
/// Header logo size, in points.
const LOGO_SIZE: f32 = 34.0;

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let cfg = Config::load();
        telemetry::set_enabled(cfg.share_usage);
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
        // A new version was installed in the background: switch to it as soon as Panoram isn't
        // in the middle of a session (right away on a normal start).
        let update = self.updater.state();
        if let updater::State::Ready(_) = update {
            if !running {
                self.cfg.save();
                updater::restart();
            }
        }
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
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            // Header: the mark, the name in brand blue, and a soft one-line description.
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(&logo.0).fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE)));
                }
                ui.label(egui::RichText::new("Panoram").size(24.0).family(theme::semibold()).color(pal.title));
            });
            ui.label(egui::RichText::new("Hands-free PC control. Talk to your computer.").color(pal.muted));
            match &update {
                updater::State::Installing(v) => {
                    ui.label(egui::RichText::new(format!("Updating to {v}…")).small().color(pal.muted));
                }
                updater::State::Ready(v) => {
                    ui.label(
                        egui::RichText::new(format!("Version {v} is installed. It starts when you press Disable."))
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
                                egui::Grid::new("models").num_columns(2).show(ui, |ui| {
                                    ui.label("Action model");
                                    let m = self.cfg.agent_models.entry(p).or_default();
                                    ui.add(egui::TextEdit::singleline(m).hint_text(p.default_agent_model()));
                                    ui.end_row();
                                    ui.label("Router model");
                                    let m = self.cfg.router_models.entry(p).or_default();
                                    ui.add(egui::TextEdit::singleline(m).hint_text(p.default_router_model()));
                                    ui.end_row();
                                });
                                ui.label(egui::RichText::new("Leave blank for the defaults shown.").small().color(pal.muted));
                            });
                    });

                    // Opt-in usage data. Can be changed at any time, also while running.
                    let share = ui
                        .checkbox(
                            &mut self.cfg.share_usage,
                            egui::RichText::new("Share usage data to help improve Panoram").color(pal.muted),
                        )
                        .on_hover_text(
                            "Sends PROJORD what Panoram heard, how it understood it, and whether each command worked \
                             (including errors and how long it took), so we can find where commands fail. \
                             It never sends screenshots, audio or your API key. Off unless you turn it on.",
                        );
                    if share.changed() {
                        if self.cfg.share_usage && self.cfg.install_id.is_empty() {
                            self.cfg.install_id = uuid::Uuid::new_v4().to_string();
                        }
                        telemetry::set_enabled(self.cfg.share_usage);
                        self.cfg.save();
                    }

                    ui.add_space(6.0);
                    // Pill button: "Connect" (brand blue, with a plug) until there's a key, then
                    // brand blue to enable and a soft neutral pill to disable.
                    let p = self.cfg.provider;
                    let has_key = self.cfg.keys.get(&p).is_some_and(|k| !k.trim().is_empty());
                    if running {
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
            let want = egui::vec2(
                (content_right + PAGE_MARGIN).ceil(),
                (content_bottom + PAGE_MARGIN).ceil(),
            );
            let ctx = ui.ctx();
            let have = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size()));
            if have.is_none_or(|h| (h - want).abs().max_elem() > 0.5) {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
                ctx.request_repaint();
            }
        }
    }

    fn on_exit(&mut self) {
        self.cfg.save();
        self.stop();
    }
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

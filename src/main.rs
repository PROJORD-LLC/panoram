// Panoram: hands-free, voice-driven PC control.
// Copyright (c) 2026 PROJORD LLC. Licensed under the MIT License (see LICENSE).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod brain;
mod config;
mod ears;
mod engine;
mod eyes;
mod hands;
mod llm;
mod meter;
mod overlay;
mod pointer;
mod router;
mod screen;
mod selftest;
mod theme;
mod touch;
mod ui_state;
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
}

/// Space around the page, the width of the settings fields, and the main button's height.
const PAGE_MARGIN: f32 = 18.0;
const FIELD_W: f32 = 270.0;
/// Width of the "Settings" button beside the key field.
const KEY_BUTTON_W: f32 = 100.0;
const BUTTON_H: f32 = 46.0;
/// Header logo size, in points.
const LOGO_SIZE: f32 = 34.0;

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            cfg: Config::load(),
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
        self.cfg.save();
        self.ui.clear();
        usage::reset();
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

                            ui.label(egui::RichText::new("API key").color(pal.muted));
                            // The key field, with a button beside it that opens the selected
                            // service's API key page in the browser.
                            let p = self.cfg.provider;
                            let key = self.cfg.keys.entry(p).or_default();
                            ui.horizontal(|ui| {
                                let gap = ui.spacing().item_spacing.x;
                                ui.add(
                                    egui::TextEdit::singleline(key)
                                        .password(true)
                                        .hint_text("paste your key")
                                        .margin(egui::Margin::symmetric(10, 6))
                                        .desired_width(FIELD_W - KEY_BUTTON_W - gap),
                                );
                                if settings_button(ui, &pal)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(p.key_steps())
                                    .clicked()
                                {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(p.key_url()));
                                }
                            });
                            ui.end_row();
                        });
                        self.content_w = grid.response.rect.width();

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

                    ui.add_space(6.0);
                    // Pill button: brand blue to enable, a soft neutral pill to disable.
                    let (label, fill, text) = if running {
                        ("Disable", pal.secondary, pal.on_secondary)
                    } else {
                        ("Enable", pal.primary, pal.on_primary)
                    };
                    if pill_button(ui, label, fill, text).clicked() {
                        if running {
                            self.stop();
                        } else {
                            self.start();
                        }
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

/// The small pill beside the key field: "Settings" followed by a gear.
fn settings_button(ui: &mut egui::Ui, pal: &theme::Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(KEY_BUTTON_W, 30.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.is_pointer_button_down_on() {
            pal.secondary.gamma_multiply(0.88)
        } else if resp.hovered() {
            pal.secondary.gamma_multiply(0.94)
        } else {
            pal.secondary
        };
        let fill = egui::Color32::from_rgb(fill.r(), fill.g(), fill.b());
        let ink = pal.on_secondary;
        let p = ui.painter();
        p.rect_filled(rect, egui::CornerRadius::same(15), fill);

        let galley = p.layout_no_wrap("Settings".into(), egui::FontId::proportional(13.5), ink);
        let gear = 12.0;
        let gap = 6.0;
        let total = galley.size().x + gap + gear;
        let left = rect.center().x - total / 2.0;
        p.galley(egui::pos2(left, rect.center().y - galley.size().y / 2.0), galley.clone(), ink);
        paint_gear(p, egui::pos2(left + galley.size().x + gap + gear / 2.0, rect.center().y), ink, fill);
    }
    resp
}

/// A simple gear: a ring with eight teeth around a hole.
fn paint_gear(p: &egui::Painter, c: egui::Pos2, ink: egui::Color32, hole: egui::Color32) {
    let tooth = egui::Stroke::new(2.0, ink);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let d = egui::vec2(a.cos(), a.sin());
        p.line_segment([c + d * 3.5, c + d * 6.0], tooth);
    }
    p.circle_filled(c, 4.4, ink);
    p.circle_filled(c, 1.9, hole);
}

/// A full-width pill button with its label centered.
fn pill_button(ui: &mut egui::Ui, label: &str, fill: egui::Color32, text: egui::Color32) -> egui::Response {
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
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::new(16.0, theme::semibold()),
            text,
        );
    }
    resp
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

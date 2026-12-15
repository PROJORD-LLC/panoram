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
mod router;
mod screen;
mod selftest;
mod theme;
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

    let mut viewport = egui::ViewportBuilder::default().with_title("Panoram");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO_PNG) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            // A first guess; the app shrinks or grows the window to its content on the first frames.
            .with_inner_size([380.0, 420.0]),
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
    /// Frames left in which to fit the window to its content (layout settles over a frame or two).
    fit_frames: u8,
}

/// Height kept for the log when the window is at its minimum size (about six lines).
const LOG_MIN_HEIGHT: f32 = 90.0;
/// Space around the page, the width of the settings fields, and the main button's height.
const PAGE_MARGIN: f32 = 18.0;
const FIELD_W: f32 = 230.0;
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
            fit_frames: 3,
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

        // Right edge of the card, and where the log starts: used to fit the window to its content.
        let mut content_right = 0.0f32;
        let mut log_top = 0.0f32;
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
                    ui.add_enabled_ui(!running, |ui| {
                        egui::Grid::new("settings").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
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
                            let key = self.cfg.keys.entry(self.cfg.provider).or_default();
                            ui.add(
                                egui::TextEdit::singleline(key)
                                    .password(true)
                                    .hint_text("paste your key")
                                    .margin(egui::Margin::symmetric(10, 6))
                                    .desired_width(FIELD_W),
                            );
                            ui.end_row();

                            // Where to get a key, for whichever service is selected.
                            ui.label("");
                            let p = self.cfg.provider;
                            ui.add(egui::Hyperlink::from_label_and_url(
                                    egui::RichText::new("Get a key ↗").size(13.0).color(pal.title),
                                    p.key_url(),
                                ))
                            .on_hover_text(p.key_steps());
                            ui.end_row();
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

                    if let Some(err) = &self.error {
                        ui.colored_label(pal.danger, err);
                    }

                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let (dot, c) = if running { ("●", pal.title) } else { ("○", pal.muted) };
                        ui.colored_label(c, dot);
                        ui.label(egui::RichText::new(&snap.status).color(pal.text));
                    });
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
                                "Tokens: {} in{cached} · {} out · {} request{}",
                                usage::group(t.input),
                                usage::group(t.output),
                                t.requests,
                                if t.requests == 1 { "" } else { "s" }
                            ))
                            .small()
                            .color(pal.muted),
                        )
                        .on_hover_text("Since you pressed Enable. Includes the speech router and the action model.");
                    }
                });
            content_right = card.response.rect.right();

            // Activity log below the card, in quiet small type.
            ui.add_space(10.0);
            log_top = ui.cursor().min.y;
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .max_height(ui.available_height().max(LOG_MIN_HEIGHT))
                .show(ui, |ui| {
                    for line in &snap.log {
                        ui.label(egui::RichText::new(line).monospace().size(11.0).color(pal.muted));
                    }
                });
        });

        // Start at the smallest size that fits everything, and don't allow shrinking below it.
        if self.fit_frames > 0 && content_right > 0.0 && log_top > 0.0 {
            self.fit_frames -= 1;
            let size = egui::vec2(
                (content_right + PAGE_MARGIN).ceil(),
                (log_top + LOG_MIN_HEIGHT + PAGE_MARGIN).ceil(),
            );
            let ctx = ui.ctx();
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(size));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self) {
        self.cfg.save();
        self.stop();
    }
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

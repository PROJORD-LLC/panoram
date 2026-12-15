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
mod overlay;
mod router;
mod screen;
mod selftest;
mod ui_state;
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
        if let Err(e) = selftest::run(args.next(), LOGO_PNG) {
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
            .with_inner_size([460.0, 600.0])
            .with_min_inner_size([380.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("Panoram", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct App {
    cfg: Config,
    ui: UiHandle,
    engine: Option<Engine>,
    error: Option<String>,
    logo: Option<egui::TextureHandle>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            cfg: Config::load(),
            ui: UiHandle::new(cc.egui_ctx.clone()),
            engine: None,
            error: None,
            logo: load_logo(&cc.egui_ctx),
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
        self.ui.status("Starting…");
        self.engine = Some(Engine::start(s, self.ui.clone(), LOGO_PNG));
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

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(40.0, 40.0)));
                }
                ui.heading(egui::RichText::new("Panoram").strong());
            });
            ui.label("Hands-free PC control. Talk to your computer.");
            ui.add_space(10.0);

            ui.add_enabled_ui(!running, |ui| {
                egui::Grid::new("settings").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("AI service");
                    let before = self.cfg.provider;
                    egui::ComboBox::from_id_salt("provider")
                        .selected_text(self.cfg.provider.label())
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for p in Provider::ALL {
                                ui.selectable_value(&mut self.cfg.provider, p, p.label());
                            }
                        });
                    if before != self.cfg.provider {
                        self.cfg.save();
                    }
                    ui.end_row();

                    ui.label("API key");
                    let key = self.cfg.keys.entry(self.cfg.provider).or_default();
                    ui.add(
                        egui::TextEdit::singleline(key)
                            .password(true)
                            .hint_text("paste your key")
                            .desired_width(240.0),
                    );
                    ui.end_row();
                });

                egui::CollapsingHeader::new("Advanced: models").show(ui, |ui| {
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
                    ui.small("Leave blank for the defaults shown.");
                });
            });

            ui.add_space(12.0);
            let (label, color) = if running {
                ("Stop", egui::Color32::from_rgb(190, 55, 55))
            } else {
                ("Start", egui::Color32::from_rgb(40, 140, 80))
            };
            let button = egui::Button::new(egui::RichText::new(label).size(22.0).strong().color(egui::Color32::WHITE))
                .fill(color)
                .min_size(egui::vec2(ui.available_width(), 52.0));
            if ui.add(button).clicked() {
                if running {
                    self.stop();
                } else {
                    self.start();
                }
            }

            if let Some(err) = &self.error {
                ui.colored_label(egui::Color32::from_rgb(220, 80, 80), err);
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let dot = if running { "●" } else { "○" };
                let c = if running {
                    egui::Color32::from_rgb(60, 180, 100)
                } else {
                    egui::Color32::GRAY
                };
                ui.colored_label(c, dot);
                ui.label(egui::RichText::new(&snap.status).strong());
            });
            if running {
                ui.small("Say what you want done. Say \"stop\" to halt an action.");
            }

            ui.separator();
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for line in &snap.log {
                        ui.label(egui::RichText::new(line).monospace().size(11.5));
                    }
                });
        });
    }

    fn on_exit(&mut self) {
        self.cfg.save();
        self.stop();
    }
}

fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(LOGO_PNG).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("panoram-logo", color, egui::TextureOptions::LINEAR))
}

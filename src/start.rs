//! The first screen: how to start. "Sign in" with a Projord account, or "Use my own AI", which
//! opens the AI service settings (where "On this computer (free)" is one of the choices). It shows
//! only while "Sign in" is offered (see [`offered`]), nothing is connected and no way to start
//! was picked.

use crate::config::{self, Config};
use crate::{account, button, link, link_to, telemetry, theme, Kind, BUTTON_H};
use eframe::egui;
use std::sync::{Arc, Mutex};

/// Whether "Sign in" is offered. Off until a paid Panoram plan exists: a free Projord account
/// only uses your own AI, so signing in would give nothing yet. A developer turns it on with
/// PANORAM_ACCOUNTS=1. When it's turned on for everyone, Panoram's terms and privacy pages must
/// say what an account stores (legal check in CLAUDE.md).
pub fn offered() -> bool {
    std::env::var_os("PANORAM_ACCOUNTS").is_some_and(|v| v == "1")
}

/// The first screen shows instead of the AI service settings. Only while "Sign in" is offered:
/// without it, the only way to start is your own AI, so that panel shows straight away.
pub fn choosing(cfg: &Config) -> bool {
    offered() && !cfg.connected() && !cfg.chose_start
}

type Answer = Arc<Mutex<Option<Result<Outcome, String>>>>;

enum Outcome {
    SignedIn(account::User),
    NeedsCode(String),
}

enum Step {
    SignIn,
    /// Sign-up was never finished: a code was emailed to finish it.
    Code { account_id: String },
}

struct Form {
    step: Step,
    email: String,
    password: String,
    code: String,
    /// The sign-in service's answer, from its own thread; Some while waiting.
    waiting: Option<Answer>,
    error: Option<String>,
}

#[derive(Default)]
pub struct Start {
    form: Option<Form>,
    /// Who is signed in, read from the credential store once (None until read).
    user: Option<Option<account::User>>,
}

impl Start {
    fn user(&mut self) -> Option<account::User> {
        self.user.get_or_insert_with(account::signed_in).clone()
    }

    fn sign_out(&mut self) {
        // The service may be slow to answer; the sign-in is forgotten here at once either way.
        std::thread::spawn(account::sign_out);
        self.user = Some(None);
    }
}

/// A text field shaped like the main button, as the API key field is.
fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, password: bool) -> egui::Response {
    ui.scope(|ui| {
        let r = egui::CornerRadius::same((BUTTON_H / 2.0) as u8);
        let w = &mut ui.visuals_mut().widgets;
        for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.noninteractive] {
            v.corner_radius = r;
        }
        ui.add(
            egui::TextEdit::singleline(text)
                .password(password)
                .hint_text(hint)
                .font(egui::FontId::proportional(15.0))
                .align(egui::Align2::LEFT_CENTER)
                .margin(egui::Margin::symmetric(20, 0))
                .min_size(egui::vec2(ui.available_width(), BUTTON_H))
                .desired_width(ui.available_width() - 40.0),
        )
    })
    .inner
}

fn heading(ui: &mut egui::Ui, text: &str, pal: &theme::Palette) {
    ui.label(egui::RichText::new(text).size(17.0).font(egui::FontId::new(17.0, theme::semibold())).color(pal.text));
}

/// Asked once, and again whenever TERMS_VERSION is bumped. Shown before anything else.
pub fn terms(ui: &mut egui::Ui, cfg: &mut Config, pal: &theme::Palette) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let words = |s: &str| egui::RichText::new(s).color(pal.muted);
        ui.label(words("To use Panoram, accept the "));
        link_to(ui, "Terms of Use", config::TERMS_URL);
        ui.label(words(" and "));
        link_to(ui, "Privacy Policy", config::PRIVACY_URL);
        ui.label(words("."));
    });
    ui.add_space(6.0);
    if button(ui, "I accept", Kind::Primary, pal).clicked() {
        cfg.accepted_terms = config::TERMS_VERSION;
        telemetry::set_accepted(true);
        cfg.save();
    }
}

/// The first screen.
pub fn show(start: &mut Start, cfg: &mut Config, ui: &mut egui::Ui, pal: &theme::Palette) {
    ui.spacing_mut().item_spacing.y = 8.0;
    if !cfg.terms_accepted() {
        heading(ui, "Welcome to Panoram", pal);
        terms(ui, cfg, pal);
        return;
    }
    if start.form.is_some() {
        sign_in_form(start, ui, pal);
        return;
    }
    heading(ui, "How do you want to start?", pal);
    let accounts = offered();
    if accounts {
        match start.user() {
            Some(u) => {
                // The link on its own line: in a wrapped row, a long address splits "Sign out".
                ui.label(egui::RichText::new(format!("Signed in as {}", u.email)).color(pal.text));
                if link(ui, egui::RichText::new("Sign out").small()).clicked() {
                    start.sign_out();
                }
                ui.label(
                    egui::RichText::new("A free Projord account uses your own AI: on this computer, or with your own key.")
                        .small()
                        .color(pal.muted),
                );
            }
            None => {
                if button(ui, "Sign in", Kind::Primary, pal)
                    .on_hover_text("With your Projord account: one account for every Projord app.")
                    .clicked()
                {
                    start.form = Some(Form {
                        step: Step::SignIn,
                        email: String::new(),
                        password: String::new(),
                        code: String::new(),
                        waiting: None,
                        error: None,
                    });
                }
            }
        }
    }
    let kind = if accounts && start.user().is_none() { Kind::Secondary } else { Kind::Primary };
    if button(ui, "Use my own AI", kind, pal)
        .on_hover_text(
            "Pick \"On this computer (free)\" to run a model with Ollama, LM Studio or llama.cpp: \
             nothing leaves your computer, but it's slower and makes more mistakes. Or paste an API \
             key from Anthropic, OpenAI, Google or OpenRouter.",
        )
        .clicked()
    {
        cfg.chose_start = true;
        cfg.save();
    }
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new("Free on this computer, or with your API key").small().color(pal.muted));
    });
}

fn sign_in_form(start: &mut Start, ui: &mut egui::Ui, pal: &theme::Palette) {
    let Some(f) = start.form.as_mut() else { return };

    // The answer, once the sign-in service has given it.
    if let Some(answer) = f.waiting.clone() {
        let got = answer.lock().ok().and_then(|mut a| a.take());
        match got {
            None => ui.ctx().request_repaint_after(std::time::Duration::from_millis(100)),
            Some(Ok(Outcome::SignedIn(u))) => {
                start.user = Some(Some(u));
                start.form = None;
                return;
            }
            Some(Ok(Outcome::NeedsCode(account_id))) => {
                f.waiting = None;
                f.error = None;
                f.step = Step::Code { account_id };
            }
            Some(Err(e)) => {
                f.waiting = None;
                f.error = Some(e);
            }
        }
    }
    let busy = f.waiting.is_some();

    let submit = match &f.step {
        Step::SignIn => {
            heading(ui, "Sign in with your Projord account", pal);
            ui.label(egui::RichText::new("One account for every Projord app.").small().color(pal.muted));
            let email = field(ui, &mut f.email, "Email", false);
            let password = field(ui, &mut f.password, "Password", true);
            let enter = (email.lost_focus() || password.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui.add_enabled_ui(!busy, |ui| button(ui, if busy { "Signing in…" } else { "Sign in" }, Kind::Primary, pal).clicked()).inner;
            clicked || enter
        }
        Step::Code { .. } => {
            heading(ui, "Check your email", pal);
            ui.label(
                egui::RichText::new(format!("Your sign-up wasn't finished. Enter the code we sent to {}. It works for 10 minutes.", f.email.trim()))
                    .small()
                    .color(pal.muted),
            );
            let code = field(ui, &mut f.code, "6-digit code", false);
            let enter = code.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui.add_enabled_ui(!busy, |ui| button(ui, if busy { "Checking…" } else { "Continue" }, Kind::Primary, pal).clicked()).inner;
            clicked || enter
        }
    };

    if submit && !busy {
        let answer: Answer = Arc::default();
        let out = answer.clone();
        let ctx = ui.ctx().clone();
        let (email, password, code) = (f.email.clone(), f.password.clone(), f.code.clone());
        let account_id = match &f.step {
            Step::Code { account_id } => Some(account_id.clone()),
            Step::SignIn => None,
        };
        f.error = None;
        f.waiting = Some(answer);
        std::thread::spawn(move || {
            let result = match account_id {
                None => account::sign_in(&email, &password).map(|s| match s {
                    account::SignIn::Done(u) => Outcome::SignedIn(u),
                    account::SignIn::NeedsCode { account_id } => Outcome::NeedsCode(account_id),
                }),
                Some(id) => account::verify(&id, &code).map(Outcome::SignedIn),
            };
            if let Ok(mut a) = out.lock() {
                *a = Some(result.map_err(|e| e.to_string()));
            }
            ctx.request_repaint();
        });
    }

    if let Some(e) = &f.error {
        ui.label(egui::RichText::new(e).small().color(pal.danger));
    }
    let signing_in = matches!(f.step, Step::SignIn);
    let back = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if signing_in {
                // These two need a bot check that only runs in a web page.
                link_to(ui, egui::RichText::new("Create an account").small(), &account::sign_up_url());
                link_to(ui, egui::RichText::new("Forgot password?").small(), &account::forgot_url());
            }
            link(ui, egui::RichText::new("Back").small()).clicked()
        })
        .inner;
    if back {
        start.form = None;
    }
}

/// In Settings, while accounts are offered and someone is signed in: who, and "Sign out".
pub fn account_row(start: &mut Start, ui: &mut egui::Ui, pal: &theme::Palette) {
    if !offered() {
        return;
    }
    let Some(u) = start.user() else { return };
    ui.label(egui::RichText::new(format!("Projord account: {}", u.email)).color(pal.text));
    if link(ui, egui::RichText::new("Sign out").small()).clicked() {
        start.sign_out();
    }
    ui.add_space(4.0);
}

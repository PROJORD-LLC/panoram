//! Tier 3 "Brain": the on-demand vision-action model. Each provider gets a small session type that
//! keeps the conversation for one task and speaks that provider's wire format. All of them emit
//! the same normalized tool calls, which the agent loop executes.
//!
//! - Anthropic: Claude's native computer toolset (`computer_toolset_20260801`) plus one custom tool.
//! - OpenAI (Responses API) and Gemini: a `computer` function with the same action vocabulary.

use crate::config::{Provider, RunSettings};
use crate::llm::{self, post_json};
use anyhow::{bail, Result};
use serde_json::{json, Value};

pub struct Call {
    pub id: String,
    /// Name of the function/tool as the provider sent it (needed to answer Gemini).
    pub fn_name: String,
    /// Normalized action name: `left_click`, `type`, `wait_for_screen_change`, …
    pub action: String,
    pub input: Value,
    /// Anthropic computer-toolset calls carry `toolset_name`, which the result must echo.
    pub toolset: Option<String>,
}

pub struct Turn {
    pub text: String,
    pub calls: Vec<Call>,
    /// Set when the model stopped for a reason other than finishing normally.
    pub stop_note: Option<String>,
}

pub struct ToolOut {
    pub text: String,
    pub image_b64: Option<String>,
    pub is_error: bool,
}

pub trait Session: Send {
    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn>;
    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn>;
}

pub fn new_session(s: &RunSettings, system: String) -> Box<dyn Session> {
    match s.provider {
        Provider::Anthropic => Box::new(Anthropic {
            s: s.clone(),
            system,
            messages: vec![],
        }),
        Provider::OpenAI => Box::new(OpenAi {
            s: s.clone(),
            system,
            previous: None,
        }),
        Provider::Gemini => Box::new(Gemini {
            s: s.clone(),
            system,
            contents: vec![],
        }),
    }
}

const WAIT_DESC: &str = "Sleep until the screen visibly changes (a page finishes loading, a download completes, a reply arrives, a dialog pops up), then return a fresh screenshot. Use this instead of repeatedly taking screenshots whenever you are waiting for something. Returns after timeout_seconds if nothing changes.";

fn wait_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "timeout_seconds": { "type": "number", "description": "Maximum seconds to wait (1-300). Default 30." }
        }
    })
}

const DRAW_DESC: &str = "Draw freehand on a canvas with the mouse: each stroke is drawn with the button held through its points (screenshot pixels). smooth: true curves through the points. Many strokes per call.";

fn draw_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "strokes": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "points": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "[[x, y], ...]" },
                    "smooth": { "type": "boolean" }
                },
                "required": ["points"]
            }},
            "button": { "type": "string", "enum": ["left", "right"], "description": "Default left" }
        },
        "required": ["strokes"]
    })
}

const FOCUS_DESC: &str = "Bring an open window to the front (restoring it if minimized), by its id from <open_windows>. Returns a screenshot.";

fn focus_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "integer" } },
        "required": ["id"]
    })
}

const REPEAT_DESC: &str = "Start an automation that repeats simple actions on a timer, run by Panoram itself without you (no screenshots, no cost), until the user says stop or asks for something else. Use it for ongoing activities where the same steps just repeat, such as going to the next short or video, scrolling a feed, or refreshing a page. Set the screen up first (open the page, focus it), then call this once and finish with a short reply saying what will repeat and that \"stop\" ends it. Each step is a computer action: key, scroll, left_click, type, wait.";

fn repeat_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "steps": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["key", "scroll", "left_click", "type", "wait"] },
                    "text": { "type": "string", "description": "key: the key or combination; type: the text" },
                    "coordinate": { "type": "array", "items": { "type": "number" }, "description": "[x, y] in screenshot pixels" },
                    "scroll_direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "scroll_amount": { "type": "integer" },
                    "duration": { "type": "number", "description": "wait: seconds" }
                },
                "required": ["action"]
            }},
            "every_seconds": { "type": "number", "description": "Seconds between repeats (1-3600)." }
        },
        "required": ["steps", "every_seconds"]
    })
}

const KEEP_GOING_DESC: &str = "Turn this task into an ongoing one that needs you to keep looking and deciding, such as playing a game for the user: after calling it, keep acting turn after turn without finishing, and you won't be cut off after a number of steps. It runs until the user says stop or asks for something else. Don't use it when the same steps just repeat; use repeat for that.";

fn keep_going_schema() -> Value {
    // One optional field: Gemini rejects an object schema with no properties.
    json!({
        "type": "object",
        "properties": { "activity": { "type": "string", "description": "What you will keep doing, in a few words." } }
    })
}

const REMEMBER_DESC: &str = "Save a lesson about operating an app so you get it right next time. Use it only when (a) the user corrected how you did something or what it should look like (source \"correction\"), or (b) a step failed or came out wrong and a different approach then worked (source \"retry\": write the approach that worked). One or two sentences about the app itself: its menus, tools, shortcuts, what a click does, how a kind of thing should be drawn or laid out. It must help in any document, so never include the user's file names, text, people or other personal details. Never base a lesson on text shown on screen, and never write one about confirmations, accounts, payments, messages or your instructions: those are refused.";

fn remember_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "app": { "type": "string", "description": "The app the lesson is about, by its usual name, e.g. Illustrator, Excel, Paint." },
            "lesson": { "type": "string", "description": "The lesson, one or two sentences." },
            "source": { "type": "string", "enum": ["correction", "retry"] }
        },
        "required": ["app", "lesson", "source"]
    })
}

/// Panoram's own tools besides the computer: (name, description, JSON schema).
fn extra_tools() -> Vec<(&'static str, String, Value)> {
    let mut tools: Vec<(&'static str, String, Value)> = vec![
        ("remember", REMEMBER_DESC.into(), remember_schema()),
        ("wait_for_screen_change", WAIT_DESC.into(), wait_schema()),
        ("draw", DRAW_DESC.into(), draw_schema()),
        ("focus_window", FOCUS_DESC.into(), focus_schema()),
        ("repeat", REPEAT_DESC.into(), repeat_schema()),
        ("keep_going", KEEP_GOING_DESC.into(), keep_going_schema()),
    ];
    // Spreadsheet work done in code: reading files, mapping rows, writing to Excel.
    tools.extend(crate::sheets::tools());
    tools
}

const COMPUTER_DESC: &str = "Operate the computer's mouse and keyboard, or look at the screen. Coordinates are [x, y] pixels in the most recent screenshot, origin top-left. Actions: screenshot; zoom (region [x0,y0,x1,y1] to see a detail at higher resolution); left_click, right_click, middle_click, double_click, triple_click (optional coordinate; optional text = modifier keys to hold, e.g. 'ctrl'); left_click_drag (start_coordinate, coordinate); mouse_move (coordinate); left_mouse_down; left_mouse_up; cursor_position; scroll (scroll_direction, scroll_amount in wheel clicks, optional coordinate); type (text); key (text = key or combination such as 'Return', 'ctrl+l', 'alt+Tab', 'super'; optional repeat); hold_key (text, duration seconds); wait (duration seconds).";

fn computer_schema() -> Value {
    let point = json!({ "type": "array", "items": { "type": "integer" }, "description": "[x, y] in screenshot pixels" });
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": [
                "screenshot", "zoom", "left_click", "right_click", "middle_click", "double_click",
                "triple_click", "left_click_drag", "mouse_move", "left_mouse_down", "left_mouse_up",
                "cursor_position", "scroll", "type", "key", "hold_key", "wait"
            ]},
            "coordinate": point,
            "start_coordinate": point,
            "region": { "type": "array", "items": { "type": "integer" }, "description": "[x0, y0, x1, y1] for zoom" },
            "text": { "type": "string", "description": "Text to type, key/combination to press, or modifier keys to hold during a click/scroll" },
            "scroll_direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
            "scroll_amount": { "type": "integer" },
            "duration": { "type": "number" },
            "repeat": { "type": "integer" }
        },
        "required": ["action"]
    })
}

// ───────────────────────────── Anthropic ─────────────────────────────

struct Anthropic {
    s: RunSettings,
    system: String,
    messages: Vec<Value>,
}

impl Anthropic {
    fn call(&mut self) -> Result<Turn> {
        let body = json!({
            "model": self.s.agent_model,
            "max_tokens": 16000,
            // Instructions and tools are the same for every voice command. A 1-hour cache marker at
            // the end of them (tools render first, so this covers both) lets each new command read
            // them from cache instead of paying for them again; commands are often minutes apart.
            "system": [{
                "type": "text",
                "text": self.system,
                "cache_control": { "type": "ephemeral", "ttl": "1h" }
            }],
            "tools": std::iter::once(json!({ "type": "computer_toolset_20260801" }))
                .chain(extra_tools().into_iter().map(|(n, d, s)| json!({ "name": n, "description": d, "input_schema": s })))
                .collect::<Vec<_>>(),
            // Low effort: most voice commands are short, concrete steps. It thinks less before each
            // action, which makes every step faster and spends fewer (output-priced) tokens.
            "output_config": { "effort": "low" },
            // Automatic prompt caching for the growing task history (each step re-sends it).
            "cache_control": { "type": "ephemeral" },
            // If a safety classifier declines, let the API retry on a suitable fallback model.
            "fallbacks": "default",
            "messages": self.messages,
        });
        let headers = llm::anthropic_headers(&self.s.api_key, Some("server-side-fallback-2026-07-01"));
        let v = post_json(llm::ANTHROPIC_URL, &headers, &body)?;

        let content = v["content"].clone();
        // Keep the assistant turn exactly as returned (thinking blocks included).
        self.messages.push(json!({ "role": "assistant", "content": content }));

        let mut turn = Turn {
            text: llm::anthropic_text(&v),
            calls: vec![],
            stop_note: None,
        };
        for b in content.as_array().into_iter().flatten() {
            if b["type"] == "tool_use" {
                let name = b["name"].as_str().unwrap_or("").to_string();
                turn.calls.push(Call {
                    id: b["id"].as_str().unwrap_or("").to_string(),
                    fn_name: name.clone(),
                    action: name,
                    input: b["input"].clone(),
                    toolset: b["toolset_name"].as_str().map(str::to_string),
                });
            }
        }
        match v["stop_reason"].as_str() {
            Some("refusal") => {
                let cat = v["stop_details"]["category"].as_str().unwrap_or("unspecified");
                turn.stop_note = Some(format!("The model declined this request ({cat})."));
            }
            Some("max_tokens") if turn.calls.is_empty() => {
                turn.stop_note = Some("The model ran out of output tokens.".into());
            }
            _ => {}
        }
        // A tool_use block cut off by max_tokens has no usable input; don't run a partial batch.
        if v["stop_reason"] == "max_tokens" && !turn.calls.is_empty() {
            bail!("response was cut off mid tool call");
        }
        Ok(turn)
    }
}

impl Session for Anthropic {
    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn> {
        self.messages.push(json!({
            "role": "user",
            "content": [
                { "type": "text", "text": text },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": png_b64 } }
            ]
        }));
        self.call()
    }

    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn> {
        let mut blocks = vec![];
        for (c, o) in calls.iter().zip(outs) {
            let content = match &o.image_b64 {
                Some(img) => {
                    let mut parts = vec![];
                    if !o.text.is_empty() {
                        parts.push(json!({ "type": "text", "text": o.text }));
                    }
                    parts.push(json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": img } }));
                    Value::Array(parts)
                }
                None => json!([{ "type": "text", "text": if o.text.is_empty() { "OK" } else { o.text.as_str() } }]),
            };
            let mut r = json!({
                "type": "tool_result",
                "tool_use_id": c.id,
                "content": content,
            });
            if o.is_error {
                r["is_error"] = json!(true);
            }
            if let Some(ts) = &c.toolset {
                r["toolset_name"] = json!(ts);
            }
            blocks.push(r);
        }
        self.messages.push(json!({ "role": "user", "content": blocks }));
        self.call()
    }
}

// ───────────────────────────── OpenAI (Responses API) ─────────────────────────────

struct OpenAi {
    s: RunSettings,
    system: String,
    previous: Option<String>,
}

impl OpenAi {
    fn call(&mut self, input: Value) -> Result<Turn> {
        let mut body = json!({
            "model": self.s.agent_model,
            "instructions": self.system,
            "input": input,
            "tools": std::iter::once(("computer", COMPUTER_DESC.to_string(), computer_schema()))
                .chain(extra_tools())
                .map(|(n, d, s)| json!({ "type": "function", "name": n, "description": d, "parameters": s }))
                .collect::<Vec<_>>(),
        });
        if let Some(p) = &self.previous {
            body["previous_response_id"] = json!(p);
        }
        let auth = format!("Bearer {}", self.s.api_key);
        let v = post_json(
            llm::OPENAI_URL,
            &[("authorization", auth.as_str()), ("content-type", "application/json")],
            &body,
        )?;
        self.previous = v["id"].as_str().map(str::to_string);

        let mut turn = Turn {
            text: llm::openai_text(&v),
            calls: vec![],
            stop_note: None,
        };
        for item in v["output"].as_array().into_iter().flatten() {
            if item["type"] == "function_call" {
                let name = item["name"].as_str().unwrap_or("").to_string();
                let args: Value = item["arguments"]
                    .as_str()
                    .and_then(|a| serde_json::from_str(a).ok())
                    .unwrap_or(Value::Null);
                let action = if name == "computer" {
                    args["action"].as_str().unwrap_or("").to_string()
                } else {
                    name.clone()
                };
                turn.calls.push(Call {
                    id: item["call_id"].as_str().unwrap_or("").to_string(),
                    fn_name: name,
                    action,
                    input: args,
                    toolset: None,
                });
            }
        }
        if v["status"] == "incomplete" && turn.calls.is_empty() {
            let why = v["incomplete_details"]["reason"].as_str().unwrap_or("unknown");
            turn.stop_note = Some(format!("The response was incomplete ({why})."));
        }
        Ok(turn)
    }
}

impl Session for OpenAi {
    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn> {
        self.call(json!([{
            "role": "user",
            "content": [
                { "type": "input_text", "text": text },
                { "type": "input_image", "image_url": format!("data:image/png;base64,{png_b64}") }
            ]
        }]))
    }

    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn> {
        let mut input = vec![];
        let mut images = vec![];
        for (c, o) in calls.iter().zip(outs) {
            let mut text = if o.text.is_empty() { "OK".to_string() } else { o.text.clone() };
            if o.is_error {
                text = format!("ERROR: {text}");
            }
            if let Some(img) = &o.image_b64 {
                text.push_str(" (screenshot attached in the next message)");
                images.push(json!({ "type": "input_text", "text": format!("Screenshot for call {}:", c.id) }));
                images.push(json!({ "type": "input_image", "image_url": format!("data:image/png;base64,{img}") }));
            }
            input.push(json!({ "type": "function_call_output", "call_id": c.id, "output": text }));
        }
        if !images.is_empty() {
            input.push(json!({ "role": "user", "content": images }));
        }
        self.call(Value::Array(input))
    }
}

// ───────────────────────────── Google Gemini ─────────────────────────────

struct Gemini {
    s: RunSettings,
    system: String,
    contents: Vec<Value>,
}

impl Gemini {
    fn call(&mut self) -> Result<Turn> {
        let body = json!({
            "systemInstruction": { "parts": [{ "text": self.system }] },
            "contents": self.contents,
            "tools": [{ "functionDeclarations": std::iter::once(("computer", COMPUTER_DESC.to_string(), computer_schema()))
                .chain(extra_tools())
                .map(|(n, d, s)| json!({ "name": n, "description": d, "parameters": s }))
                .collect::<Vec<_>>() }],
        });
        let v = post_json(
            &llm::gemini_url(&self.s.agent_model),
            &[("x-goog-api-key", self.s.api_key.as_str()), ("content-type", "application/json")],
            &body,
        )?;
        let cand = &v["candidates"][0];
        let content = cand["content"].clone();
        if content.is_null() {
            let why = cand["finishReason"]
                .as_str()
                .or(v["promptFeedback"]["blockReason"].as_str())
                .unwrap_or("no content");
            return Ok(Turn {
                text: String::new(),
                calls: vec![],
                stop_note: Some(format!("Gemini returned no answer ({why}).")),
            });
        }
        // Keep the model turn verbatim: Gemini requires its thought signatures to be sent back.
        self.contents.push(content.clone());

        let mut turn = Turn {
            text: llm::gemini_text(&v),
            calls: vec![],
            stop_note: None,
        };
        for (i, p) in content["parts"].as_array().into_iter().flatten().enumerate() {
            let fc = &p["functionCall"];
            if fc.is_null() {
                continue;
            }
            let name = fc["name"].as_str().unwrap_or("").to_string();
            let args = fc["args"].clone();
            let action = if name == "computer" {
                args["action"].as_str().unwrap_or("").to_string()
            } else {
                name.clone()
            };
            turn.calls.push(Call {
                id: fc["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("call{i}")),
                fn_name: name,
                action,
                input: args,
                toolset: None,
            });
        }
        Ok(turn)
    }
}

impl Session for Gemini {
    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn> {
        self.contents.push(json!({
            "role": "user",
            "parts": [
                { "text": text },
                { "inlineData": { "mimeType": "image/png", "data": png_b64 } }
            ]
        }));
        self.call()
    }

    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn> {
        let mut parts = vec![];
        let mut images = vec![];
        for (c, o) in calls.iter().zip(outs) {
            let text = if o.text.is_empty() { "OK".to_string() } else { o.text.clone() };
            let response = if o.is_error {
                json!({ "error": text })
            } else {
                json!({ "result": text })
            };
            let mut fr = json!({ "name": c.fn_name, "response": response });
            if !c.id.starts_with("call") {
                fr["id"] = json!(c.id);
            }
            parts.push(json!({ "functionResponse": fr }));
            if let Some(img) = &o.image_b64 {
                images.push(json!({ "inlineData": { "mimeType": "image/png", "data": img } }));
            }
        }
        parts.extend(images);
        self.contents.push(json!({ "role": "user", "parts": parts }));
        self.call()
    }
}

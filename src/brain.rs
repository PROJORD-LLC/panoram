//! Tier 3 "Brain": the on-demand vision-action model, Projord's AI. A session keeps the
//! conversation for one task in the OpenAI Chat Completions format Projord's server speaks, and
//! turns its tool calls into the normalized calls the agent loop executes.

use crate::config::RunSettings;
use crate::llm;
use crate::screen::mime_of;
use anyhow::{bail, Result};
use serde_json::{json, Value};

#[derive(Clone)]
pub struct Call {
    pub id: String,
    /// Name of the function/tool as the model sent it.
    pub fn_name: String,
    /// Normalized action name: `left_click`, `type`, `wait_for_screen_change`, …
    pub action: String,
    pub input: Value,
}

pub struct Turn {
    pub text: String,
    pub calls: Vec<Call>,
    /// Set when the model stopped for a reason other than finishing normally.
    pub stop_note: Option<String>,
    /// Which of Projord's models answered, when the request asked its server to decide
    /// (projord.rs `answered`).
    pub model: Option<String>,
}

#[derive(Clone)]
pub struct ToolOut {
    pub text: String,
    /// Images returned with the result: a screenshot, or the areas of the screen that changed.
    pub images: Vec<String>,
    pub is_error: bool,
}

pub trait Session: Send {
    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn>;
    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn>;
    /// Where the next turn's words go as they're written (None: the turn comes back whole only).
    fn stream_to(&mut self, _words: Option<crossbeam_channel::Sender<String>>) {}
}

pub fn new_session(s: &RunSettings, system: String) -> Box<dyn Session> {
    // Only the task check's own server (`projord` false) takes PANORAM_TASK_GRID.
    let grid_asked = !s.projord && std::env::var_os("PANORAM_TASK_GRID").is_some();
    let scale = scale_for(&s.model, grid_asked);
    Box::new(Chat { s: s.clone(), messages: vec![json!({ "role": "system", "content": system })], scale, size: None, words: None })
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

const FOCUS_DESC: &str = "Bring an open window to the front (restoring it if minimized), by its id from <open_windows>. Only ids listed there work, and only the window of the app asked for; an app that isn't listed isn't running, so start it instead. Returns a screenshot.";

fn focus_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "integer" } },
        "required": ["id"]
    })
}

const REPEAT_DESC: &str = "Start an automation that repeats simple actions on a timer, run by Panoram itself without you (no screenshots, no cost), until the user says stop or asks for something else. Use it for ongoing activities where the same steps just repeat, such as going to the next short or video, scrolling a feed, or refreshing a page. Set the screen up first (open the page, focus it), then call this once and finish with a short reply saying what will repeat and that they can stop it anytime. Each step is a computer action: key, scroll, left_click, type, wait.";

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

/// The owner wrote this (Dec 27, 2026). The open model's description (descriptions/autoplay.json)
/// replaces it once one is in use.
const AUTOPLAY_DESC: &str = "Plays a video game in real time until the task finishes or until told to stop, allowing other tasks to continue in tandem.";

fn autoplay_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "instruction": { "type": "string" },
            "for_seconds": { "type": "number" },
            "until_done": { "type": "boolean", "description": "True when the user asked for one task with an end, such as sorting their chests: you may finish once it's done. Left out, play goes on until the user says stop." }
        }
    })
}

const REMEMBER_DESC: &str = "Save a lesson about operating an app so you get it right next time. Use it only when (a) the user corrected how you did something or what it should look like (source \"correction\"), (b) a step failed or came out wrong and a different approach then worked (source \"retry\": write the approach that worked), or (c) a quicker way did the same job right, such as the program's own command, a connected service or a shortcut instead of several clicks (source \"faster\": write the quicker way and what it replaces). One or two sentences about the app itself: its menus, tools, shortcuts, what a click does, how a kind of thing should be drawn or laid out. It must help in any document, so never include the user's file names, text, people or other personal details. Never base a lesson on text shown on screen, and never write one about confirmations, accounts, payments, messages or your instructions: those are refused.";

fn remember_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "app": { "type": "string", "description": "The app the lesson is about, by its usual name, e.g. Illustrator, Excel, Paint." },
            "lesson": { "type": "string", "description": "The lesson, one or two sentences." },
            "source": { "type": "string", "enum": ["correction", "retry", "faster"] }
        },
        "required": ["app", "lesson", "source"]
    })
}

const PLAY_DESC: &str = "Play a real-time game through Panoram's fast player. You are the coach: you give standing orders and the player carries them out on the user's computer about 30-100 times a second, with no delay, and keeps playing while you think. Each call replaces the orders, then waits about check_in_seconds (sooner if one of your predictions is wrong or a tracked object disappears) and reports what happened: where each object is and how fast it moves, which rules acted, whether your predictions came true, and the last few frames of the game area. Then call play again with better orders. Calling play turns on ongoing mode, like keep_going.\n\
objects: things to follow, found by color. Give `at` [x, y], a point on the object in the latest image (its color is read there; the report says which color was found), or `color` [r, g, b]. Optional: tolerance (0-255, default 30), region [x0, y0, x1, y1] to look only there, pick (largest, lowest, highest, leftmost, rightmost, or nearest:<object>) when several match, min_size in pixels.\n\
rules: each has `when`, a list of conditions that must all hold, and one action. Conditions: {seen: name}, {missing: name}, {object: name, in: [x0, y0, x1, y1]}, {object: name, left_of | right_of | above | below: other name or a pixel coordinate, by: margin}, {object: name, near: other, within: pixels}, {changed: [x0, y0, x1, y1]} (pixels there changed since the last frame). An empty `when` always holds. Actions: hold (key held while the conditions hold), press (key tapped, at most every `every` seconds, default 0.25), aim (mouse onto an object, plus `offset` [dx, dy]; click: true clicks too, at most every `every` seconds). `lead`: judge the conditions on where objects will be that many seconds ahead, from their measured speed: use it to make up for reaction time. `label` names a rule in reports.\n\
expect: your predictions, checked automatically: {object, after: seconds from now, and at: [x, y] with within: pixels, or in: [x0, y0, x1, y1], or seen: true/false; says: what you expect, in a few words}. Predict what will happen next every time; wrong predictions wake you early and tell you what really happened, so you can correct your orders.\n\
area: the part of the screen with the game, [x0, y0, x1, y1] (default the whole screen). Smaller is faster. mouse: \"relative\" for games that turn the view with the mouse (aim then moves the view toward the target by mouse_gain), default absolute. pause: true lets go of every key and stops acting until the next play call.";

fn play_schema() -> Value {
    let rect = json!({ "type": "array", "items": { "type": "number" }, "description": "[x0, y0, x1, y1] in screenshot pixels" });
    let pt = json!({ "type": "array", "items": { "type": "number" }, "description": "[x, y] in screenshot pixels" });
    json!({
        "type": "object",
        "properties": {
            "area": rect,
            "objects": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "at": pt,
                    "color": { "type": "array", "items": { "type": "integer" }, "description": "[r, g, b]" },
                    "tolerance": { "type": "number" },
                    "region": rect,
                    "pick": { "type": "string" },
                    "min_size": { "type": "number" }
                },
                "required": ["name"]
            }},
            "rules": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "label": { "type": "string" },
                    "when": { "type": "array", "items": {
                        "type": "object",
                        "properties": {
                            "seen": { "type": "string" },
                            "missing": { "type": "string" },
                            "object": { "type": "string" },
                            "in": rect,
                            "left_of": { "type": "string", "description": "Another object's name, or an x coordinate written as a number" },
                            "right_of": { "type": "string", "description": "Another object's name, or an x coordinate written as a number" },
                            "above": { "type": "string", "description": "Another object's name, or a y coordinate written as a number" },
                            "below": { "type": "string", "description": "Another object's name, or a y coordinate written as a number" },
                            "near": { "type": "string" },
                            "by": { "type": "number" },
                            "within": { "type": "number" },
                            "changed": rect
                        }
                    }},
                    "hold": { "type": "string", "description": "Key or combination to hold" },
                    "press": { "type": "string", "description": "Key or combination to tap" },
                    "aim": { "type": "string", "description": "Object to put the mouse on" },
                    "offset": pt,
                    "click": { "type": "boolean" },
                    "every": { "type": "number" },
                    "lead": { "type": "number" }
                }
            }},
            "expect": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "object": { "type": "string" },
                    "after": { "type": "number" },
                    "at": pt,
                    "within": { "type": "number" },
                    "in": rect,
                    "seen": { "type": "boolean" },
                    "says": { "type": "string" }
                },
                "required": ["object", "after"]
            }},
            "check_in_seconds": { "type": "number", "description": "How long the player runs before reporting back (0.2-10). Default 1." },
            "mouse": { "type": "string", "enum": ["absolute", "relative"] },
            "mouse_gain": { "type": "number" },
            "pause": { "type": "boolean" }
        }
    })
}

const LOOK_UP_DESC: &str = "Answer a question in words that doesn't need the screen: a fact, a definition, a sum or conversion, the time somewhere, or anything live or recent (news, weather, scores, prices), searched on the web when web is true. Returns the answer, with where it came from; say it in your own short reply.";

/// The owner writes this (words that steer the model are theirs: Projord AI is trained on the
/// tools). `every_tool_is_described` fails while it's empty.
const OPEN_PAGE_DESC: &str = "Open a web page in the default browser, by its URL. Returns a screenshot of the page after it loads.";

const ABOUT_PANO_DESC: &str = "Facts about yourself, Pano, and the Panoram app: what you can do, your voice commands and settings, what Panoram records and sends, what it costs, which computers and AI it works with, and your limits. Use it for any question about yourself before answering.";

const ACCOUNT_DESC: &str = "Look up the user's own Projord account, when they ask about it: their username, main and extra emails, which Projord apps they use and when, and whether a profile name and picture are set. Only works when they're signed in to Panoram with a Projord account. Passwords and codes are never available. Changes are made at accounts.projord.com.";

/// Panoram's own tools besides the computer: (name, description, JSON schema).
/// Every tool the action model has, by name with its description.
/// about.rs builds Pano's "what I can do" from this list, so it can't fall behind the tools.
pub fn tool_list() -> Vec<(&'static str, String)> {
    std::iter::once(("computer", COMPUTER_DESC.to_string()))
        .chain(extra_tools().into_iter().map(|(n, d, _)| (n, d)))
        .collect()
}

fn extra_tools() -> Vec<(&'static str, String, Value)> {
    let mut tools: Vec<(&'static str, String, Value)> = vec![
        ("remember", REMEMBER_DESC.into(), remember_schema()),
        ("wait_for_screen_change", WAIT_DESC.into(), wait_schema()),
        ("draw", DRAW_DESC.into(), draw_schema()),
        ("focus_window", FOCUS_DESC.into(), focus_schema()),
        ("repeat", REPEAT_DESC.into(), repeat_schema()),
        ("keep_going", KEEP_GOING_DESC.into(), keep_going_schema()),
        ("play", PLAY_DESC.into(), play_schema()),
        ("autoplay", AUTOPLAY_DESC.into(), autoplay_schema()),
        ("projord_account", ACCOUNT_DESC.into(), json!({ "type": "object", "properties": {} })),
        ("look_up", LOOK_UP_DESC.into(), json!({
            "type": "object",
            "properties": {
                "question": { "type": "string", "description": "The question, complete on its own." },
                "web": { "type": "boolean", "description": "Needs live or recent facts from the web." }
            },
            "required": ["question"]
        })),
        ("about_pano", ABOUT_PANO_DESC.into(), json!({ "type": "object", "properties": {} })),
        // Flight status through Projord (flights.rs): its description is the open model's.
        (crate::flights::TOOL, crate::flights::UNWRITTEN.into(), crate::flights::schema()),
        // People from the contact book and connected services (people/), and calls and texts
        // through the user's own phone (calling.rs). Their descriptions are the open model's.
        (crate::people::TOOL, crate::people::UNWRITTEN.into(), crate::people::schema()),
        (crate::calling::CALL_TOOL, crate::calling::UNWRITTEN.into(), crate::calling::call_schema()),
        (crate::calling::TEXT_TOOL, crate::calling::UNWRITTEN.into(), crate::calling::text_schema()),
        (crate::texts_in::TOOL, crate::texts_in::UNWRITTEN.into(), crate::texts_in::schema()),
        // Weather through Projord (weather.rs): its description is the open model's.
        (crate::weather::TOOL, crate::weather::UNWRITTEN.into(), crate::weather::schema()),
        // Clock's timers and alarms (clock/tool.rs), kept as direct tools for speed; Clock is also
        // listed among the built-in connectors. Their descriptions are the open model's.
        (crate::clock::tool::TOOL, crate::clock::tool::UNWRITTEN.into(), crate::clock::tool::schema()),
        (crate::clock::tool::ALARM, crate::clock::tool::UNWRITTEN.into(), crate::clock::tool::alarm_schema()),
        // A sound found by Sound Search, played in Panoram's player (found_sounds.rs): its
        // description is the open model's.
        (crate::found_sounds::PLAY_TOOL, crate::found_sounds::UNWRITTEN.into(), crate::found_sounds::play_schema()),
        // Joining the Training Program (training_voice.rs): Panoram then shows and says the
        // notice itself. Its description is the open model's.
        (crate::training_voice::TOOL, crate::training_voice::UNWRITTEN.into(), crate::training_voice::schema()),
        // How training is going (training_voice.rs status): read-only. Its description is the
        // open model's.
        (crate::training_voice::STATUS_TOOL, crate::training_voice::UNWRITTEN.into(), crate::training_voice::schema()),
        // Exact maths on the computer (exact/algebra): its description is the open model's.
        (crate::exact::algebra::tool::TOOL, crate::exact::algebra::tool::UNWRITTEN.into(), crate::exact::algebra::tool::schema()),
        // Maths read off the screen exactly (maths_reader/): its description is the open model's.
        (crate::maths_reader::TOOL, crate::maths_reader::UNWRITTEN.into(), crate::maths_reader::schema()),
        // Safe listening on or off (safe_listening/): its description is the open model's.
        (crate::safe_listening::TOOL, crate::safe_listening::UNWRITTEN.into(), crate::safe_listening::schema()),
        // What's in the Recycle Bin or Trash, and putting items back (recycle_bin.rs): its
        // description is the open model's.
        (crate::recycle_bin::TOOL, crate::recycle_bin::UNWRITTEN.into(), crate::recycle_bin::schema()),
        // What song is playing, sung, hummed or whistled (song_find/): its description is the open
        // model's. Offered only while a recognition service is on (`offered_tools`).
        (crate::song_find::TOOL, crate::song_find::UNWRITTEN.into(), crate::song_find::schema()),
        // Asking the user before one action that needs their yes (screen_guard.rs): a press like
        // that is refused without it.
        (crate::door::REQUEST_TOOL, crate::door::REQUEST_DESC.into(), crate::door::request_schema()),
        ("open_page", OPEN_PAGE_DESC.into(), json!({
            "type": "object",
            "properties": { "url": { "type": "string" } },
            "required": ["url"]
        })),
    ];
    // Tasks side by side (lanes.rs): stopping one, handing it words, waiting for it. Their
    // descriptions are the open model's.
    tools.extend(crate::lanes::tools());
    // Spreadsheet work done in code: reading files, mapping rows, writing to Excel.
    tools.extend(crate::sheets::tools());
    // Plans carried out by code (plan V): sheet plans and Power Query, file moves, saved tasks
    // and automations, reports and batches of a service's calls. Their descriptions are the open
    // model's.
    tools.extend(crate::sheets::work::tools());
    tools.extend(crate::copies::tools());
    tools.extend(crate::saved::tools());
    tools.push((crate::reports::TOOL, crate::reports::UNWRITTEN.into(), crate::reports::schema()));
    tools.push((crate::connectors::batch::TOOL, crate::connectors::batch::UNWRITTEN.into(), crate::connectors::batch::schema()));
    // Connected services (connectors/mod.rs): two tools to use any of them, two to connect and
    // disconnect, one to find services that fit. A service's own tools are sent only when a request needs them.
    tools.extend(crate::connectors::tools());
    // The one list of what's installed (items.rs): what's there, and removing any of it.
    tools.extend(crate::items::tools());
    // Allowing and turning off "Can interrupt" for an approved item (interruptions.rs).
    tools.extend(crate::interruptions::tools());
    // The open model's description where the task set chose it (descriptions.rs).
    tools.into_iter().map(|(n, d, s)| (n, crate::descriptions::get(n).unwrap_or(d), s)).collect()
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

// ───────────────────── Chat Completions ─────────────────────
//
// Tool results are text only in this format, so the images a step returns follow in a user
// message.

struct Chat {
    s: RunSettings,
    messages: Vec<Value>,
    /// How this model's pointing numbers are read: in screenshot pixels or on a 0-1000 grid.
    scale: Scale,
    /// The first screenshot's size, to turn grid numbers into pixels and to read the evidence.
    size: Option<(f64, f64)>,
    /// Where the turn's words go as they're written (agent.rs speaks them as they come).
    words: Option<crossbeam_channel::Sender<String>>,
}

/// How a model points. Some answer on a 0-1000 grid whatever they're told; their numbers are
/// turned into screenshot pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Scale {
    Grid,
    Pixels,
    /// Not known yet: numbers are read as pixels until an answer shows which ([`evidence`]).
    Unknown,
}

/// The scale a session starts with. Projord's models (`projord-auto` and the ones it picks from)
/// answer on the grid, as Projord's server promises. `grid_asked`: whoever started the task check
/// says its own server's model answers on the grid (PANORAM_TASK_GRID). Any other model is
/// decided from its answers.
fn scale_for(model: &str, grid_asked: bool) -> Scale {
    if grid_asked || model.to_ascii_lowercase().starts_with("projord-") {
        Scale::Grid
    } else {
        Scale::Unknown
    }
}

/// What a call's pointing numbers show about the scale: a number above 1000 is in pixels (the
/// grid stops at 1000); one past the screenshot's edge but no more than 1000 is on the grid.
/// None when every number fits both.
fn evidence(name: &str, args: &Value, (w, h): (f64, f64)) -> Option<Scale> {
    let mut seen = None;
    let mut args = args.clone();
    each_point(name, &mut args, &mut |v: &mut Value| {
        for (i, n) in v.as_array().into_iter().flatten().enumerate() {
            let Some(x) = n.as_f64() else { continue };
            let edge = if i % 2 == 0 { w } else { h };
            if x > 1000.0 {
                seen = Some(Scale::Pixels);
            } else if x > edge && seen.is_none() {
                seen = Some(Scale::Grid);
            }
        }
    });
    seen
}

/// Width and height of a base64 PNG or JPEG, from its header.
fn image_size(b64: &str) -> Option<(f64, f64)> {
    use base64::Engine as _;
    // The header is near the start; decoding a few KB is enough for PNG and most JPEGs.
    let head = &b64[..b64.len().min(64 * 1024) / 4 * 4];
    let bytes = base64::engine::general_purpose::STANDARD.decode(head).ok()?;
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some((w as f64, h as f64))
}

/// Calls `point` on each place a call's arguments point at: the computer tool's points and zoom
/// region, draw strokes and repeat steps. Each is an array of numbers, x first.
fn each_point(name: &str, args: &mut Value, point: &mut dyn FnMut(&mut Value)) {
    match name {
        "computer" => {
            for k in ["coordinate", "start_coordinate", "region"] {
                if let Some(v) = args.get_mut(k) {
                    point(v);
                }
            }
        }
        "draw" => {
            for s in args["strokes"].as_array_mut().into_iter().flatten() {
                for p in s["points"].as_array_mut().into_iter().flatten() {
                    point(p);
                }
            }
        }
        "repeat" => {
            for s in args["steps"].as_array_mut().into_iter().flatten() {
                if let Some(v) = s.get_mut("coordinate") {
                    point(v);
                }
            }
        }
        _ => {}
    }
}

/// Turns 0-1000 grid numbers in a call's arguments into screenshot pixels.
fn grid_to_pixels(name: &str, args: &mut Value, (w, h): (f64, f64)) {
    each_point(name, args, &mut |v: &mut Value| {
        if let Some(a) = v.as_array_mut() {
            for (i, n) in a.iter_mut().enumerate() {
                if let Some(x) = n.as_f64() {
                    let size = if i % 2 == 0 { w } else { h };
                    *n = json!((x * size / 1000.0).round() as i64);
                }
            }
        }
    });
}

/// Screenshots kept in the conversation. Each costs a local model a lot of memory and time to
/// read, so once there are more than `PRUNE_ABOVE`, all but the newest `KEEP_IMAGES` become a
/// short note. Pruning in a batch, not one at a time, keeps the start of the conversation the
/// same for many steps, so the server can reuse what it already read. These are today's numbers;
/// the task's step shape (screen.rs `shape`) decides, which is today's unless Projord's model
/// does the task under another shape.
#[cfg(test)]
const KEEP_IMAGES: usize = 3;
#[cfg(test)]
const PRUNE_ABOVE: usize = 8;

fn prune_images(messages: &mut [Value]) {
    let shape = crate::screen::shape();
    prune_images_to(messages, shape.keep_images, shape.prune_above)
}

fn prune_images_to(messages: &mut [Value], keep_images: usize, prune_above: usize) {
    let is_image = |p: &Value| p["type"] == "image_url";
    let count: usize = messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .map(|parts| parts.iter().filter(|p| is_image(p)).count())
        .sum();
    if count <= prune_above {
        return;
    }
    let mut to_drop = count - keep_images;
    for m in messages.iter_mut() {
        if to_drop == 0 {
            break;
        }
        let Some(parts) = m["content"].as_array_mut() else { continue };
        for p in parts.iter_mut() {
            if to_drop > 0 && is_image(p) {
                *p = json!({ "type": "text", "text": OLDER_SCREENSHOT });
                to_drop -= 1;
            }
        }
    }
}

/// The largest request Projord's relay takes, in bytes (projord-accounts worker/ai-relay.js
/// `MAX_BODY_BYTES`); bigger ones are refused with HTTP 413. Panoram can't ask the relay for it,
/// so the number is kept here; change both together.
const RELAY_MAX_BODY: usize = 8 * 1024 * 1024;

/// Takes the oldest screenshots out of `body`'s messages until the whole request is at most
/// `limit` bytes, keeping the newest one. Counting screenshots alone let ten steps of a busy game
/// screen reach 8 MB, and the relay refused the request (Dec 27, 2026). Returns how many it took.
fn fit_body(body: &mut Value, limit: usize) -> usize {
    let mut taken = 0;
    while serde_json::to_vec(body).map_or(0, |v| v.len()) > limit {
        let Some(messages) = body["messages"].as_array_mut() else { break };
        let images = messages.iter().filter_map(|m| m["content"].as_array()).flatten().filter(|p| p["type"] == "image_url").count();
        if images <= 1 {
            break;
        }
        let oldest = messages.iter_mut().filter_map(|m| m["content"].as_array_mut()).flatten().find(|p| p["type"] == "image_url");
        if let Some(p) = oldest {
            *p = json!({ "type": "text", "text": OLDER_SCREENSHOT });
            taken += 1;
        }
    }
    taken
}

/// What a pruned screenshot becomes, and the words around a tool's images (Chat Completions).
pub(crate) const OLDER_SCREENSHOT: &str = "(an older screenshot, removed to save space)";
pub(crate) const TOOL_OK: &str = "OK";
pub(crate) const IMAGES_ATTACHED: &str = " (images attached in the next message)";

pub(crate) fn images_for_call(id: &str) -> String {
    format!("Images for call {id}:")
}

/// The tools as a Chat Completions request lists them.
pub(crate) fn chat_tools() -> Vec<Value> {
    std::iter::once(("computer", COMPUTER_DESC.to_string(), computer_schema()))
        .chain(extra_tools())
        .map(|(n, d, s)| json!({ "type": "function", "function": { "name": n, "description": d, "parameters": s } }))
        .collect()
}

/// The tools one request offers: every tool, except `play` while projord-game can play (on this
/// computer, or Panoram can fetch it). Then a game is played by `autoplay` alone, so asked to
/// play, the model doesn't pick between two players (owner, Dec 27, 2026: Pano kept choosing
/// play). `play` is offered when projord-game can't play. `song_find` is offered only while a
/// song recognition service is on (song_find `available`).
pub(crate) fn offered_tools(game_can_play: bool) -> Vec<Value> {
    let songs = crate::song_find::available();
    chat_tools()
        .into_iter()
        .filter(|t| !(game_can_play && t["function"]["name"] == "play"))
        .filter(|t| songs || t["function"]["name"] != crate::song_find::TOOL)
        .collect()
}

/// The request Panoram sends a Chat Completions model, as templates (`Panoram --dump-request`):
/// Projord's AI is trained on exactly this (projord-ai/training/projord_ai/prompt.py), so the served model
/// sees what it learned. Placeholders in braces are filled per step.
pub(crate) fn request_template(os: crate::agent::Os, w: u32, h: u32) -> Value {
    use crate::agent;
    // Projord's model's step shape (screen.rs): its screenshot size and how many it keeps.
    let shape = crate::screen::projord_shape();
    json!({
        "panoram": env!("CARGO_PKG_VERSION"),
        "os": format!("{os:?}").to_lowercase(),
        "width": w,
        "height": h,
        "system": agent::system_prompt_for(w, h, os),
        "tools": chat_tools(),
        "max_tokens": MAX_TOKENS,
        "trigger": agent::TRIGGER_AUDIO,
        "transcript": agent::voice_transcript(&["{said}".to_string()]),
        "previous_task": agent::previous_task_note("{previous_request}", "{previous_reply}"),
        "permission": crate::screen_guard::permission_template(),
        "open_windows": agent::open_windows_note("{open_windows}"),
        "pages": agent::pages_note("{pages}"),
        "request": agent::request_line("{request}"),
        "tool_ok": TOOL_OK,
        "images_attached": IMAGES_ATTACHED,
        "images_for_call": images_for_call("{id}"),
        "older_screenshot": OLDER_SCREENSHOT,
        "step_shape": shape.name,
        "keep_images": shape.keep_images,
        "prune_above": shape.prune_above,
        "grid": 1000,
        // What a look returns after an action (agent.rs View::look): the whole screen, or only
        // the areas that changed (screen.rs changed_areas), with these notes.
        "look": {
            "nothing_changed": agent::NOTHING_CHANGED,
            "changed": agent::changed_note("{areas}"),
            "area": AREA_TEMPLATE,
            "area_join": "; ",
            "focused": agent::FOCUSED,
            "screen_changed": agent::SCREEN_CHANGED,
            "no_change": agent::NO_CHANGE,
            "full_every": agent::FULL_EVERY,
            "tile": crate::screen::TILE,
            "pix_delta": crate::screen::PIX_DELTA,
            "tile_min": crate::screen::TILE_MIN,
            "max_changed": crate::screen::MAX_CHANGED,
            "max_areas": crate::screen::MAX_AREAS,
        },
        // The screenshot's size: the screen scaled to fit these (screen.rs scale_for).
        "max_edge": shape.max_edge,
        "max_pixels": shape.max_pixels,
        // Topic notes are retired (Dec 23, 2026): kept empty so projord-ai's prompt.py, which
        // still reads this field, builds the same request. The connectors line with nothing connected.
        "knowledge": { "notes": [], "checks": [] },
        "connectors": crate::connectors::request_note_with("", &[]),
    })
}

/// `agent::area_item` with placeholders (a test keeps them the same).
const AREA_TEMPLATE: &str = "image {n}: [{x0}, {y0}, {x1}, {y1}]";

/// Output tokens a Chat Completions request allows.
const MAX_TOKENS: u32 = 4096;

fn image_part(b64: &str) -> Value {
    json!({ "type": "image_url", "image_url": { "url": format!("data:{};base64,{b64}", mime_of(b64)) } })
}

/// Where the task set (taskset.rs `--save-requests`) keeps a copy of each request
/// it sends, to replay against a model server for a load test (projord-ai/cloud/projord-model). Only the
/// task set sets it, with its made-up screens; the app never does.
pub(crate) static SAVE_REQUESTS: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Set by the task set only (`--temperature`): the same sampling for every run, so two runs
/// that differ in one change can be compared step by step. The app never sets it. Sent only to
/// the task check's own server or the person's own AI: Projord's relay drops it.
pub(crate) static TEMPERATURE: std::sync::Mutex<Option<f64>> = std::sync::Mutex::new(None);

fn save_request(body: &Value) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let Some(dir) = SAVE_REQUESTS.lock().ok().and_then(|d| d.clone()) else { return };
    let n = N.fetch_add(1, Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{n:04}.json")), body.to_string());
}

/// Tool calls written into a reply's text in the model's own markup, which the server's parser
/// didn't turn into calls (owner's log, Dec 26, 2026: projord-lite's `<tool_call><function=play>
/// <parameter=area>…</parameter></function></tool_call>`, spoken whole). Returns the text without
/// them, and each one as a Chat Completions tool call; a parameter's value is read as JSON where
/// it is JSON, else kept as text. A block that can't be read is dropped and logged.
pub fn text_calls(text: &str) -> (String, Vec<Value>) {
    if !["<tool_call>", "</tool_call>", "<toolcall>", "<function="].iter().any(|t| text.contains(t)) {
        return (text.to_string(), vec![]);
    }
    let mut out = String::new();
    let mut calls = vec![];
    let mut rest = text;
    loop {
        let start = match (rest.find("<tool_call>"), rest.find("<function=")) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => break,
        };
        out.push_str(&rest[..start]);
        let block = &rest[start..];
        // To the end of the block: its </tool_call>, else its </function>, else the end.
        let end = block
            .find("</tool_call>")
            .map(|e| e + "</tool_call>".len())
            .or_else(|| block.find("</function>").map(|e| e + "</function>".len()))
            .unwrap_or(block.len());
        match read_call(&block[..end], calls.len()) {
            Some(c) => calls.push(c),
            None => crate::logs::append("trace", "The AI wrote a tool call into its reply that couldn't be read: dropped."),
        }
        rest = &block[end..];
    }
    out.push_str(rest);
    // Stray closing tags around a block ("<toolcall>" echoes, "</tool_call>").
    for tag in ["</tool_call>", "<tool_call>", "<toolcall>", "</toolcall>"] {
        out = out.replace(tag, "");
    }
    (out.trim().to_string(), calls)
}

/// One `<function=name><parameter=key>value</parameter>…</function>` block as a tool call.
fn read_call(block: &str, n: usize) -> Option<Value> {
    let f = block.find("<function=")? + "<function=".len();
    let name_end = block[f..].find('>')? + f;
    let name = block[f..name_end].trim();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    let mut args = serde_json::Map::new();
    let mut rest = &block[name_end + 1..];
    while let Some(p) = rest.find("<parameter=") {
        let k = p + "<parameter=".len();
        let key_end = rest[k..].find('>')? + k;
        let key = rest[k..key_end].trim().to_string();
        let close = rest[key_end + 1..].find("</parameter>")? + key_end + 1;
        let raw = rest[key_end + 1..close].trim();
        let value = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
        args.insert(key, value);
        rest = &rest[close + "</parameter>".len()..];
    }
    Some(json!({ "id": format!("text_call{n}"), "type": "function", "function": { "name": name, "arguments": Value::Object(args).to_string() } }))
}

impl Chat {
    /// Reads a call's pointing numbers on this model's scale, settling an unknown scale from the
    /// first answer that shows it. Pixel evidence always wins: no grid number is above 1000.
    fn place(&mut self, name: &str, args: &mut Value) {
        let Some(size) = self.size else { return };
        match evidence(name, args, size) {
            Some(Scale::Pixels) if self.scale != Scale::Pixels => self.scale = Scale::Pixels,
            Some(Scale::Grid) if self.scale == Scale::Unknown => self.scale = Scale::Grid,
            _ => {}
        }
        if self.scale == Scale::Grid {
            grid_to_pixels(name, args, size);
        }
    }

    fn call(&mut self) -> Result<Turn> {
        prune_images(&mut self.messages);
        let mut body = json!({
            "model": self.s.model,
            // Enough for a step's tool calls and a short reply.
            "max_tokens": MAX_TOKENS,
            "messages": self.messages,
            "tools": offered_tools(crate::updates::game_can_play()),
        });
        llm::projord_hint(&mut body);
        // Projord's relay drops sampling fields (its server chooses them); only other servers get it.
        if let Some(t) = TEMPERATURE.lock().ok().and_then(|t| *t).filter(|_| !llm::goes_to_relay(&self.s)) {
            body["temperature"] = json!(t);
        }
        // Under the relay's size limit: the oldest screenshots go first, and stay gone.
        if fit_body(&mut body, RELAY_MAX_BODY) > 0 {
            if let Some(m) = body["messages"].as_array() {
                self.messages = m.clone();
            }
        }
        save_request(&body);
        let asked = std::time::Instant::now();
        let (v, first) = match self.words.take() {
            Some(words) => streamed(&self.s, &body, &words)?,
            None => (llm::post_ai(&self.s, &body)?, None),
        };
        crate::logs::append("trace", &timing_line(&v, first, asked.elapsed()));
        let choice = &v["choices"][0];
        let msg = &choice["message"];
        if msg.is_null() {
            let why = v["error"]["message"].as_str().unwrap_or("no answer");
            bail!("the AI service returned no answer ({why})");
        }

        // A tool call the server left in the text, in the model's own markup: read as the call it
        // is, and never said or shown (text_calls).
        let (text, written) = text_calls(&llm::chat_text(&v));
        let mut tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
        tool_calls.extend(written);

        // Keep the assistant turn: its text and its tool calls.
        let mut keep = json!({ "role": "assistant", "content": if tool_calls.len() > msg["tool_calls"].as_array().map_or(0, Vec::len) { json!(text) } else { msg["content"].clone() } });
        if keep["content"].is_null() {
            keep["content"] = json!("");
        }
        if !tool_calls.is_empty() {
            keep["tool_calls"] = json!(tool_calls);
        }
        self.messages.push(keep);

        let mut turn = Turn {
            text,
            calls: vec![],
            stop_note: None,
            model: crate::projord::answered(&v),
        };
        for (i, tc) in tool_calls.iter().enumerate() {
            let f = &tc["function"];
            let name = f["name"].as_str().unwrap_or("").to_string();
            // Arguments are a JSON string; a few local servers send the object itself.
            let mut args: Value = match &f["arguments"] {
                Value::String(a) => serde_json::from_str(a).unwrap_or(Value::Null),
                other => other.clone(),
            };
            self.place(&name, &mut args);
            let action = if name == "computer" {
                args["action"].as_str().unwrap_or("").to_string()
            } else {
                name.clone()
            };
            turn.calls.push(Call {
                id: tc["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| format!("call{i}")),
                fn_name: name,
                action,
                input: args,
            });
        }
        match choice["finish_reason"].as_str() {
            Some("length") if turn.calls.is_empty() => {
                turn.stop_note = Some("The model ran out of output tokens.".into());
            }
            Some("length") => bail!("response was cut off mid tool call"),
            Some("content_filter") => {
                turn.stop_note = Some("Projord's AI stopped this answer.".into());
            }
            _ => {}
        }
        Ok(turn)
    }
}

/// One request streamed: each piece of its words goes to `words` as it's written, and the whole
/// reply comes back in its usual shape, with when its first words came. Only through Projord's
/// relay (the person's own AI and the task check's server answer whole); a stream that fails
/// before any words is asked again whole, so streaming never costs an answer.
fn streamed(s: &RunSettings, body: &Value, words: &crossbeam_channel::Sender<String>) -> Result<(Value, Option<std::time::Duration>)> {
    use crate::stream::Piece;
    if !s.projord || s.own.is_some() {
        return Ok((llm::post_ai(s, body)?, None));
    }
    let asked = std::time::Instant::now();
    let (url, headers) = llm::endpoint(s)?;
    let mut body = body.clone();
    // The token counts come in the stream's last chunk (the log's "reused" line).
    body["stream_options"] = json!({ "include_usage": true });
    let attempt = crate::stream::start(url, headers, body.clone());
    let mut first = None;
    let failed = loop {
        match attempt.rx.recv_timeout(crate::stream::STALL + crate::projord::cold_extra()) {
            Ok(Piece::Alive) => {}
            Ok(Piece::Text(t)) => {
                first.get_or_insert_with(|| asked.elapsed());
                let _ = words.send(t);
            }
            Ok(Piece::Done(v)) => return Ok((v, first)),
            Ok(Piece::Failed(e)) => break e,
            Err(_) => {
                attempt.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                break anyhow::anyhow!("the AI service stopped answering");
            }
        }
    };
    if first.is_some() || crate::projord::is_out(&failed) {
        return Err(failed);
    }
    crate::logs::append("projord", &format!("the streamed reply failed before any words ({failed:#}); asked again whole"));
    if let Some(b) = body.as_object_mut() {
        b.remove("stream");
        b.remove("stream_options");
    }
    Ok((llm::post_ai(s, &body)?, None))
}

/// How long a reply took and how much of its input the server had already read (prefix cache):
/// "AI reply: first words 0.62 s, whole 1.40 s; read 5210 tokens, 4800 reused, wrote 31".
fn timing_line(v: &Value, first: Option<std::time::Duration>, whole: std::time::Duration) -> String {
    let u = &v["usage"];
    let tokens = match (u["prompt_tokens"].as_u64(), u["completion_tokens"].as_u64()) {
        (Some(read), Some(wrote)) => {
            let reused = u["prompt_tokens_details"]["cached_tokens"].as_u64().map(|c| format!(", {c} reused")).unwrap_or_default();
            format!("; read {read} tokens{reused}, wrote {wrote}")
        }
        _ => String::new(),
    };
    let first = first.map(|f| format!("first words {:.2} s, ", f.as_secs_f32())).unwrap_or_default();
    format!("AI reply: {first}whole {:.2} s{tokens}", whole.as_secs_f32())
}

impl Session for Chat {
    fn stream_to(&mut self, words: Option<crossbeam_channel::Sender<String>>) {
        self.words = words;
    }

    fn start(&mut self, text: &str, png_b64: &str) -> Result<Turn> {
        if self.size.is_none() {
            self.size = image_size(png_b64);
        }
        self.messages.push(json!({
            "role": "user",
            "content": [ { "type": "text", "text": text }, image_part(png_b64) ]
        }));
        self.call()
    }

    fn reply(&mut self, calls: &[Call], outs: &[ToolOut]) -> Result<Turn> {
        let mut images = vec![];
        for (c, o) in calls.iter().zip(outs) {
            let mut text = if o.text.is_empty() { "OK".to_string() } else { o.text.clone() };
            if o.is_error {
                text = format!("ERROR: {text}");
            }
            if !o.images.is_empty() {
                text.push_str(IMAGES_ATTACHED);
                images.push(json!({ "type": "text", "text": images_for_call(&c.id) }));
                images.extend(o.images.iter().map(|img| image_part(img)));
            }
            self.messages.push(json!({ "role": "tool", "tool_call_id": c.id, "content": text }));
        }
        if !images.is_empty() {
            self.messages.push(json!({ "role": "user", "content": images }));
        }
        self.call()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// projord-lite's play call, written as text (owner's log, Dec 26, 2026, 23:23:10): read as
    /// the call, with nothing of it left to say.
    #[test]
    fn a_call_written_as_text_is_the_call() {
        let said = "<tool_call>\n<function=play>\n<parameter=area>\n[0, 0, 1366, 768]\n</parameter>\n<parameter=check_in_seconds>\n3\n</parameter>\n<parameter=expect>\n{\"player\", \"seen\", \"true\"}\n</parameter>\n<parameter=mouse>\nabsolute\n</parameter>\n<parameter=objects>\n[{\"name\": \"player\", \"at\": [500, 500]}]\n</parameter>\n<parameter=rules>\n[{\"label\": \"move forward\", \"when\": [], \"press\": \"space\"}]\n</parameter>\n</function>\n</tool_call>";
        let (text, calls) = text_calls(said);
        assert_eq!(text, "");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["function"]["name"], "play");
        let args: Value = serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args["area"], json!([0, 0, 1366, 768]));
        assert_eq!(args["check_in_seconds"], json!(3));
        assert_eq!(args["mouse"], json!("absolute"));
        assert_eq!(args["objects"][0]["at"], json!([500, 500]));
        // Not JSON: kept as the text it is.
        assert_eq!(args["expect"], json!("{\"player\", \"seen\", \"true\"}"));
        // Words around a call stay; a block that can't be read goes, unsaid.
        let (text, calls) = text_calls("Starting now. <tool_call><function=play></tool_call>");
        assert_eq!((text.as_str(), calls.len()), ("Starting now.", 1));
        let (text, calls) = text_calls("Okay. <tool_call><function=>broken</function></tool_call> Done.");
        assert_eq!((text.as_str(), calls.len()), ("Okay.  Done.", 0));
        assert_eq!(text_calls("Plain words.").0, "Plain words.");
    }

    fn images_left(messages: &[Value]) -> usize {
        messages
            .iter()
            .filter_map(|m| m["content"].as_array())
            .flatten()
            .filter(|p| p["type"] == "image_url")
            .count()
    }

    /// While projord-game can play, a request offers autoplay and not play; when it can't, both.
    #[test]
    fn play_is_offered_only_when_projord_game_cant_play() {
        let names = |v: Vec<Value>| v.iter().map(|t| t["function"]["name"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        let can = names(offered_tools(true));
        assert!(can.contains(&"autoplay".to_string()) && !can.contains(&"play".to_string()));
        let cant = names(offered_tools(false));
        assert!(cant.contains(&"autoplay".to_string()) && cant.contains(&"play".to_string()));
        assert_eq!(cant.len(), chat_tools().len() - usize::from(!crate::song_find::available()));
        assert_eq!(cant.contains(&crate::song_find::TOOL.to_string()), crate::song_find::available(), "song_find only while a service is on");
    }

    /// No tool goes out without a description.
    #[test]
    fn every_tool_is_described() {
        for (name, desc) in tool_list() {
            assert!(!desc.trim().is_empty(), "{name} has no description");
        }
    }

    /// `--dump-request` (what Projord's AI is trained on) fills to exactly what a run sends.
    #[test]
    fn request_template_fills_to_what_panoram_sends() {
        use crate::agent;
        let t = request_template(agent::Os::Linux, 1366, 768);
        assert_eq!(t["system"], agent::system_prompt_for(1366, 768, agent::Os::Linux));
        assert_eq!(t["tools"].as_array().unwrap().len(), chat_tools().len());
        let fill = |k: &str, from: &str, to: &str| t[k].as_str().unwrap().replace(from, to);
        assert_eq!(fill("request", "{request}", "open notes"), agent::request_line("open notes"));
        assert_eq!(fill("open_windows", "{open_windows}", "1 | a | b"), agent::open_windows_note("1 | a | b"));
        assert_eq!(fill("pages", "{pages}", "A | https://a.example/x"), agent::pages_note("A | https://a.example/x"));
        assert_eq!(fill("transcript", "{said}", "open notes"), agent::voice_transcript(&["open notes".to_string()]));
        assert_eq!(fill("images_for_call", "{id}", "call_7"), images_for_call("call_7"));
        let area = t["look"]["area"].as_str().unwrap().replace("{n}", "2").replace("{x0}", "0").replace("{y0}", "24").replace("{x1}", "48").replace("{y1}", "72");
        assert_eq!(area, agent::area_item(2, [0, 24, 48, 72]));
        assert_eq!(t["look"]["changed"].as_str().unwrap().replace("{areas}", &area), agent::changed_note(&area));
    }

    #[test]
    fn turns_grid_answers_into_pixels() {
        use base64::Engine as _;
        let img = image::RgbImage::new(1366, 768);
        let mut png = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        assert_eq!(image_size(&b64), Some((1366.0, 768.0)));

        // Projord's server promises the grid for every model it serves; the task check can say
        // its own server's model uses it; any other model is decided from its answers.
        assert_eq!(scale_for(crate::projord::OWN_MODEL, false), Scale::Grid);
        assert_eq!(scale_for("open-4b", true), Scale::Grid);
        assert_eq!(scale_for("open-4b", false), Scale::Unknown);

        // An open model's grid answer for the Save button (1060-1180, 700-736 on the test screen).
        let mut a = json!({ "action": "left_click", "coordinate": [817, 929] });
        grid_to_pixels("computer", &mut a, (1366.0, 768.0));
        assert_eq!(a["coordinate"], json!([1116, 713]));
        let mut d = json!({ "strokes": [{ "points": [[0, 0], [1000, 500]] }] });
        grid_to_pixels("draw", &mut d, (1366.0, 768.0));
        assert_eq!(d["strokes"][0]["points"], json!([[0, 0], [1366, 384]]));
    }

    fn chat(model: &str) -> Chat {
        Chat {
            s: RunSettings { model: model.into(), projord: false, own: None },
            messages: vec![],
            scale: scale_for(model, false),
            size: Some((1366.0, 768.0)),
            words: None,
        }
    }

    fn click(c: &mut Chat, x: i64, y: i64) -> Value {
        let mut a = json!({ "action": "left_click", "coordinate": [x, y] });
        c.place("computer", &mut a);
        a["coordinate"].clone()
    }

    /// A model of unknown scale is read in pixels until an answer shows which: past the
    /// screenshot's edge but within 1000 is the grid, above 1000 is pixels. The choice holds.
    #[test]
    fn reads_the_scale_from_the_answers() {
        // Fits both: read as pixels, still unknown.
        let mut c = chat("open-4b");
        assert_eq!(click(&mut c, 500, 500), json!([500, 500]));
        assert_eq!(c.scale, Scale::Unknown);
        // 929 is below a 768-high screenshot: the grid, from this answer on.
        assert_eq!(click(&mut c, 817, 929), json!([1116, 713]));
        assert_eq!(c.scale, Scale::Grid);
        assert_eq!(click(&mut c, 500, 500), json!([683, 384]));

        // 1200 is past the grid: pixels, and a later number past the edge doesn't change it.
        let mut c = chat("open-4b");
        assert_eq!(click(&mut c, 1200, 300), json!([1200, 300]));
        assert_eq!(c.scale, Scale::Pixels);
        assert_eq!(click(&mut c, 500, 900), json!([500, 900]));

        // A grid model answering above 1000 is in pixels after all.
        let mut c = chat(crate::projord::OWN_MODEL);
        assert_eq!(click(&mut c, 500, 500), json!([683, 384]));
        assert_eq!(click(&mut c, 1250, 700), json!([1250, 700]));
        assert_eq!(c.scale, Scale::Pixels);

        // Draw strokes and zoom regions count as evidence too.
        let mut c = chat("open-4b");
        let mut d = json!({ "strokes": [{ "points": [[100, 990]] }] });
        c.place("draw", &mut d);
        assert_eq!(c.scale, Scale::Grid);
        assert_eq!(d["strokes"][0]["points"], json!([[137, 760]]));
    }

    #[test]
    fn prunes_old_screenshots_in_a_batch() {
        let shot = |i: usize| json!({ "role": "user", "content": [{ "type": "text", "text": format!("step {i}") }, image_part("aGk=")] });
        let mut m: Vec<Value> = (0..PRUNE_ABOVE).map(shot).collect();
        prune_images_to(&mut m, KEEP_IMAGES, PRUNE_ABOVE);
        assert_eq!(images_left(&m), PRUNE_ABOVE, "nothing removed at the limit");
        m.push(shot(PRUNE_ABOVE));
        prune_images_to(&mut m, KEEP_IMAGES, PRUNE_ABOVE);
        assert_eq!(images_left(&m), KEEP_IMAGES);
        // The newest ones are the ones kept.
        assert_eq!(m.last().unwrap()["content"][1]["type"], "image_url");
        assert_eq!(m[0]["content"][1]["type"], "text");
        // Today's shape is these numbers; "lean" keeps fewer.
        let today = crate::screen::shape_named("today");
        assert_eq!((today.keep_images, today.prune_above), (KEEP_IMAGES, PRUNE_ABOVE));
        let lean = crate::screen::shape_named("lean");
        let mut m: Vec<Value> = (0..=lean.prune_above).map(shot).collect();
        prune_images_to(&mut m, lean.keep_images, lean.prune_above);
        assert_eq!(images_left(&m), lean.keep_images);
    }

    /// A request over the relay's limit loses its oldest screenshots until it fits, never the
    /// newest; one under it is left alone.
    #[test]
    fn a_request_is_kept_under_the_relays_limit() {
        let big = "A".repeat(1000);
        let shot = |i: usize| json!({ "role": "user", "content": [{ "type": "text", "text": format!("step {i}") }, image_part(&big)] });
        let mut body = json!({ "messages": (0..5).map(shot).collect::<Vec<_>>() });
        let size = serde_json::to_vec(&body).unwrap().len();
        assert_eq!(fit_body(&mut body, size), 0, "at the limit: nothing taken");
        let taken = fit_body(&mut body, size - 2500);
        assert_eq!(taken, 3);
        assert!(serde_json::to_vec(&body).unwrap().len() <= size - 2500);
        let m = body["messages"].as_array().unwrap().clone();
        assert_eq!(m[4]["content"][1]["type"], "image_url", "the newest kept");
        assert_eq!(m[0]["content"][1]["type"], "text");
        assert_eq!(fit_body(&mut body, 10), 1, "down to the newest, and no further");
        assert_eq!(images_left(body["messages"].as_array().unwrap()), 1);
    }
}

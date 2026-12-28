use super::*;

const AREA: Area = Area { l: 0.0, t: 0.0, r: 1920.0, b: 1032.0 };
const QUIET: Reading = Reading { level: 0.0, pitch: 0.4, active: false };
const TALK: Reading = Reading { level: 0.6, pitch: 0.5, active: true };
const DT: f32 = 1.0 / 60.0;

fn shown(id: u64, text: &str, message: bool, tone: Tone) -> Shown {
    Shown { id, text: text.into(), message, tone, ..Default::default() }
}

fn run(bar: &mut Bar, secs: f32, voice: Reading, busy: bool, latest: &Shown) {
    for _ in 0..(secs / DT) as usize {
        bar.step(DT, voice, busy, latest);
    }
}

/// What shows is what Pano says (spoken.rs): a reply comes up as it's heard, sentence by
/// sentence; a status line goes under it instead of replacing it, and takes over once it's
/// said; a newer reply waits until it's heard; a cut leaves only what was heard; a reply
/// replaced before a word of it is heard never shows; a message that isn't said comes up at
/// once. One test, as the speakers' clock in tests is shared.
#[test]
fn the_screen_follows_the_voice() {
    use crate::spoken;
    let mut bar = Bar::new(1.0, AREA);
    bar.voice_live = Some(true);
    // Words of the message showing (not the status line under it).
    let words = |bar: &Bar| bar.content.as_ref().map_or(0, |c| c.word_alpha(bar.t + 1.0).iter().take(c.message_words()).filter(|&&a| a >= 1.0).count());
    let text = |bar: &Bar| bar.content.as_ref().map(|c| c.text.clone()).unwrap_or_default();
    spoken::set_test_position(0);

    // A reply of two sentences: nothing until the voice takes it up and its first sound plays.
    let a = shown(900_001, "It's sunny today. Tomorrow brings rain.", true, Tone::Normal);
    spoken::queued(a.id);
    run(&mut bar, 0.3, QUIET, false, &a);
    assert!(bar.content.is_none(), "nothing before the voice takes it up");
    spoken::taken(a.id, 6);
    spoken::played(a.id, 3, 100, 1000);
    spoken::played(a.id, 3, 1000, 2000);
    run(&mut bar, 0.2, QUIET, false, &a);
    assert!(bar.content.is_none(), "nothing before its first sound");
    spoken::set_test_position(500);
    run(&mut bar, 0.2, QUIET, false, &a);
    assert_eq!(words(&bar), 3, "the first sentence as it's heard");

    // A status line while it's said goes under it.
    let s = shown(900_002, "Searching the web", false, Tone::Normal);
    run(&mut bar, 0.2, QUIET, true, &s);
    let c = bar.content.as_ref().unwrap();
    assert!(c.kind == Kind::Message && c.under.as_deref() == Some("Searching the web"));
    assert_eq!(text(&bar), a.text);
    spoken::set_test_position(1500);
    run(&mut bar, 0.1, QUIET, true, &s);
    assert_eq!(words(&bar), 6, "the second sentence as it starts");
    // Said: the status line takes over while Panoram is still busy.
    spoken::set_test_position(2000);
    spoken::ended(a.id, false);
    run(&mut bar, 0.1, QUIET, true, &s);
    assert!(bar.content.as_ref().is_some_and(|c| c.kind == Kind::Steps));

    // The next reply comes up with its first sound, not before.
    let b = shown(900_003, "Found it. Opening the page.", true, Tone::Normal);
    spoken::queued(b.id);
    spoken::taken(b.id, 5);
    spoken::played(b.id, 2, 3000, 3400);
    spoken::played(b.id, 3, 3400, 4200);
    run(&mut bar, 0.2, QUIET, true, &b);
    assert!(bar.content.as_ref().is_some_and(|c| c.kind == Kind::Steps), "waits for its sound");
    spoken::set_test_position(3100);
    run(&mut bar, 0.2, QUIET, true, &b);
    assert_eq!(text(&bar), b.text);
    assert_eq!(words(&bar), 2);

    // One sent after it waits behind it.
    let c = shown(900_004, "Here's the next thing.", true, Tone::Normal);
    spoken::queued(c.id);
    run(&mut bar, 0.3, QUIET, true, &c);
    assert_eq!(text(&bar), b.text, "the newer reply waits until it's said");

    // Talked over a little into "Opening the page.": only what was heard stays.
    spoken::set_test_position(3500);
    spoken::ended(b.id, true);
    run(&mut bar, 0.1, QUIET, false, &c);
    assert_eq!(text(&bar), "Found it. Opening\u{2026}");
    assert_eq!(words(&bar), 3);

    // Replaced before a word was heard: never shown.
    spoken::replaced(c.id);
    run(&mut bar, 0.1, QUIET, false, &c);
    assert!(bar.next.is_empty());
    assert_eq!(text(&bar), "Found it. Opening\u{2026}");

    // A message that isn't said: up once it's had time to be linked.
    let d = shown(900_005, "Voice replies off", true, Tone::Normal);
    run(&mut bar, 0.2, QUIET, false, &d);
    assert_eq!(text(&bar), d.text);
    assert_eq!(words(&bar), 3);

    // A notice that isn't said (the usage left) coming while a reply waits for its first sound:
    // the reply still comes up and is said in full, and the notice follows it.
    let e = shown(900_006, "Here's what I found.", true, Tone::Normal);
    spoken::queued(e.id);
    spoken::taken(e.id, 4);
    spoken::played(e.id, 4, 5000, 6000);
    run(&mut bar, 0.1, QUIET, true, &e);
    let f = shown(900_007, "20% of today's usage left.", true, Tone::Normal);
    run(&mut bar, 0.3, QUIET, true, &f);
    assert_eq!(text(&bar), d.text, "neither before the reply's sound");
    spoken::set_test_position(5100);
    run(&mut bar, 0.2, QUIET, true, &f);
    assert_eq!(text(&bar), e.text, "the reply as it's heard, not the notice");
    spoken::set_test_position(6000);
    spoken::ended(e.id, false);
    run(&mut bar, 0.2, QUIET, true, &f);
    assert_eq!(text(&bar), f.text, "the notice once the reply is said");
}

/// Under half of the usage left: the ring springs in and the orb shrinks; above half,
/// nothing extra. Its colour goes green, orange, red, bright all the way.
#[test]
fn usage_ring_shows_under_half() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.set_usage(Some(0.8));
    run(&mut bar, 1.0, TALK, false, &none);
    assert!(bar.orb.ring.p.abs() < 0.01, "no ring above half");
    bar.set_usage(Some(0.2));
    run(&mut bar, 2.0, TALK, false, &none);
    assert!((bar.orb.ring.p - 1.0).abs() < 0.01 && (bar.orb.ring_f.p - 0.2).abs() < 0.01);
    bar.set_usage(None);
    run(&mut bar, 2.0, TALK, false, &none);
    assert!(bar.orb.ring.p.abs() < 0.01, "no ring when usage isn't counted");

    use crate::orb::{oklch, usage_colour};

    let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1.5);
    assert!(close(usage_colour(0.5), tone("plus")[1]), "{:?}", usage_colour(0.5));
    assert!(close(usage_colour(0.25), tone("warning")[1]), "{:?}", usage_colour(0.25));
    assert!(close(usage_colour(0.0), tone("stop")[1]), "{:?}", usage_colour(0.0));
    // Between orange and green it stays bright: no muddy brown, as a plain RGB mix gives.
    let mid = usage_colour(0.375);
    let plain = mix(tone("warning")[1], tone("plus")[1], 0.5);
    assert!(oklch(mid)[1] > oklch(plain)[1] + 0.02, "{mid:?}");
}

/// Panoram's start: big in the middle while the intro plays, then to its spot and its usual
/// size on the spring, with no jump on any frame, then closed as usual.
#[test]
fn intro_holds_in_the_middle_then_glides_to_its_spot() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(3.0, true);
    run(&mut bar, 2.5, QUIET, false, &none);
    let (x, y, w, h) = bar.frame_rect().unwrap();
    let (cx, cy) = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
    assert!((cx - 960.0).abs() < 2.0 && (cy - 516.0).abs() < 2.0, "held in the middle: {cx}, {cy}");
    assert!(w as f32 > CIRCLE * (INTRO_ZOOM - 0.2), "big: {w}");
    // Leaving: every frame moves a little, never a jump.
    let mut last = (cx, cy, w as f32);
    let mut biggest = 0f32;
    for _ in 0..(2.0 / DT) as usize {
        bar.step(DT, QUIET, false, &none);
        let Some((x, y, w, h)) = bar.frame_rect() else { break };
        let now = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0, w as f32);
        biggest = biggest.max((now.0 - last.0).hypot(now.1 - last.1)).max((now.2 - last.2).abs());
        last = now;
        if bar.intro_until.is_none() {
            break;
        }
    }
    assert!(bar.intro_until.is_none(), "settled");
    assert!(biggest < 60.0, "no frame jumps: the biggest step was {biggest} px");
    assert!((bar.zoom.p - 1.0).abs() < 1e-6);
    // At its spot (top middle) at its usual size, then it closes as usual.
    let (_, y, w, _) = bar.frame_rect().unwrap();
    assert!(y < 60 && (w as f32) < CIRCLE * 1.3, "at its spot: y {y}, w {w}");
    run(&mut bar, 2.0, QUIET, false, &none);
    assert!(!bar.shown());
}

/// The first intro counts as played only once it reaches its end: one cut off partway (by
/// quitting or going to sleep) plays again in full the next time Panoram opens.
#[test]
fn first_intro_counts_only_at_its_end() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(3.0, true);
    run(&mut bar, 2.0, QUIET, false, &none);
    assert!(bar.intro_first, "still playing: not played yet");
    let mut n = 0;
    while bar.intro_until.is_some() && n < (4.0 / DT) as usize {
        bar.step(DT, QUIET, false, &none);
        n += 1;
    }
    assert!(bar.intro_until.is_none() && !bar.intro_first, "played to its end");
    // A later opening isn't the first.
    bar.intro(0.0, false);
    assert!(!bar.intro_first);
}

/// The very first start: the orb alone while held, then its dark circle grows in on the way,
/// smoothly, and is full just as the bar first reaches its spot. Later starts have it all along.
#[test]
fn first_start_grows_the_dark_circle_on_the_way() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(1.0, true);
    run(&mut bar, 0.9, QUIET, false, &none);
    assert_eq!(bar.hole, 0.0, "only the orb while held");
    // No dark fill: inside the circle, away from the orb, far less is drawn than with it.
    let (x0, y0, w, h) = bar.frame_rect().unwrap();
    let alpha_near_rim = |bar: &Bar| {
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        bar.render(&mut buf, w as usize, h as usize, x0 as f32, y0 as f32);
        let (i, j) = (w as usize / 2 + (bar.w.p * bar.scale() * 0.45) as usize, h as usize / 2);
        buf[(j * w as usize + i) * 4 + 3]
    };
    let without = alpha_near_rim(&bar);
    bar.hole = 1.0;
    let with = alpha_near_rim(&bar);
    bar.hole = 0.0;
    assert!(with > 200 && without < 60, "no dark circle while held: {without} without, {with} with");
    save(&bar, "intro-held");
    let start_y = bar.y.p;
    let goal_y = bar.dock().ay;
    let (mut last, mut biggest, mut arrived_at) = (0f32, 0f32, None);
    let mut n = 0;
    while bar.intro_until.is_some() && n < (3.0 / DT) as usize {
        bar.step(DT, QUIET, false, &none);
        biggest = biggest.max(bar.hole - last);
        assert!(bar.hole >= last, "never shrinks back");
        last = bar.hole;
        let travelled = (start_y - bar.y.p) / (start_y - goal_y);
        if arrived_at.is_none() && travelled >= 1.0 {
            println!("arrived on frame {n}");
            arrived_at = Some(bar.hole);
        }
        // Frames counted from leaving the middle.
        if bar.intro_until.is_some_and(|until| bar.t < until) {
            assert_eq!(bar.hole, 0.0, "only the orb while held");
            continue;
        }
        save(&bar, &format!("intro-{n:03}"));
        n += 1;
    }
    assert_eq!(arrived_at, Some(1.0), "full just as it reaches its spot");
    // The glide takes about a dozen frames; the circle's growth eases along it, no jump.
    assert!(biggest < 0.2, "grows smoothly: the biggest step was {biggest}");
    assert_eq!(bar.hole, 1.0);
    // Later starts: the circle is there all along.
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(0.0, false);
    bar.step(DT, QUIET, false, &none);
    assert_eq!(bar.hole, 1.0);
}

/// Cost, for the speed rule: a big first-start frame with the circle growing in, against the
/// same frame with the circle full (as it was drawn before).
#[test]
fn first_start_frame_cost() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(0.0, true);
    run(&mut bar, 0.12, QUIET, false, &none);
    assert!(bar.hole > 0.0 && bar.hole < 1.0, "{}", bar.hole);
    let (x0, y0, w, h) = bar.frame_rect().unwrap();
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    let mut time = |bar: &Bar| {
        let t0 = std::time::Instant::now();
        for _ in 0..50 {
            buf.fill(0);
            bar.render(&mut buf, w as usize, h as usize, x0 as f32, y0 as f32);
        }
        t0.elapsed().as_secs_f64() * 20.0
    };
    let growing = time(&bar);
    let hole = bar.hole;
    bar.hole = 1.0;
    let full = time(&bar);
    println!("first-start frame {w}x{h}: {growing:.2} ms growing (hole {hole:.2}), {full:.2} ms full");
}

/// Something to say during the start waits: the big bar never shows text.
#[test]
fn no_text_while_big() {
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(1.0, true);
    let msg = shown(1, "Hi, I'm Pano.", true, Tone::Normal);
    let mut widest_while_big = 0f32;
    for _ in 0..(3.0 / DT) as usize {
        bar.step(DT, QUIET, false, &msg);
        if bar.zoom.p > 1.02 {
            widest_while_big = widest_while_big.max(bar.w.p);
        }
    }
    assert!(widest_while_big < CIRCLE + 1.0, "stayed a circle while big: {widest_while_big}");
    assert!(bar.w.p > CIRCLE * 2.0, "then showed the message");
}

/// Every later start: no wait in the middle, straight to its spot.
#[test]
fn later_starts_leave_the_middle_at_once() {
    let none = Shown::default();
    let mut bar = Bar::new(1.0, AREA);
    bar.intro(0.0, false);
    run(&mut bar, 0.5, QUIET, false, &none);
    let (_, y, _, _) = bar.frame_rect().unwrap();
    assert!(y < 400, "already on its way up: y {y}");
}

/// Renders the whole work area to a PNG over a light page, when PANORAM_BAR_DIR is set.
fn save(bar: &Bar, name: &str) {
    let Ok(dir) = std::env::var("PANORAM_BAR_DIR") else { return };
    let Some((x0, y0, w, h)) = bar.frame_rect() else { return };
    let (w, h) = (w as usize, h as usize);
    let mut buf = vec![0u8; w * h * 4];
    bar.render(&mut buf, w, h, x0 as f32, y0 as f32);
    let (cw, ch) = (AREA.r as u32 / 2, 400u32);
    let mut img = image::RgbImage::from_pixel(cw, ch, image::Rgb([236, 240, 245]));
    // Crop around the bar, kept on screen.
    let ox = (x0 + w as i32 / 2 - cw as i32 / 2).clamp(0, AREA.r as i32 - cw as i32);
    let oy = (y0 + h as i32 / 2 - ch as i32 / 2).clamp(0, AREA.b as i32 - ch as i32);
    for j in 0..h {
        for i in 0..w {
            let (sx, sy) = (x0 + i as i32 - ox, y0 + j as i32 - oy);
            if sx < 0 || sy < 0 || sx >= cw as i32 || sy >= ch as i32 {
                continue;
            }
            let k = (j * w + i) * 4;
            let a = buf[k + 3] as f32 / 255.0;
            let px = img.get_pixel_mut(sx as u32, sy as u32);
            for (c, s) in [(0, 2), (1, 1), (2, 0)] {
                px.0[c] = (buf[k + s] as f32 + px.0[c] as f32 * (1.0 - a)).min(255.0) as u8;
            }
        }
    }
    img.save(format!("{dir}/bar-{name}.png")).unwrap();
}

#[test]
fn opens_listens_replies_and_closes() {
    let mut bar = Bar::new(1.5, AREA);
    let none = Shown::default();
    assert!(!bar.shown(), "hidden until used");
    // Speaking opens it: a circle first, which grows in, then the pill with "Listening".
    bar.step(DT, TALK, false, &none);
    assert!(bar.shown());
    assert!(bar.scale() < 0.2, "the circle grows in from nothing");
    run(&mut bar, 0.2, TALK, false, &none);
    assert!((bar.w.p - CIRCLE * 1.5).abs() < 1.0, "still the circle while it grows in");
    run(&mut bar, 1.0, TALK, false, &none);
    save(&bar, "1-listening");
    assert!(bar.w.p > CIRCLE * 1.5 + 50.0, "widened for \"Listening\"");
    // Docked: centred at the top, one padding down.
    let cx = bar.x.p + bar.w.p / 2.0;
    assert!((cx - 960.0).abs() < 2.0 && (bar.y.p - EDGE * 1.5).abs() < 1.0, "docked top middle: {cx} {}", bar.y.p);

    // Steps while working: the newest bright, older ones dimmed.
    let mut id = 0;
    for s in ["Opening Chrome", "Searching \u{2018}Hugging Face owner\u{2019}", "Reading the result"] {
        id += 1;
        run(&mut bar, 0.5, QUIET, true, &shown(id, s, false, Tone::Normal));
    }
    run(&mut bar, 1.0, QUIET, true, &shown(id, "Reading the result", false, Tone::Normal));
    save(&bar, "2-steps");
    assert_eq!(bar.steps.len(), 3);
    run(&mut bar, 0.5, QUIET, true, &shown(id + 1, "Thinking\u{2026}", false, Tone::Normal));
    assert_eq!(bar.steps.last().map(String::as_str), Some("Thinking"), "no trailing dots");
    id += 1;
    assert!(bar.h.p > CIRCLE * 1.5 * 1.5, "taller for three steps");

    // A reply: words fade in first to last, and its reading time starts after the last.
    id += 1;
    let reply = shown(id, "Hugging Face is a privately held company. Cl\u{e9}ment Delangue, Julien Chaumond and Thomas Wolf founded it in 2016.", true, Tone::Normal);
    bar.step(DT, QUIET, false, &reply);
    run(&mut bar, 0.25, QUIET, false, &reply);
    save(&bar, "3-reply-revealing");
    run(&mut bar, 1.5, QUIET, false, &reply);
    save(&bar, "4-reply");
    let c = bar.content.as_ref().unwrap();
    let words = c.block.words as f32;
    assert!((c.until - c.revealed_at - (MESSAGE_HOLD + words * MESSAGE_PER_WORD)).abs() < 0.01);
    assert!(bar.w.p <= (CONTENT_X + PAD + MAX_TEXT_W + 4.0) * 1.5, "no wider than the longest line");

    // After its reading time it closes: back to the circle without going below it, then gone.
    let mut smallest = f32::MAX;
    let mut steps = 0;
    while bar.shown() && steps < 60 * 30 {
        bar.step(DT, QUIET, false, &reply);
        smallest = smallest.min(bar.w.p).min(bar.h.p);
        steps += 1;
    }
    assert!(!bar.shown(), "closed after the reading time");
    assert!(smallest >= CIRCLE * 1.5 - 0.01, "went below the circle: {smallest}");
}

#[test]
fn colours_follow_the_tone() {
    let mut bar = Bar::new(1.0, AREA);
    let warn = shown(1, "I didn't catch that. Could you say it again?", true, Tone::Warning);
    run(&mut bar, 1.5, QUIET, false, &warn);
    save(&bar, "5-warning");
    assert!((bar.colors[1][0] - tone("warning")[1][0]).abs() < 2.0, "orange for a warning");
    let ask = shown(2, "Delete 3 files from Downloads? Say yes or no.", true, Tone::Confirm);
    run(&mut bar, 1.5, QUIET, false, &ask);
    save(&bar, "6-confirm");
    assert!((bar.colors[1][1] - tone("stop")[1][1]).abs() < 2.0, "red to confirm");
    // A question stays up until answered, well past a normal reading time.
    run(&mut bar, 30.0, QUIET, false, &ask);
    assert!(bar.shown() && bar.content.is_some(), "the question should still be up");
    let ok = shown(3, "Deleted.", true, Tone::Normal);
    run(&mut bar, 1.5, QUIET, false, &ok);
    assert!((bar.colors[1][2] - tone("pro")[1][2]).abs() < 2.0, "blue again");
}

#[test]
fn a_status_line_doesnt_lose_a_question() {
    let mut bar = Bar::new(1.0, AREA);
    run(&mut bar, 1.0, QUIET, false, &shown(1, "Chrome is open. Which profile should I use?", true, Tone::Confirm));
    // Someone speaks: "Thinking…", then it wasn't for Panoram and the status clears.
    run(&mut bar, 0.5, QUIET, true, &shown(2, "Thinking\u{2026}", false, Tone::Normal));
    assert_eq!(bar.content.as_ref().unwrap().kind, Kind::Steps);
    run(&mut bar, 0.5, QUIET, false, &shown(3, "", false, Tone::Normal));
    assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message), "the reply should come back");
    // "Pano, clear" takes everything down.
    bar.apply(BarCommand::Clear);
    run(&mut bar, 3.0, QUIET, false, &shown(4, "", true, Tone::Normal));
    assert!(!bar.shown(), "cleared and closed");
}

#[test]
fn a_noise_doesnt_take_down_a_reply_as_it_arrives() {
    let mut bar = Bar::new(1.0, AREA);
    let done = shown(1, &crate::agreement::confirmed_line(), true, Tone::Success);
    run(&mut bar, 0.2, QUIET, false, &done);
    // A sound the moment it arrives (the agreement's "Thank you." noise, Dec 21, 2026).
    run(&mut bar, 0.3, TALK, false, &done);
    assert!(bar.content.is_some(), "the confirmed line went before it was seen");
    run(&mut bar, 1.0, QUIET, false, &done);
    assert!(bar.colors[1][1] > bar.colors[1][0] && bar.colors[1][1] > bar.colors[1][2], "the orb turned green");
}

#[test]
fn a_new_question_takes_the_old_answer_down() {
    let mut bar = Bar::new(1.0, AREA);
    run(&mut bar, 1.0, QUIET, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
    assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message));
    // Asking again: the old answer stays (no shrinking to the orb) until "Thinking" replaces it.
    run(&mut bar, 0.8, TALK, false, &shown(1, "Hugging Face is a privately held company.", true, Tone::Normal));
    assert!(bar.content.is_some(), "the answer went while talking, so the bubble shrank");
    run(&mut bar, 0.5, QUIET, true, &shown(2, "Thinking\u{2026}", false, Tone::Normal));
    run(&mut bar, 0.5, QUIET, true, &shown(3, "", false, Tone::Normal));
    assert!(bar.content.as_ref().map_or(true, |c| c.kind != Kind::Message), "the old answer came back");
    // A question waiting for an answer stays up while you answer it.
    run(&mut bar, 1.0, QUIET, false, &shown(4, "Delete it?", true, Tone::Confirm));
    run(&mut bar, 0.5, TALK, false, &shown(4, "Delete it?", true, Tone::Confirm));
    assert_eq!(bar.content.as_ref().map(|c| c.kind), Some(Kind::Message), "the question went while answering");
}

#[test]
fn stays_up_while_busy() {
    let mut bar = Bar::new(1.0, AREA);
    run(&mut bar, 1.0, TALK, false, &Shown::default());
    run(&mut bar, 10.0, QUIET, true, &shown(1, "Thinking\u{2026}", false, Tone::Normal));
    assert!(bar.shown() && !bar.closing, "closed while Panoram was busy");
    assert!(bar.content.is_some(), "the status line faded while busy");
    assert!(bar.animating(), "the busy breath keeps it moving");
    run(&mut bar, 6.0, QUIET, false, &shown(1, "Thinking\u{2026}", false, Tone::Normal));
    assert!(!bar.shown(), "should close once idle");
    assert!(!bar.animating(), "nothing to draw while hidden");
}

#[test]
fn rests_without_redrawing() {
    let mut bar = Bar::new(1.0, AREA);
    let m = shown(1, "Added 16 rows to Sales tracker", true, Tone::Normal);
    run(&mut bar, 3.0, QUIET, false, &m);
    assert!(bar.shown());
    assert!(!bar.animating(), "a still message shouldn't redraw");
}

/// Quitting: the bar goes back to the circle and shrinks away, even with a pinned question or
/// the pointer on it, and nothing opens it again.
#[test]
fn quitting_closes_it_with_its_animation() {
    let mut bar = Bar::new(1.0, AREA);
    let m = shown(1, "Delete 3 files?", true, Tone::Confirm);
    run(&mut bar, 1.5, QUIET, false, &m);
    assert!(bar.shown());
    bar.hovered = true;
    bar.leaving = true;
    run(&mut bar, 0.05, QUIET, false, &m);
    assert!(bar.shown() && bar.closing, "it closes, not vanishes");
    run(&mut bar, 2.0, TALK, true, &m);
    assert!(!bar.shown(), "gone after its animation");
}

/// Shrinking from a bubble back to the circle: the circle stays at the spot's anchored corner
/// (owner, Dec 26, 2026), at every spot.
#[test]
fn shrinks_into_its_anchored_corner() {
    for (top, col) in [(true, Col::Left), (false, Col::Right), (true, Col::Middle)] {
        let mut bar = Bar::new(1.0, AREA);
        bar.apply(BarCommand::Spot { top, col });
        let m = shown(1, "A longer message that makes the bubble wide and tall enough to notice where it shrinks to.", true, Tone::Normal);
        run(&mut bar, 1.5, QUIET, false, &m);
        assert!(bar.w.p > CIRCLE * 2.0, "a bubble first");
        // The corner it grows from: its left, middle or right, at its top or bottom.
        let an = bar.anchor;
        let corner = |b: &Bar| {
            let x = match an.grow {
                Grow::Right => b.x.p,
                Grow::Both => b.x.p + b.w.p / 2.0,
                Grow::Left => b.x.p + b.w.p,
            };
            (x, if an.top { b.y.p } else { b.y.p + b.h.p })
        };
        let anchored = corner(&bar);
        bar.leaving = true;
        let mut steps = 0;
        while bar.w.p > CIRCLE + 1.0 && steps < 600 {
            bar.step(1.0 / 120.0, QUIET, false, &m);
            steps += 1;
        }
        assert!(bar.shown(), "caught while it's the circle");
        let now = corner(&bar);
        assert!((now.0 - anchored.0).abs() < 4.0 && (now.1 - anchored.1).abs() < 4.0, "{top} {col:?}: {now:?} vs {anchored:?}");
    }
}

/// "Move out of the way": the spot that covers least of the window in front, clear of the
/// pointer, and somewhere new. With nothing to go by, the old nudge.
#[test]
fn moves_off_what_matters_unless_the_user_has_it() {
    let mut bar = Bar::new(1.0, AREA);
    let m = shown(1, "I've opened the sign-in page. Sign in there, and I'll carry on.", true, Tone::Normal);
    run(&mut bar, 1.5, QUIET, false, &m);
    let here = |b: &Bar| [b.x.p, b.y.p, b.x.p + b.w.p, b.y.p + b.h.p];
    let covered = here(&bar);
    // Something it doesn't cover: it stays.
    assert!(!bar.uncover([0.0, 900.0, 50.0, 950.0], false));
    // The pointer on it, or held: it stays.
    assert!(!bar.uncover(covered, true));
    assert!(bar.press(covered[0] + 20.0, covered[1] + 10.0));
    assert!(!bar.uncover(covered, false), "held");
    bar.release();
    // Just put there by the user: it stays.
    bar.placed();
    assert!(!bar.uncover(covered, false), "just placed");
    bar.placed_at = Some(bar.t - PLACED_HOLD - 0.5);
    // Later: it moves, to a spot clear of what it covered.
    assert!(bar.uncover(covered, false));
    run(&mut bar, 1.5, QUIET, false, &m);
    let now = here(&bar);
    let clear = now[2] <= covered[0] || now[0] >= covered[2] || now[3] <= covered[1] || now[1] >= covered[3];
    assert!(clear, "still over it: {now:?} vs {covered:?}");
    // The user puts it back over the same thing: it's left there.
    let (gx, gy) = (now[0] + 20.0, now[1] + 10.0);
    assert!(bar.press(gx, gy));
    bar.drag_to(covered[0] + 20.0, covered[1] + 10.0);
    bar.release();
    run(&mut bar, 1.5, QUIET, false, &m);
    let back = here(&bar);
    assert!(back[0] < covered[2] && covered[0] < back[2] && back[1] < covered[3] && covered[1] < back[3], "dragged back: {back:?}");
    // Long after the drop, still left there.
    bar.uncovered = bar.uncovered.map(|(at, r)| (at - 60.0, r));
    bar.placed_at = bar.placed_at.map(|p| p - 30.0);
    assert!(!bar.uncover(covered, false), "put back on purpose");
    // Something else it covers later still moves it.
    bar.uncovered = None;
    assert!(bar.uncover(here(&bar), false));
}

/// Moving off things on its own settles (owner, Dec 26, 2026: the bar jumped back and forth
/// between two spots): it moves only to a spot clearly better, never while moving or changing
/// size, and rests a few seconds after each move.
#[test]
fn moving_off_things_settles() {
    let mut bar = Bar::new(1.0, AREA);
    let m = shown(1, "I've opened the sign-in page. Sign in there, and I'll carry on.", true, Tone::Normal);
    run(&mut bar, 1.5, QUIET, false, &m);
    let here = |b: &Bar| [b.x.p, b.y.p, b.x.p + b.w.p, b.y.p + b.h.p];
    // A box as big as the screen: covered wherever it goes, so it stays, however often asked.
    let start = here(&bar);
    for _ in 0..5 {
        assert!(!bar.uncover([0.0, 0.0, 1920.0, 1032.0], false), "nowhere is better");
        run(&mut bar, 0.3, QUIET, false, &m);
    }
    let same = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5);
    assert!(same(here(&bar), start), "stayed: {:?} vs {start:?}", here(&bar));
    // Something it covers: it moves once, and not again while it moves or rests.
    assert!(bar.uncover(start, false));
    run(&mut bar, 0.05, QUIET, false, &m);
    let moving = here(&bar);
    assert!(!bar.uncover(moving, false), "still moving");
    run(&mut bar, 1.5, QUIET, false, &m);
    let first = here(&bar);
    assert!(!bar.uncover(first, false), "resting after a move");
    // After the rest, something it covers there moves it again, clear of it.
    bar.uncovered = bar.uncovered.map(|(at, r)| (at - SETTLE, r));
    assert!(bar.uncover(first, false));
    run(&mut bar, 1.5, QUIET, false, &m);
    let second = here(&bar);
    let over = |a: [f32; 4], b: [f32; 4]| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
    assert!(!over(second, first), "off the second thing: {second:?} vs {first:?}");
}

#[test]
fn moves_out_of_the_way_of_the_window_and_pointer() {
    let mut bar = Bar::new(1.0, AREA);
    let m = shown(1, "Delete it?", true, Tone::Confirm);
    run(&mut bar, 1.5, QUIET, false, &m);
    // A window over the left two-thirds, the pointer in it: the right side, and not the
    // top middle, where the bar is now.
    bar.apply(BarCommand::Away { avoid: Some([0, 0, 1200, 1032]), pointer: Some((300, 200)) });
    run(&mut bar, 1.5, QUIET, false, &m);
    assert_eq!(bar.anchor.grow, Grow::Left, "to the right side");
    assert!(bar.x.p > 1200.0, "clear of the window: {}", bar.x.p);
    // A maximized window: the pointer decides. Bottom right, pointer there: away from it.
    bar.apply(BarCommand::Away { avoid: Some([-8, -8, 1928, 1040]), pointer: Some((1800, 1000)) });
    run(&mut bar, 1.5, QUIET, false, &m);
    assert!(bar.x.p < 960.0 || bar.y.p < 500.0, "away from the pointer: {}, {}", bar.x.p, bar.y.p);
    let (x, y) = (bar.x.p, bar.y.p);
    // Asked again, with the same window: it moves again.
    bar.apply(BarCommand::Away { avoid: Some([-8, -8, 1928, 1040]), pointer: Some((1800, 1000)) });
    run(&mut bar, 1.5, QUIET, false, &m);
    assert!((bar.x.p - x).abs() > 50.0 || (bar.y.p - y).abs() > 50.0, "it stayed put");
    // Nothing known: still moves (toward the side with more room).
    let before = bar.anchor;
    bar.apply(BarCommand::Away { avoid: None, pointer: None });
    assert_ne!(bar.anchor, before);
}

#[test]
fn drags_snaps_docks_and_moves_by_voice() {
    let mut bar = Bar::new(1.0, AREA);
    // A question stays up, so the bar stays open through the test.
    let m = shown(1, "Delete it?", true, Tone::Confirm);
    run(&mut bar, 1.5, QUIET, false, &m);
    // A click without dragging: a click, no move.
    let (x, y) = (bar.x.p + 20.0, bar.y.p + 20.0);
    assert!(bar.press(x, y));
    assert!(bar.release(), "a click opens the chat");
    assert_eq!(bar.anchor, bar.dock());
    // Drag toward the left edge and drop: it snaps 16 px from the edge, growing rightward.
    assert!(bar.press(x, y));
    for i in 0..30 {
        bar.drag_to(x - i as f32 * 30.0, y + i as f32 * 10.0);
        bar.step(DT, QUIET, false, &m);
    }
    assert!(!bar.release());
    run(&mut bar, 1.5, QUIET, false, &m);
    save(&bar, "7-dropped-left");
    assert_eq!(bar.anchor.grow, Grow::Right);
    assert!((bar.x.p - EDGE).abs() < 1.0, "snapped to the left edge: {}", bar.x.p);
    assert!(bar.take_spot_changed());
    // The spot survives a restart.
    let saved = bar.saved_spot();
    let mut again = Bar::new(1.0, AREA);
    again.restore_spot(&saved);
    assert_eq!(again.anchor, bar.anchor);
    // By voice: bottom right, then a little left, then back to the dock.
    bar.apply(BarCommand::Spot { top: false, col: Col::Right });
    run(&mut bar, 1.5, QUIET, false, &m);
    assert!((bar.x.p + bar.w.p - (AREA.r - EDGE)).abs() < 1.0);
    assert!((bar.y.p + bar.h.p - (AREA.b - EDGE)).abs() < 1.0);
    let before = bar.x.p;
    bar.apply(BarCommand::Nudge { dx: -1, dy: 0 });
    run(&mut bar, 1.5, QUIET, false, &m);
    assert!(bar.x.p < before - bar.w.p, "moved one bar-width left");
    bar.apply(BarCommand::Spot { top: true, col: Col::Middle });
    assert_eq!(bar.anchor, bar.dock());
    // Never off screen, wherever it's asked to go.
    for _ in 0..10 {
        bar.apply(BarCommand::Nudge { dx: 1, dy: 1 });
        run(&mut bar, 0.5, QUIET, false, &m);
        assert!(bar.x.p >= -1.0 && bar.x.p + bar.w.p <= AREA.r + 1.0);
        assert!(bar.y.p >= -1.0 && bar.y.p + bar.h.p <= AREA.b + 1.0);
    }
}

#[test]
fn long_replies_wrap_and_fit() {
    let mut bar = Bar::new(1.0, AREA);
    let long = "I've prepared 16 paid orders from the December 14 export for the tracker's Orders table, with names and dates cleaned up and the order number in Notes. ".repeat(12);
    run(&mut bar, 2.0, QUIET, false, &shown(1, &long, true, Tone::Normal));
    let b = &bar.content.as_ref().unwrap().block;
    assert!(b.h as f32 > LINE * 5.0, "wrapped onto many lines");
    assert!(bar.y.p + bar.h.p <= AREA.b, "fits on screen");
    let (mw, mh) = Bar::max_frame(1.0, AREA);
    let (_, _, fw, fh) = bar.frame_rect().unwrap();
    assert!(fw as usize <= mw && fh as usize <= mh, "the window fits its buffer");
}

#[test]
fn the_terms_notice_waits_and_its_links_work() {
    let mut bar = Bar::new(1.0, AREA);
    let notice = Shown {
        id: 1,
        text: crate::agreement::question(),
        message: true,
        tone: Tone::Normal,
        links: crate::agreement::LINKS,
        pinned: true,
        ..Default::default()
    };
    run(&mut bar, 8.0, QUIET, false, &notice);
    save(&bar, "terms-notice");
    let c = bar.content.as_ref().expect("the notice shows");
    assert!(c.pinned && c.until.is_infinite());
    // At rest it has no deadline to wake for (an infinite one crashed the bar's thread).
    assert_eq!(bar.next_deadline(), None);
    // A small screen, not a wall of text.
    assert!(c.block.h as f32 <= LINE * 4.0, "the question should stay short");
    // All four links are marked: "Terms of Use", "Privacy Policy", "Projord's Terms of Use" and
    // "Projord's Privacy Policy".
    let marked = c.block.link.iter().filter(|&&l| l > 0).count();
    assert_eq!(marked, 3 + 2 + 4 + 3, "each link marked where it's named");
    // Still up a minute later, and while you answer.
    run(&mut bar, 60.0, QUIET, false, &notice);
    run(&mut bar, 1.0, TALK, false, &notice);
    assert!(bar.content.as_ref().is_some_and(|c| c.pinned), "the notice went while answering");
    // Clicking a link's word gives its address; clicking plain words gives none.
    let b = &bar.content.as_ref().unwrap().block;
    let mut found = None;
    'find: for y in 0..b.h {
        for x in 0..b.w {
            let n = b.word[y * b.w + x];
            if n > 0 && b.link[n as usize - 1] == 1 {
                found = Some((x, y));
                break 'find;
            }
        }
    }
    let (x, y) = found.expect("a pixel of the Terms of Use link");
    let (sx, sy) = (bar.x.p + CONTENT_X + x as f32, bar.y.p + PAD + y as f32);
    assert_eq!(bar.link_at(sx, sy), Some(crate::config::TERMS_URL));
    assert_eq!(bar.link_at(bar.x.p + CONTENT_X + 2.0, bar.y.p + PAD + 10.0), None, "\"Before\" isn't a link");
    // Confirmed: green.
    let done = shown(2, &crate::agreement::confirmed_line(), true, Tone::Success);
    run(&mut bar, 2.0, QUIET, false, &done);
    save(&bar, "terms-confirmed");
    assert!(bar.colors[1][1] > bar.colors[1][0] && bar.colors[1][1] > bar.colors[1][2], "the orb turned green");
}

#[test]
fn frosted_background_follows_whats_behind() {
    let mut bar = Bar::new(1.0, AREA);
    run(&mut bar, 2.0, QUIET, false, &shown(1, "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.", true, Tone::Normal));
    let (gx, gy, gw, gh) = bar.backdrop_region().unwrap();
    let (gw, gh) = (gw as usize, gh as usize);
    // Bright stripes behind the bar, as a busy page might be.
    let mut pic = vec![0u8; gw * gh * 4];
    for y in 0..gh {
        for x in 0..gw {
            let o = (y * gw + x) * 4;
            let band = (x / 40) % 3;
            pic[o..o + 4].copy_from_slice(&[[255, 120, 40, 255], [60, 220, 120, 255], [240, 240, 240, 255]][band]);
        }
    }
    assert!(bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh), "a first picture redraws");
    assert!(!bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh), "the same picture again doesn't");
    // Cost, for the speed rule: reading in a picture, and drawing the whole bar over it.
    let t0 = std::time::Instant::now();
    for _ in 0..20 {
        bar.set_backdrop(&pic, gw * 4, gx, gy, gw, gh);
    }
    let (_, _, fw, fh) = bar.frame_rect().unwrap();
    let mut buf = vec![0u8; fw as usize * fh as usize * 4];
    let t1 = std::time::Instant::now();
    for _ in 0..20 {
        buf.fill(0);
        let (fx, fy, _, _) = bar.frame_rect().unwrap();
        bar.render(&mut buf, fw as usize, fh as usize, fx as f32, fy as f32);
    }
    println!(
        "blur {gw}x{gh}: {:.2} ms; draw {fw}x{fh}: {:.2} ms",
        (t1 - t0).as_secs_f64() * 50.0,
        t1.elapsed().as_secs_f64() * 50.0
    );
    save(&bar, "frosted");
    // Smooth, not stripes: neighbouring blurred colours differ only a little.
    let bd = bar.backdrop.as_ref().unwrap();
    let (cx, cy) = (bar.x.p + bar.w.p / 2.0, bar.y.p + bar.h.p / 2.0);
    let (a, b) = (bd.at(cx, cy), bd.at(cx + 6.0, cy));
    assert!((0..3).all(|k| (a[k] - b[k]).abs() < 40.0), "blurred: {a:?} vs {b:?}");
    // Hidden: the picture is dropped.
    bar.apply(BarCommand::Clear);
    run(&mut bar, 4.0, QUIET, false, &shown(2, "", true, Tone::Normal));
    assert!(bar.backdrop.is_none());
}

#[test]
fn a_code_is_drawn_in_its_box() {
    let marked = format!("The code is {}.", code("WDJB-MJHT"));
    let plain_block = layout(&[("The code is WDJB-MJHT.", false, 3)], 18.0, 26.0, 900.0, &[]);
    let boxed = layout(&[(marked.as_str(), false, 3)], 18.0, 26.0, 900.0, &[]);
    // Wider for its box and cells, the same words, and the box itself drawn.
    assert!(boxed.w > plain_block.w + 10, "{} vs {}", boxed.w, plain_block.w);
    assert_eq!(boxed.words, plain_block.words);
    let lit = |b: &TextBlock| b.alpha.iter().filter(|a| **a > 0).count();
    assert!(lit(&boxed) > lit(&plain_block));
    assert_eq!(plain(&marked), "The code is WDJB-MJHT.");
    // A big code wider than the words above it: its outline is whole, not cut at the left.
    let alone = code("WDJB-MJHT");
    let b = layout(&[("Hi.", false, 3), (alone.as_str(), false, 3)], 18.0, 26.0, 900.0, &[]);
    let column = |x: usize| (0..b.h).map(|y| b.alpha[y * b.w + x]).max().unwrap_or(0);
    assert_eq!(column(0), 0, "outline cut at the left edge");
    assert!((1..4).any(|x| column(x) > 100), "outline missing at the left");
    if let Ok(path) = std::env::var("PANORAM_CODE_PNG") {
        let (shown, _) = crate::connect::sign_in_page_line("WDJB-MJHT");
        let lines: Vec<(&str, bool, usize)> = shown.lines().map(|l| (l, false, 6)).collect();
        let b = layout(&lines, 2.0 * 15.0, 2.0 * 22.0, 2.0 * 330.0, &[]);
        let img = image::GrayImage::from_fn(b.w as u32, b.h as u32, |x, y| image::Luma([255 - b.alpha[y as usize * b.w + x as usize]]));
        img.save(path).unwrap();
    }
}

#[test]
fn wrapped_lines_are_balanced() {
    let mut bar = Bar::new(1.0, AREA);
    let hello = "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.";
    run(&mut bar, 2.0, QUIET, false, &shown(1, hello, true, Tone::Normal));
    save(&bar, "balanced");
    let b = &bar.content.as_ref().unwrap().block;
    assert_eq!(b.h as f32, LINE * 2.0, "still two rows");
    // Filled greedily the first row is nearly the full width and "asking." sits alone; balanced,
    // the text is only a little over half as wide.
    assert!((b.w as f32) < MAX_TEXT_W * 0.7, "rows should be about even: {} of {}", b.w, MAX_TEXT_W);
    // One line that fits stays as it is.
    let short = layout(&[("Chrome is open.", false, 3)], TEXT_PX, LINE, MAX_TEXT_W, &[]);
    assert_eq!(short.h as f32, LINE);
}

#[test]
fn reduce_motion_fades_instead() {
    let mut bar = Bar::new(1.0, AREA);
    bar.reduce = true;
    bar.step(DT, TALK, false, &Shown::default());
    assert_eq!(bar.scale(), 1.0, "no growing in");
    assert!(bar.fade < 0.5, "fades in instead");
    run(&mut bar, 1.0, QUIET, false, &shown(1, "Hello there, all at once", true, Tone::Normal));
    let c = bar.content.as_ref().unwrap();
    assert!(!c.reveal, "words show at once");
}

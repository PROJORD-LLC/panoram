//! The bar's state: where it is, what it shows, how it moves and when it opens and closes.

use super::*;

impl Bar {
    pub fn new(dpi: f32, area: Area) -> Bar {
        let circle = CIRCLE * dpi;
        let mut bar = Bar {
            dpi,
            t: 0.0,
            area,
            anchor: Anchor { grow: Grow::Both, top: true, ax: 0.0, ay: 0.0 },
            x: Spring::default(),
            y: Spring::default(),
            w: Spring::at(circle),
            h: Spring::at(circle),
            target: (0.0, 0.0, circle, circle),
            shown: false,
            closing: false,
            leaving: false,
            grow_in: 1.0,
            shrink: 0.0,
            fade: 1.0,
            open_at: 0.0,
            voice_until: -1.0,
            level: 0.0,
            pitch: 0.4,
            voice_on: false,
            talk_from: None,
            busy: false,
            seen: 0,
            zoom: Spring::at(1.0),
            intro_until: None,
            intro_first: false,
            hole: 1.0,
            orb: crate::orb::Orb::default(),
            sources: crate::icons::Row::default(),
            lane_icons: crate::icons::Column::default(),
            media: crate::bar_media::Media::default(),
            media_top: Spring::at(0.0),
            media_goal: 0.0,
            last: std::sync::Mutex::new(None),
            content: None,
            next: std::collections::VecDeque::new(),
            voice_live: None,
            held: None,
            clicked_link: None,
            backdrop: None,
            steps: Vec::new(),
            listening: layout(&[("Listening", false, 1)], TEXT_PX * dpi, LINE * dpi, MAX_TEXT_W * dpi, &[]),
            colors: tone("pro"),
            drag: None,
            hovered: false,
            placed_at: None,
            uncovered: None,
            reduce: false,
            spot_changed: false,
        };
        bar.anchor = bar.dock();
        bar
    }

    pub(super) fn dock(&self) -> Anchor {
        Anchor { grow: Grow::Both, top: true, ax: (self.area.l + self.area.r) / 2.0, ay: self.area.t + EDGE * self.dpi }
    }

    /// The screen's work area changed (taskbar moved, resolution changed).
    pub fn set_area(&mut self, area: Area) {
        let (old, docked) = (self.area, self.anchor == self.dock());
        self.area = area;
        if docked {
            self.anchor = self.dock();
        } else {
            // Keep the same place relative to the screen.
            let fx = (self.anchor.ax - old.l) / (old.r - old.l).max(1.0);
            let fy = (self.anchor.ay - old.t) / (old.b - old.t).max(1.0);
            self.anchor.ax = area.l + fx * (area.r - area.l);
            self.anchor.ay = area.t + fy * (area.b - area.t);
        }
    }

    fn max_text_w(&self) -> f32 {
        let room = self.area.r - self.area.l - (2.0 * EDGE + CONTENT_X + PAD) * self.dpi;
        (MAX_TEXT_W * self.dpi).min(room).max(MIN_TEXT_W * self.dpi)
    }

    fn max_lines(&self) -> usize {
        (((self.area.b - self.area.t) * 0.6 / self.dpi - PAD * 2.0) / LINE).floor().max(1.0) as usize
    }

    /// The whole bar's scale: the circle growing in and shrinking away.
    pub(super) fn scale(&self) -> f32 {
        ease_out(self.grow_in) * (1.0 - self.shrink.powi(3)) * self.zoom.p
    }

    /// Opens big in the middle of the screen, then after `hold` seconds springs to its spot. The
    /// very first start (`first`) opens with the orb alone; its dark circle grows in on the way.
    pub fn intro(&mut self, hold: f32, first: bool) {
        self.intro_until = Some(self.t + hold);
        self.intro_first = first;
        self.open();
        if self.reduce {
            return;
        }
        if first {
            self.hole = 0.0;
        }
        let circle = CIRCLE * self.dpi;
        let a = self.area;
        self.x = Spring::at((a.l + a.r) / 2.0 - circle / 2.0);
        self.y = Spring::at((a.t + a.b) / 2.0 - circle / 2.0);
        self.zoom = Spring::at(INTRO_ZOOM);
    }

    #[cfg(test)]
    pub fn time(&self) -> f32 {
        self.t
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Whether the point (screen pixels) is on the bar.
    pub fn hit(&self, px: f32, py: f32) -> bool {
        self.shown
            && self.scale() > 0.5
            && !self.closing
            && px >= self.x.p
            && px <= self.x.p + self.w.p
            && py >= self.y.p
            && py <= self.y.p + self.h.p
    }

    /// Whether a click now would land on the bar (it's open, not closing).
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub fn clickable(&self) -> bool {
        self.shown && self.scale() > 0.5 && !self.closing
    }

    /// The bar's outline on screen (left, top, width, height), for windows that must say ahead
    /// of time where they take the mouse (Linux).
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    pub fn outline(&self) -> (f32, f32, f32, f32) {
        (self.x.p, self.y.p, self.w.p, self.h.p)
    }

    /// The pointer moved onto or off the bar. Nothing is taken down while it's over the bar, and
    /// moving off gives what's showing 2 more seconds.
    pub fn set_hover(&mut self, on: bool) {
        if self.hovered && !on {
            let t = self.t;
            if let Some(c) = self.content.as_mut() {
                c.until = c.until.max(t + 2.0);
            }
        }
        self.hovered = on;
    }

    /// The mouse button went down at (px, py). Returns whether it was on the bar.
    pub fn press(&mut self, px: f32, py: f32) -> bool {
        if !self.hit(px, py) {
            return false;
        }
        self.drag = Some(Drag { ox: px - self.x.p, oy: py - self.y.p, sx: px, sy: py, px, py, moved: false });
        true
    }

    pub fn drag_to(&mut self, px: f32, py: f32) {
        let dpi = self.dpi;
        if let Some(d) = self.drag.as_mut() {
            d.px = px;
            d.py = py;
            if (px - d.sx).hypot(py - d.sy) > 4.0 * dpi {
                d.moved = true;
            }
        }
    }

    /// The mouse button came up. Returns true for a click (no drag): open the chat, or the link
    /// clicked (see [`Bar::take_link`]).
    pub fn release(&mut self) -> bool {
        let Some(d) = self.drag.take() else { return false };
        if !d.moved {
            self.clicked_link = self.link_at(d.sx, d.sy);
            return true;
        }
        // Where the pointer let go, not where the bar has caught up to.
        let a = self.area;
        let x = (d.px - d.ox).clamp(a.l, (a.r - self.w.p).max(a.l));
        let y = (d.py - d.oy).clamp(a.t, (a.b - self.h.p).max(a.t));
        self.snap(x, y);
        self.placed_at = Some(self.t);
        false
    }

    /// The user moved the bar by voice.
    pub fn placed(&mut self) {
        self.placed_at = Some(self.t);
    }

    /// Off something that matters (screen pixels) when the bar covers it, unless the user has the
    /// bar in hand: holding or dragging it, the pointer on it (`pointer_over`), or put it there in
    /// the last [`PLACED_HOLD`] seconds. Not during the start's intro, nor while it moves or
    /// settles ([`Bar::may_move_itself`]). Only to a spot covering less than half as much of it,
    /// so it never goes back and forth between two spots. True when it moved.
    pub fn uncover(&mut self, avoid: [f32; 4], pointer_over: bool) -> bool {
        if !self.may_move_itself(pointer_over) {
            return false;
        }
        let cover = |a: [f32; 4], b: [f32; 4]| {
            (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.0)
        };
        let r = [self.x.p, self.y.p, self.x.p + self.w.p, self.y.p + self.h.p];
        if cover(r, avoid) <= 0.0 {
            return false;
        }
        // Moved off this before, and the user put it back: they want it there.
        if let (Some((at, last)), Some(placed)) = (self.uncovered, self.placed_at) {
            if placed > at && cover(last, avoid) > 0.0 {
                return false;
            }
        }
        let covers = cover(r, avoid);
        let Some((top, col)) = self.away_spot(Some(avoid), None, Some(covers)) else { return false };
        self.uncovered = Some((self.t, avoid));
        self.apply(BarCommand::Spot { top, col });
        let moved = true;
        // The spot the user chose stays the one saved.
        self.spot_changed = false;
        moved
    }

    /// The address of the link under a point on the screen, if any.
    pub fn link_at(&self, px: f32, py: f32) -> Option<&'static str> {
        let c = self.content.as_ref()?;
        let b = &c.block;
        let (mx, my) = (px - self.x.p - CONTENT_X * self.dpi, py - self.y.p - PAD * self.dpi);
        if mx < 0.0 || my < 0.0 || mx as usize >= b.w || my as usize >= b.h {
            return None;
        }
        // Anywhere in the word's row, not just on a letter: look along the row for the nearest
        // marked pixel within a few pixels.
        let (mx, my) = (mx as usize, my as usize);
        let reach = (4.0 * self.dpi) as usize;
        let word = (mx.saturating_sub(reach)..(mx + reach).min(b.w))
            .flat_map(|x| (my.saturating_sub(reach * 2)..(my + reach * 2).min(b.h)).map(move |y| (x, y)))
            .map(|(x, y)| b.word[y * b.w + x])
            .find(|&n| n > 0)?;
        let l = *b.link.get(word as usize - 1)?;
        if l == 0 {
            return None;
        }
        c.links.get(l as usize - 1).map(|(_, url)| *url)
    }

    /// The link the last click was on, once.
    pub fn take_link(&mut self) -> Option<&'static str> {
        self.clicked_link.take()
    }

    /// After a drop: dock near the top middle, or snap to a nearby edge, and grow toward the side
    /// with room.
    fn snap(&mut self, x: f32, y: f32) {
        let (a, dpi) = (self.area, self.dpi);
        let (w, h) = (self.w.p, self.h.p);
        let mid = (a.l + a.r) / 2.0;
        if (x + w / 2.0 - mid).abs() < 150.0 * dpi && y < a.t + 110.0 * dpi {
            self.anchor = self.dock();
            self.spot_changed = true;
            return;
        }
        let (g, near) = (EDGE * dpi, 70.0 * dpi);
        let mut x = x.clamp(a.l + g, (a.r - g - w).max(a.l + g));
        let mut y = y.clamp(a.t + g, (a.b - g - h).max(a.t + g));
        if x - a.l < near {
            x = a.l + g;
        }
        if a.r - (x + w) < near {
            x = a.r - g - w;
        }
        if y - a.t < near {
            y = a.t + g;
        }
        if a.b - (y + h) < near {
            y = a.b - g - h;
        }
        let left = x + w / 2.0 < mid;
        let top = y + h / 2.0 < (a.t + a.b) / 2.0;
        self.anchor = Anchor {
            grow: if left { Grow::Right } else { Grow::Left },
            top,
            ax: if left { x } else { x + w },
            ay: if top { y } else { y + h },
        };
        self.spot_changed = true;
    }

    /// A move or clear asked for by voice.
    pub fn apply(&mut self, cmd: BarCommand) {
        let (a, dpi) = (self.area, self.dpi);
        let g = EDGE * dpi;
        match cmd {
            BarCommand::Clear => {
                self.content = None;
                self.next.clear();
                self.held = None;
                self.steps.clear();
                self.media.set_widgets(None, self.dpi, 0.0);
                // The words go; a player that's still playing stays (its own "stop" ends it).
                if !crate::media::shown().is_some_and(|(n, _)| n.playing) {
                    crate::media::close();
                }
                self.voice_until = self.t;
                return;
            }
            BarCommand::Spot { top: true, col: Col::Middle } => self.anchor = self.dock(),
            BarCommand::Spot { top, col } => {
                let (grow, ax) = match col {
                    Col::Left => (Grow::Right, a.l + g),
                    Col::Middle => (Grow::Both, (a.l + a.r) / 2.0),
                    Col::Right => (Grow::Left, a.r - g),
                };
                self.anchor = Anchor { grow, top, ax, ay: if top { a.t + g } else { a.b - g } };
            }
            BarCommand::Center => {
                // Its top a little above the middle, so a message growing downward stays centered.
                let (_, h) = self.spot_size();
                self.anchor = Anchor { grow: Grow::Both, top: true, ax: (a.l + a.r) / 2.0, ay: ((a.t + a.b) / 2.0 - h / 2.0).max(a.t + g) };
            }
            BarCommand::Nudge { dx, dy } => self.nudge(dx, dy),
            BarCommand::Away { avoid, pointer } => {
                let avoid = avoid.map(|r| r.map(|v| v as f32));
                let pointer = pointer.map(|p| (p.0 as f32, p.1 as f32));
                if !self.away(avoid, pointer) {
                    self.apply(BarCommand::OutOfTheWay);
                }
            }
            BarCommand::OutOfTheWay => {
                // Toward the side with more room. (Finding what the bar covers comes later: plan E.)
                let (x, w) = (self.x.p, self.w.p);
                let dx = if x - a.l > a.r - (x + w) { -1 } else { 1 };
                self.nudge(dx, 0);
            }
        }
        self.spot_changed = true;
    }

    /// The bar's size as it will be with a message in it: at least a usual message's size.
    fn spot_size(&self) -> (f32, f32) {
        let (a, g, dpi) = (self.area, EDGE * self.dpi, self.dpi);
        (self.w.p.max(360.0 * dpi).min((a.r - a.l - 2.0 * g).max(1.0)), self.h.p.max(48.0 * dpi))
    }

    /// The six spots the bar can go to (top or bottom; left, middle or right), each with the
    /// place it takes on screen (left, top, right, bottom).
    pub fn spots(&self) -> Vec<(bool, Col, [f32; 4])> {
        let (a, g) = (self.area, EDGE * self.dpi);
        let (w, h) = self.spot_size();
        let mut out = Vec::with_capacity(6);
        for top in [true, false] {
            for col in [Col::Left, Col::Middle, Col::Right] {
                let x0 = match col {
                    Col::Left => a.l + g,
                    Col::Middle => (a.l + a.r) / 2.0 - w / 2.0,
                    Col::Right => a.r - g - w,
                };
                let y0 = if top { a.t + g } else { a.b - g - h };
                out.push((top, col, [x0, y0, x0 + w, y0 + h]));
            }
        }
        out
    }

    /// Whether the bar has come to rest: not moving to its spot, nor growing or shrinking.
    fn settled(&self) -> bool {
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        self.x.resting(tx, d) && self.y.resting(ty, d) && self.w.resting(tw, d) && self.h.resting(th, d) && self.media_top.resting(self.media_goal, d)
    }

    /// Whether the bar may move off something on its own now: the user doesn't have it in hand,
    /// it has come to rest (a bar still moving or changing size would judge a spot by where it is
    /// on the way), and it last moved on its own at least [`SETTLE`] seconds ago.
    fn may_move_itself(&self, pointer_over: bool) -> bool {
        !self.in_hand(pointer_over) && self.settled() && self.uncovered.is_none_or(|(at, _)| self.t - at >= SETTLE)
    }

    /// Whether the user has the bar in hand: holding or dragging it, the pointer on it, or just
    /// put it somewhere. It isn't moved on its own then, nor while it opens or closes.
    fn in_hand(&self, pointer_over: bool) -> bool {
        self.drag.is_some()
            || pointer_over
            || self.hovered
            || self.closing
            || !self.shown
            || self.intro_until.is_some()
            || self.placed_at.is_some_and(|t| self.t - t < PLACED_HOLD)
    }

    /// To a spot that covers less of what matters (uncover.rs read what's under each), unless the
    /// user has the bar in hand, or moved it back after it last moved on its own (for 2 minutes).
    pub fn uncover_to(&mut self, top: bool, col: Col, pointer_over: bool) -> bool {
        if !self.may_move_itself(pointer_over) {
            return false;
        }
        if let (Some((at, _)), Some(placed)) = (self.uncovered, self.placed_at) {
            if placed > at && self.t - placed < 120.0 {
                return false;
            }
        }
        self.uncovered = Some((self.t, [self.x.p, self.y.p, self.x.p + self.w.p, self.y.p + self.h.p]));
        self.apply(BarCommand::Spot { top, col });
        self.spot_changed = false;
        true
    }
    /// Out of the way: to the one of the six spots (top or bottom; left, middle or right) that
    /// covers least of the window in front, keeps clear of the pointer, and isn't where the bar is
    /// now. False when there's nothing to go by.
    fn away(&mut self, avoid: Option<[f32; 4]>, pointer: Option<(f32, f32)>) -> bool {
        let Some((top, col)) = self.away_spot(avoid, pointer, None) else { return false };
        self.apply(BarCommand::Spot { top, col });
        true
    }

    /// The spot [`Bar::away`] goes to. With `covers` (how much of `avoid` the bar covers now),
    /// only a spot covering less than half that: None when no spot is clearly better.
    fn away_spot(&self, avoid: Option<[f32; 4]>, pointer: Option<(f32, f32)>, covers: Option<f32>) -> Option<(bool, Col)> {
        if avoid.is_none() && pointer.is_none() {
            return None;
        }
        let (a, dpi) = (self.area, self.dpi);
        let (w, h) = self.spot_size();
        let now = (self.x.p + self.w.p / 2.0, self.y.p + self.h.p / 2.0);
        let diag = ((a.r - a.l).powi(2) + (a.b - a.t).powi(2)).sqrt().max(1.0);
        let mut best: Option<(f32, bool, Col)> = None;
        for (top, col, r) in self.spots() {
            {
                let mut cost = 0.0;
                if let Some(v) = avoid {
                    let ow = (r[2].min(v[2]) - r[0].max(v[0])).max(0.0);
                    let oh = (r[3].min(v[3]) - r[1].max(v[1])).max(0.0);
                    if covers.is_some_and(|here| 2.0 * ow * oh >= here) {
                        continue;
                    }
                    cost += 10.0 * ow * oh / (w * h);
                }
                if let Some(p) = pointer {
                    let m = 60.0 * dpi;
                    if p.0 >= r[0] - m && p.0 <= r[2] + m && p.1 >= r[1] - m && p.1 <= r[3] + m {
                        cost += 20.0;
                    }
                    let c = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    cost += 2.0 * (1.0 - ((c.0 - p.0).powi(2) + (c.1 - p.1).powi(2)).sqrt() / diag);
                }
                // Otherwise the nearest spot.
                if pointer.is_none() {
                    let c = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                    cost += ((c.0 - now.0).powi(2) + (c.1 - now.1).powi(2)).sqrt() / diag;
                }
                // A move: not where it is now.
                if ((r[0] + r[2]) / 2.0 - now.0).abs() < w / 2.0 && ((r[1] + r[3]) / 2.0 - now.1).abs() < h {
                    cost += 50.0;
                }
                if best.is_none_or(|b| cost < b.0) {
                    best = Some((cost, top, col));
                }
            }
        }
        best.map(|(_, top, col)| (top, col))
    }

    /// "A little" in a direction: one bar-width (or height) and a gap, kept on screen.
    fn nudge(&mut self, dx: i8, dy: i8) {
        let (a, g) = (self.area, EDGE * self.dpi);
        let (w, h) = (self.w.p, self.h.p);
        let x = (self.x.p + dx as f32 * (w + g)).clamp(a.l + g, (a.r - g - w).max(a.l + g));
        let y = (self.y.p + dy as f32 * (h + g)).clamp(a.t + g, (a.b - g - h).max(a.t + g));
        let mid = (a.l + a.r) / 2.0;
        let left = x + w / 2.0 < mid;
        let top = y + h / 2.0 < (a.t + a.b) / 2.0;
        self.anchor = Anchor {
            grow: if left { Grow::Right } else { Grow::Left },
            top,
            ax: if left { x } else { x + w },
            ay: if top { y } else { y + h },
        };
    }

    /// Whether the spot changed since the last call (to save it).
    pub fn take_spot_changed(&mut self) -> bool {
        std::mem::take(&mut self.spot_changed)
    }

    pub fn saved_spot(&self) -> String {
        let a = self.area;
        serde_json::to_string(&SavedSpot {
            grow: self.anchor.grow,
            top: self.anchor.top,
            fx: (self.anchor.ax - a.l) / (a.r - a.l).max(1.0),
            fy: (self.anchor.ay - a.t) / (a.b - a.t).max(1.0),
        })
        .unwrap_or_default()
    }

    pub fn restore_spot(&mut self, json: &str) {
        let Ok(s) = serde_json::from_str::<SavedSpot>(json) else { return };
        if !(0.0..=1.0).contains(&s.fx) || !(0.0..=1.0).contains(&s.fy) {
            return;
        }
        let a = self.area;
        self.anchor = Anchor { grow: s.grow, top: s.top, ax: a.l + s.fx * (a.r - a.l), ay: a.t + s.fy * (a.b - a.t) };
    }

    /// A new caption: a status line, a message, or a clear.
    fn take(&mut self, shown: &Shown) {
        let t = self.t;
        let dpi = self.dpi;
        let text = shown.text.trim();
        if text.is_empty() {
            if shown.message {
                // "Clear": everything goes.
                self.content = None;
                self.next.clear();
                self.held = None;
                self.steps.clear();
                self.media.set_widgets(None, dpi, 0.0);
            } else if self.content.as_ref().is_some_and(|c| c.under.is_some()) {
                // The status line under a message being said cleared.
                self.steps.clear();
                self.set_under(None);
            } else if self.content.as_ref().is_some_and(|c| c.kind == Kind::Steps) {
                // The status line cleared: a message it covered comes back if it's still in time.
                self.content = self.held.take().filter(|h| h.until > t);
                self.steps.clear();
            }
            return;
        }
        if shown.message {
            // With Pano's voice on, a message may be said: it comes up as it's heard, and until
            // then what's showing stays (spoken.rs). Without a voice it comes up now.
            if self.voice_live.unwrap_or_else(crate::voice::live) {
                // Queued, not replacing what waits: a reply waiting for its first sound stays
                // first, and a notice that isn't said (the usage left) comes after it.
                self.next.push_back(Next { shown: shown.clone(), at: t });
                if self.next.len() > NEXT_QUEUE {
                    self.next.pop_front();
                }
                self.resolve_next();
            } else {
                self.show_message(shown, None);
            }
        } else {
            // A message Pano is still saying stays: what's being done meanwhile goes on a line
            // under it, until it's been said.
            if self.content.as_ref().is_some_and(|c| c.voice.is_some()) {
                // Several tasks' lines (plan AA) share the one line under the message.
                let joined = shown.lines.join(" \u{b7} ");
                let text = if shown.lines.is_empty() { text } else { joined.as_str() };
                let text = text.trim_end_matches(['\u{2026}', '.']).trim_end();
                if self.steps.last().map(String::as_str) != Some(text) {
                    self.steps.push(text.to_string());
                }
                let extra = self.steps.len().saturating_sub(STEPS);
                self.steps.drain(..extra);
                self.set_under(Some(text.to_string()));
                return;
            }
            let max_w = self.max_text_w();
            match self.content.take() {
                Some(c) if c.kind == Kind::Message => {
                    // Only a question waiting for an answer comes back if the status clears. An old
                    // answer never does: new work has started, so it's out of date.
                    if (c.tone == Tone::Confirm || c.pinned) && c.until > t {
                        self.held = Some(c);
                    }
                    self.steps.clear();
                }
                Some(c) if self.busy => self.content = Some(c),
                _ => self.steps.clear(),
            }
            // Tasks side by side (plan AA): one line per running task, all bright, none dropped;
            // past the usual number of lines the text shrinks to fit.
            let lanes = !shown.lines.is_empty();
            if lanes {
                self.steps = shown.lines.clone();
            } else {
                // No trailing dots on what it's doing ("Thinking", not "Thinking…"): the orb shows it's busy.
                let text = text.trim_end_matches(['\u{2026}', '.']).trim_end();
                if self.steps.last().map(String::as_str) != Some(text) {
                    // The step before it is done: a bright spot runs round the orb once.
                    if !self.steps.is_empty() {
                        self.orb.step_done(t);
                    }
                    self.steps.push(text.to_string());
                }
                let extra = self.steps.len().saturating_sub(STEPS);
                self.steps.drain(..extra);
            }
            let n = self.steps.len();
            // A task's line is one row (cut with "…"), so its icon stands at its row.
            let lines: Vec<(&str, bool, usize)> =
                self.steps.iter().enumerate().map(|(i, s)| (s.as_str(), !lanes && i + 1 < n, if lanes { 1 } else { 2 })).collect();
            let fit = lane_scale(n);
            let line_icons: Vec<String> = if lanes { shown.line_icons.clone() } else { Vec::new() };
            self.lane_icons.set(&line_icons, fit);
            let max_w = max_w - self.lane_icons.width(dpi);
            let block = layout(&lines, TEXT_PX * fit * dpi, LINE * fit * dpi, max_w, &[]);
            self.content = Some(Content {
                word_at: vec![t; block.words],
                block,
                kind: Kind::Steps,
                tone: shown.tone,
                revealed_at: t,
                reveal: false,
                until: t + STATUS_HOLD,
                links: &[],
                pinned: false,
                sources: Vec::new(),
                line_icons,
                fit,
                text: String::new(),
                voice: None,
                under: None,
            });
        }
    }

    /// A message comes up: at once, or (`voice`: its caption id) word by word as Pano says it.
    fn show_message(&mut self, shown: &Shown, voice: Option<u64>) {
        let (t, dpi) = (self.t, self.dpi);
        let text = shown.text.trim().to_string();
        let max_w = self.max_text_w();
        let block = self.lay_message(&text, None, shown.links);
        // Widgets offered for this message come up with it (widgets/list.rs, wallet_card.rs). The
        // list's panel spans the bubble: the words' room plus the orb's column, less the padding
        // on its left. The widgets get the screen's height left under the words (at most 60%), so
        // the bubble stays on the screen.
        let (top, _) = crate::bar_media::media_top(Some(block.h as f32), dpi);
        self.media.room_h = ((self.area.b - self.area.t) - (2.0 * EDGE + PAD) * dpi - top).max(crate::bar_style::PIC * dpi);
        self.media.set_widgets(crate::widgets::list::take(), dpi, max_w + (CONTENT_X - PAD) * dpi);
        let mut c = Content {
            word_at: vec![f32::INFINITY; block.words],
            block,
            kind: Kind::Message,
            tone: shown.tone,
            revealed_at: t,
            reveal: !self.reduce,
            until: f32::INFINITY,
            links: shown.links,
            pinned: shown.pinned,
            sources: shown.sources.clone(),
            line_icons: Vec::new(),
            fit: 1.0,
            text,
            voice,
            under: None,
        };
        if voice.is_none() {
            c.show_upto(usize::MAX, t);
            c.reading_time(t);
        }
        self.content = Some(c);
        if shown.tone == Tone::Success {
            self.orb.pop(t);
        }
        self.held = None;
        self.steps.clear();
        if voice.is_some() {
            self.follow_voice();
        }
    }

    /// A message's lines (one entry per line, so bullet points and paragraphs keep their own
    /// lines), and a dimmed status line under them.
    fn lay_message(&self, text: &str, under: Option<&str>, links: Links) -> TextBlock {
        let dpi = self.dpi;
        let max_lines = self.max_lines();
        let mut lines: Vec<(&str, bool, usize)> =
            text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| (l, false, max_lines)).collect();
        if let Some(u) = under {
            lines.push((u, true, 2));
        }
        layout(&lines, TEXT_PX * dpi, LINE * dpi, self.max_text_w(), links)
    }

    /// Lays out the message showing again, with its words as `text` (cut short) and `under` as
    /// the status line under it. Words already showing stay as they are.
    fn relay(&mut self, text: Option<String>, under: Option<Option<String>>) {
        let t = self.t;
        let Some(mut c) = self.content.take() else { return };
        if let Some(text) = text {
            c.text = text;
        }
        if let Some(u) = under {
            c.under = u;
        }
        let block = self.lay_message(&c.text, c.under.as_deref(), c.links);
        let old_msg = c.message_words();
        let under_words = c.under.as_deref().map_or(0, |u| u.split_whitespace().count());
        let msg = block.words.saturating_sub(under_words);
        let mut word_at = vec![f32::INFINITY; block.words];
        for i in 0..msg.min(old_msg) {
            word_at[i] = c.word_at[i];
        }
        for at in word_at.iter_mut().skip(msg) {
            *at = t;
        }
        c.block = block;
        c.word_at = word_at;
        self.content = Some(c);
    }

    /// The status line under a message being said: changed, or gone (None).
    fn set_under(&mut self, under: Option<String>) {
        if self.content.as_ref().is_some_and(|c| c.under != under) {
            self.relay(None, Some(under));
        }
    }

    /// The first message waiting to come up: up now if Pano is saying it, or if it isn't to be
    /// said and nothing being said is in its way. Those behind it wait their turn.
    fn resolve_next(&mut self) {
        let t = self.t;
        // A later message the voice is already saying: what was queued before it is past.
        if let Some(i) = self.next.iter().rposition(|n| matches!(crate::spoken::show(n.shown.id, &n.shown.text), crate::spoken::Show::Words { .. })) {
            self.next.drain(..i);
        }
        loop {
            let Some(n) = self.next.front() else { return };
        let (id, waited) = (n.shown.id, t - n.at);
        let saying = self.content.as_ref().is_some_and(|c| c.voice.is_some());
        let urgent = n.shown.pinned || n.shown.tone == Tone::Confirm;
        let go = match crate::spoken::show(id, &n.shown.text) {
            // Not linked to the voice once it had time to be: up as soon as nothing being said is
            // in its way (a question waiting for an answer doesn't wait).
            crate::spoken::Show::Unlinked => (waited > LINK_WAIT && (!saying || urgent)).then_some(None),
            crate::spoken::Show::Wait { taken_for } => taken_for.is_some_and(|w| w > VOICE_WAIT).then_some(Some(id)),
            crate::spoken::Show::Words { .. } => Some(Some(id)),
            crate::spoken::Show::Drop => {
                    self.next.pop_front();
                    continue;
            }
        };
        let go = go.or((waited > NEXT_MAX).then_some(None));
        if let Some(voice) = go {
                if let Some(n) = self.next.pop_front() {
                self.show_message(&n.shown, voice);
            }
        }
            return;
        }
    }

    /// A message linked to Pano's voice shows as far as it's been heard; cut short where the
    /// voice was cut; and once it's been said, its reading time starts and a status line under
    /// it takes over.
    fn follow_voice(&mut self) {
        let t = self.t;
        let Some(c) = self.content.as_mut() else { return };
        let Some(id) = c.voice else { return };
        match crate::spoken::show(id, &c.text) {
            crate::spoken::Show::Wait { taken_for } => {
                // A slow voice: the words show, and are still cut where it's cut.
                if taken_for.is_some_and(|w| w > VOICE_WAIT) {
                    c.show_upto(usize::MAX, t);
                }
                return;
            }
            crate::spoken::Show::Drop => {
                self.content = None;
                if self.busy {
                    self.steps_up();
                }
                return;
            }
            crate::spoken::Show::Unlinked => c.show_upto(usize::MAX, t),
            crate::spoken::Show::Words { upto, done: false, .. } => {
                c.show_upto(upto, t);
                return;
            }
            crate::spoken::Show::Words { upto, cut, .. } => {
                if cut {
                    let short = crate::spoken::first_words(&c.text, upto);
                    self.relay(Some(short), None);
                }
                if let Some(c) = self.content.as_mut() {
                    c.show_upto(usize::MAX, t);
                }
            }
        }
        let Some(c) = self.content.as_mut() else { return };
        c.voice = None;
        c.reading_time(t);
        // Said: what Panoram is still doing takes over from it; a step that's over goes.
        if c.under.is_some() {
            if self.busy {
                self.steps_up();
            } else {
                self.steps.clear();
                self.set_under(None);
            }
        }
    }

    /// The steps Panoram is working through come up, if there are any.
    fn steps_up(&mut self) {
        let Some(last) = self.steps.pop() else { return };
        let shown = Shown { text: last, ..Default::default() };
        self.content = None;
        self.take(&shown);
    }

    /// What's left of today's Projord usage, or None when it isn't counted (projord.rs).
    pub fn set_usage(&mut self, left: Option<f32>) {
        self.orb.set_usage(left);
    }

    /// What the rest of Panoram reports for the orb (orb.rs): downloads, searching, Pano's
    /// voice, retries, "didn't catch that", no internet.
    pub fn set_signals(&mut self, s: crate::orb::Signals) {
        self.orb.set_signals(s, self.t, self.shown);
    }

    /// The orb's colours: the words' tone, or orange for a retry or no internet.
    fn want_colours(&self) -> [[f32; 3]; 3] {
        match self.content.as_ref().map_or(Tone::Normal, |c| c.tone) {
            Tone::Normal if self.orb.wants_orange(self.t) => tone("warning"),
            Tone::Normal => tone("pro"),
            Tone::Warning => tone("warning"),
            Tone::Confirm => tone("stop"),
            Tone::Success => tone("plus"),
        }
    }

    /// Advances one frame. `latest`: the newest caption. `busy`: Panoram is transcribing, deciding
    /// or acting.
    pub fn step(&mut self, dt: f32, voice: Reading, busy: bool, latest: &Shown) {
        self.t += dt;
        let t = self.t;
        let dpi = self.dpi;
        self.busy = busy;
        // Speaking again doesn't take the last answer down: it stays until what's said replaces
        // it ("Thinking"), so the bubble changes straight from one to the other instead of
        // shrinking to the orb and growing again, and a noise never takes it away (Dec 21, 2026).
        // A voice that lasts (TALK_FOR) does let go of a question held behind a status line.
        const TALK_FOR: f32 = 0.6;
        let started = match (voice.active, self.talk_from) {
            (false, _) => {
                self.talk_from = None;
                false
            }
            (true, None) => {
                self.talk_from = Some((t, false));
                false
            }
            (true, Some((from, done))) => !done && t - from >= TALK_FOR,
        };
        if started {
            self.talk_from = self.talk_from.map(|(from, _)| (from, true));
            if self.held.as_ref().is_some_and(|h| h.tone != Tone::Confirm && !h.pinned) {
                self.held = None;
            }
        }
        self.voice_on = voice.active;
        if voice.active {
            self.voice_until = t + 0.35;
        }
        if latest.id != self.seen {
            self.seen = latest.id;
            self.take(latest);
        }
        // What Pano says and what shows stay together (spoken.rs): a message waiting comes up
        // as it's heard, and the one showing follows the voice.
        self.resolve_next();
        self.follow_voice();
        // A message stays up while Pano is still saying it, and a moment after (Dec 21, 2026: a long
        // spoken reply outlasted its reading time and the bubble closed mid-sentence).
        if crate::voice::speaking_now() {
            if let Some(c) = self.content.as_mut().filter(|c| c.kind == Kind::Message && c.until.is_finite()) {
                c.until = c.until.max(t + AFTER_SPEAKING);
            }
        }
        // Take down what has had its time.
        let expired = self.content.as_ref().is_some_and(|c| {
            !self.hovered && t > c.until && !(c.kind == Kind::Steps && busy)
        });
        if expired {
            self.content = None;
            self.steps.clear();
        }
        if self.held.as_ref().is_some_and(|h| h.until <= t) {
            self.held = None;
        }
        // Widgets that leave with their message go; the player and a checkout stay until they're done.
        if self.media.has_message_widgets() && !self.content.as_ref().is_some_and(|c| c.kind == Kind::Message) {
            self.media.set_widgets(None, dpi, 0.0);
        }
        self.media.reduce = self.reduce;
        let max_w = self.max_text_w();
        self.media.sync(dpi, max_w + (CONTENT_X - PAD) * dpi);

        // Open while in use; close once nothing holds it.
        // A retry or no internet: the words say so too, while working.
        if self.shown && self.orb.take_retried() {
            self.say_status("Trying again");
        }
        if self.shown && self.orb.take_went_offline() {
            self.say_status("No internet connection");
        }
        let in_use = t < self.voice_until
            || busy
            || self.content.is_some()
            || !self.next.is_empty()
            || self.hovered
            || self.drag.is_some()
            || self.intro_until.is_some()
            || self.orb.holds_open()
            || self.media.holds();
        // Quitting: nothing holds it open any more.
        let in_use = in_use && !self.leaving;
        if in_use && (!self.shown || self.closing) {
            self.open();
        } else if !in_use && self.shown && !self.closing {
            self.closing = true;
        }
        if !self.shown {
            return;
        }

        // Voice level and pitch, smoothed; a slow breath while working.
        let lvl = if voice.active { voice.level } else { 0.0 };
        let k = if lvl > self.level { 22.0 } else { 7.0 };
        self.level += (lvl - self.level) * (1.0 - (-k * dt).exp());
        self.pitch += (voice.pitch - self.pitch) * (1.0 - (-5.0 * dt).exp());

        // Size: the circle while opening or closing, else what's shown.
        let circle = CIRCLE * dpi;
        let keys: Vec<String> = self.content.as_ref().map(|c| c.sources.clone()).unwrap_or_default();
        self.sources.set(&keys);
        self.sources.step(dt, self.reduce, dpi);
        let (line_icons, fit) = self.content.as_ref().map(|c| (c.line_icons.clone(), c.fit)).unwrap_or_default();
        self.lane_icons.set(&line_icons, fit);
        self.lane_icons.step(dpi);
        let icons_w = self.sources.width(dpi) + self.lane_icons.width(dpi);
        let block = self.block();
        let ready = !self.closing && t >= self.open_at && self.intro_until.is_none();
        // During Panoram's start, only the circle: text in the big bar would look broken, so
        // anything to say waits until it has settled at its usual size. Otherwise the orb, the
        // words and each widget get their own room (bar_media.rs `place`).
        let place = if ready { crate::bar_media::place(block.map(|b| (b.w as f32, b.h as f32)), icons_w, &mut self.media, dpi) } else { None };
        let (tw, th) = place.map_or((circle, circle), |p| (p.w, p.h));
        // The widgets' top eases to its place without bouncing as the words above change; a
        // widget just come is put straight there (the bubble grows round it). Never above the
        // orb's circle.
        match place.filter(|p| p.media_top > 0.0) {
            Some(p) if self.media_top.p > 0.0 => {
                self.media_goal = p.media_top;
                let (k, _) = if self.reduce { (600.0, 1.0) } else { (SPRING_K, SPRING_Z) };
                self.media_top.step(p.media_top, dt, k, 1.0);
                self.media_top.p = self.media_top.p.max(crate::bar_media::media_floor(dpi));
            }
            Some(p) => (self.media_top, self.media_goal) = (Spring::at(p.media_top), p.media_top),
            None if self.media.is_empty() => (self.media_top, self.media_goal) = (Spring::at(0.0), 0.0),
            None => {}
        }
        // Place: under the pointer while dragged, else from the spot.
        let (a, g) = (self.area, EDGE * dpi);
        let (tx, ty) = if let Some(d) = &self.drag {
            (
                (d.px - d.ox).clamp(a.l, (a.r - self.w.p).max(a.l)),
                (d.py - d.oy).clamp(a.t, (a.b - self.h.p).max(a.t)),
            )
        } else {
            let an = self.anchor;
            let x = match an.grow {
                Grow::Right => an.ax,
                Grow::Both => an.ax - tw / 2.0,
                Grow::Left => an.ax - tw,
            };
            // Growing and shrinking alike, from its anchored corner (owner, Dec 26, 2026): back to
            // the circle, it stays where it's anchored.
            let y = if an.top { an.ay } else { an.ay - th };
            (x.clamp(a.l + g, (a.r - g - tw).max(a.l + g)), y.clamp(a.t + g, (a.b - g - th).max(a.t + g)))
        };
        // Panoram's start: held in the middle as the circle, then off to its spot on the same
        // spring as every other move, shrinking to its usual size on it too.
        let holding = self.intro_until.is_some_and(|until| t < until);
        let (tx, ty, tw, th) = if holding {
            let circle = CIRCLE * dpi;
            ((a.l + a.r) / 2.0 - circle / 2.0, (a.t + a.b) / 2.0 - circle / 2.0, circle, circle)
        } else {
            (tx, ty, tw, th)
        };
        self.target = (tx, ty, tw, th);
        let (k, z) = if self.reduce { (600.0, 1.0) } else { (SPRING_K, SPRING_Z) };
        if self.intro_until.is_some() {
            self.zoom.step(if holding { INTRO_ZOOM } else { 1.0 }, dt, k, z);
            // The dark circle grows with the way travelled: the size and the place share one
            // spring, so it's full just as the bar first reaches its spot, eased as the spring is
            // (a gentle start, slowing in). It never shrinks back on the spring's small bounce.
            if !holding && self.hole < 1.0 {
                let way = ((INTRO_ZOOM - self.zoom.p) / (INTRO_ZOOM - 1.0)).clamp(0.0, 1.0);
                self.hole = self.hole.max(way);
            }
            if !holding && (self.zoom.p - 1.0).abs() < 0.005 && self.zoom.v.abs() < 0.05 && self.x.resting(tx, dpi) && self.y.resting(ty, dpi) {
                self.zoom = Spring::at(1.0);
                self.intro_until = None;
                self.hole = 1.0;
                if std::mem::take(&mut self.intro_first) {
                    first_intro_finished();
                }
            }
        }
        // Closing, position and size share the no-bounce spring, so it shrinks evenly into its middle.
        let (mk, mz) = if self.drag.is_some() { (DRAG_K, DRAG_Z) } else if self.closing { (k, 1.0) } else { (k, z) };
        self.x.step(tx, dt, mk, mz);
        self.y.step(ty, dt, mk, mz);
        self.orb.step(dt, t, self.reduce);
        // Closing eases into the circle without bouncing, and the bar is never smaller than it.
        let sz = if self.closing { 1.0 } else { z };
        self.w.step(tw, dt, k, sz);
        self.h.step(th, dt, k, sz);
        for s in [&mut self.w, &mut self.h] {
            if s.p < circle {
                s.p = circle;
                s.v = s.v.max(0.0);
            }
        }

        if self.grow_in < 1.0 {
            self.grow_in = (self.grow_in + dt / POP).min(1.0);
        }
        if self.reduce && !self.closing && self.fade < 1.0 {
            self.fade = (self.fade + dt / 0.15).min(1.0);
        }
        // Back to the circle: it shrinks away (a fade with reduce motion), then the bar is gone.
        if self.closing && self.w.p < circle + CLOSED_WITHIN * dpi && self.h.p < circle + CLOSED_WITHIN * dpi {
            if self.reduce {
                self.fade -= dt / 0.15;
            } else {
                self.shrink += dt / POP;
            }
            if self.fade <= 0.0 || self.shrink >= 1.0 {
                self.shown = false;
                self.closing = false;
                self.backdrop = None;
                self.content = None;
                self.held = None;
                self.steps.clear();
            }
        }

        let want = self.want_colours();
        let e = 1.0 - (-8.0 * dt).exp();
        for (c, w) in self.colors.iter_mut().zip(want) {
            for (v, wv) in c.iter_mut().zip(w) {
                *v += (wv - *v) * e;
            }
        }
    }

    /// A status line from the bar itself (a retry, no internet), as a warning.
    fn say_status(&mut self, text: &str) {
        let shown = Shown { text: text.into(), tone: Tone::Warning, ..Default::default() };
        self.take(&shown);
    }

    /// From hidden: the circle grows in, then widens. While closing: open again from where it is.
    fn open(&mut self) {
        let t = self.t;
        if self.shown {
            // Reopen during the close.
            if self.shrink > 0.0 {
                let s = 1.0 - self.shrink.powi(3);
                self.grow_in = 1.0 - (1.0 - s).cbrt();
                self.shrink = 0.0;
            }
            self.closing = false;
            self.fade = self.fade.max(0.0);
            self.open_at = t;
            return;
        }
        let circle = CIRCLE * self.dpi;
        self.shown = true;
        self.closing = false;
        self.shrink = 0.0;
        self.hole = 1.0;
        self.w = Spring::at(circle);
        self.h = Spring::at(circle);
        let (a, g) = (self.area, EDGE * self.dpi);
        let an = self.anchor;
        let x = match an.grow {
            Grow::Right => an.ax,
            Grow::Both => an.ax - circle / 2.0,
            Grow::Left => an.ax - circle,
        };
        let y = if an.top { an.ay } else { an.ay - circle };
        self.x = Spring::at(x.clamp(a.l + g, a.r - g - circle));
        self.y = Spring::at(y.clamp(a.t + g, a.b - g - circle));
        if self.reduce {
            self.grow_in = 1.0;
            self.fade = 0.0;
            self.open_at = t;
        } else {
            self.grow_in = 0.0;
            self.fade = 1.0;
            self.open_at = t + POP + 0.04;
        }
    }

    /// The text to show: what Pano is doing or saying, else "Listening".
    pub(super) fn block(&self) -> Option<&TextBlock> {
        match &self.content {
            Some(c) => Some(&c.block),
            None if self.shown && !self.closing && self.media.is_empty() => Some(&self.listening),
            None => None,
        }
    }

    /// Whether the next frame would look different from this one, the payment card aside.
    pub(super) fn animating_besides_card(&self) -> bool {
        if !self.shown {
            return false;
        }
        let (tx, ty, tw, th) = self.target;
        let d = self.dpi;
        let moving = !(self.x.resting(tx, d) && self.y.resting(ty, d) && self.w.resting(tw, d) && self.h.resting(th, d) && self.media_top.resting(self.media_goal, d));
        let popping = self.grow_in < 1.0 || self.shrink > 0.0 || self.fade < 1.0 || self.closing;
        // Words still coming in, or to come in as Pano says them.
        let revealing = self.content.as_ref().is_some_and(|c| (c.reveal && self.t < c.revealed_at) || c.voice.is_some()) || !self.next.is_empty();
        let want = self.want_colours();
        let recolouring = self.colors.iter().zip(want).any(|(c, w)| c.iter().zip(w).any(|(a, b)| (a - b).abs() > 0.5));
        let waves = self.voice_on || self.level > 0.01;
        let orb = self.orb.animating(self.t, self.reduce) || self.sources.animating();
        let opening = self.t < self.open_at + 0.05 || self.intro_until.is_some();
        moving || popping || revealing || recolouring || waves || orb || self.busy || opening || self.drag.is_some() || self.media.animating_besides_card()
    }

    /// Whether the next frame would look different from this one.
    pub fn animating(&self) -> bool {
        self.shown && (self.animating_besides_card() || self.media.card_moving())
    }

    /// How long to wait for the next frame while animating: `frame`, or longer while only the
    /// payment card turns.
    pub fn frame_gap(&self, frame: std::time::Duration) -> std::time::Duration {
        if self.animating_besides_card() {
            frame
        } else {
            CARD_FRAME.max(frame)
        }
    }

    /// What everything but the payment card is drawn from, while nothing else moves: when it's
    /// the same as the last frame's, only the card's box needs drawing again.
    pub(super) fn still_key(&self, ox: f32, oy: f32, bw: usize, bh: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let nums = [ox, oy, self.x.p, self.y.p, self.w.p, self.h.p, self.scale(), self.fade, self.hole, self.dpi, self.media.fill_w];
        for n in nums.iter().chain(self.colors.iter().flatten()) {
            n.to_bits().hash(&mut h);
        }
        (bw, bh, self.hovered, self.backdrop.as_ref().map(|b| b.key), self.sources.len()).hash(&mut h);
        if let Some(c) = &self.content {
            (&c.text, &c.under, c.block.w, c.block.h, c.word_at.len()).hash(&mut h);
        }
        h.finish()
    }

    /// For pictures: the payment card as if it came `s` seconds ago (bar_media.rs).
    #[cfg(test)]
    pub(crate) fn card_age(&mut self, s: f32) {
        self.media.card_age(s);
    }

    /// For tests: forget the last frame, so the next is drawn whole.
    #[cfg(test)]
    pub(crate) fn forget_last(&self) {
        *self.last.lock().unwrap() = None;
    }

    /// Where the media area starts on screen (under the words).
    pub(super) fn media_origin(&self) -> (f32, f32) {
        let dpi = self.dpi;
        (self.x.p + PAD * dpi, self.y.p + self.media_top.p.max(crate::bar_media::media_floor(dpi)))
    }

    /// The checkout's room on screen, once the bar has settled around it (None while it moves).
    pub fn checkout_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let (rx, ry, rw, rh) = self.media.checkout_room()?;
        let settled = self.shown && !self.closing && self.settled();
        if !settled {
            return None;
        }
        let (ox, oy) = self.media_origin();
        Some(((ox + rx).round() as i32, (oy + ry).round() as i32, rw.round() as i32, rh.round() as i32))
    }

    /// Seconds until something shown is due to be taken down (to wake for it while at rest).
    pub fn next_deadline(&self) -> Option<f32> {
        // A notice waiting for an answer has no deadline (its `until` is infinite).
        self.content.as_ref().map(|c| (c.until - self.t).max(0.0)).filter(|s| s.is_finite())
    }

    /// The window's rectangle on screen (left, top, width, height in pixels): the bar, its
    /// stretch and its glow. None while hidden.
    pub fn frame_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if !self.shown {
            return None;
        }
        let m = MARGIN * self.dpi;
        let sc = self.scale();
        let (cx, cy) = (self.x.p + self.w.p / 2.0, self.y.p + self.h.p / 2.0);
        let half_w = self.w.p / 2.0 * (1.0 + MAX_STRETCH) * sc + m;
        let half_h = self.h.p / 2.0 * (1.0 + MAX_STRETCH) * sc + m;
        let x0 = (cx - half_w).floor() as i32;
        let y0 = (cy - half_h).floor() as i32;
        Some((x0, y0, (cx + half_w).ceil() as i32 - x0, (cy + half_h).ceil() as i32 - y0))
    }

    /// The part of the screen to read for the frosted background: where the bar is and where it's
    /// going, with room around it. None while hidden.
    pub fn backdrop_region(&self) -> Option<(i32, i32, i32, i32)> {
        let (fx, fy, fw, fh) = self.frame_rect()?;
        let (tx, ty, tw, th) = self.target;
        let pad = BLUR_PAD * self.dpi;
        let l = (fx as f32).min(tx) - pad;
        let t = (fy as f32).min(ty) - pad;
        let r = ((fx + fw) as f32).max(tx + tw) + pad;
        let b = ((fy + fh) as f32).max(ty + th) + pad;
        Some((l.floor() as i32, t.floor() as i32, (r - l).ceil() as i32, (b - t).ceil() as i32))
    }

    /// The most the frosted background reads at once, for allocating its buffer once.
    pub fn max_backdrop(dpi: f32, area: Area) -> (usize, usize) {
        let (w, h) = Self::max_frame(dpi, area);
        let pad = (2.0 * BLUR_PAD * dpi).ceil() as usize + 2;
        (w + pad, h + pad)
    }

    /// A new picture of what's behind the bar. Returns whether it looks different (redraw).
    pub fn set_backdrop(&mut self, bgra: &[u8], stride: usize, x: i32, y: i32, w: usize, h: usize) -> bool {
        let b = Backdrop::new(bgra, stride, x, y, w, h);
        let changed = self.backdrop.as_ref().is_none_or(|o| o.key != b.key);
        self.backdrop = Some(b);
        changed
    }

    /// The largest window the bar can need, for allocating its buffer once.
    pub fn max_frame(dpi: f32, area: Area) -> (usize, usize) {
        let m = 2.0 * MARGIN * dpi;
        let w = ((CONTENT_X + PAD + MAX_TEXT_W + 4.0).max(CIRCLE * INTRO_ZOOM) * dpi * (1.0 + MAX_STRETCH) + m).ceil() as usize + 2;
        let h = ((area.b - area.t) * 0.6 + 2.0 * PAD * dpi + LINE * dpi + crate::bar_style::CHECKOUT_H * dpi) * (1.0 + MAX_STRETCH) + m;
        (w, h.ceil() as usize + 2)
    }
}

/// How much the status text shrinks to fit `n` tasks' lines (plan AA): the usual size up to the
/// usual number of lines, then smaller so every line fits in the same height.
pub(crate) fn lane_scale(n: usize) -> f32 {
    if n <= STEPS {
        1.0
    } else {
        STEPS as f32 / n as f32
    }
}

#[cfg(test)]
mod lane_tests {
    /// Past the usual number of lines, every task's line still shows: the text shrinks instead.
    #[test]
    fn many_task_lines_shrink_rather_than_drop() {
        assert_eq!(super::lane_scale(1), 1.0);
        assert_eq!(super::lane_scale(super::STEPS), 1.0);
        let six = super::lane_scale(super::STEPS * 2);
        assert!((six * (super::STEPS * 2) as f32 - super::STEPS as f32).abs() < 1e-4, "six lines fill three lines' height");
    }
}

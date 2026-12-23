//! Where the bar's widgets (widgets/, docs/WIDGETS.md) sit: under the words, a GAP apart, in
//! [`crate::widgets::ALL`]'s order. Kept apart from overlay.rs, which draws the bar, the orb and the
//! words; the bar asks this for its size and for each pixel in its area, and this asks each widget.
//!
//! - **Projord Wallet's card** (widgets/wallet_card.rs), centred in the bubble.
//! - **The list** (widgets/list.rs), in a panel spanning the bubble PAD from both its sides.
//! - **A flight** (widgets/flight.rs), in a panel too.
//! - **The audio player** (widgets/player.rs), in a panel too.
//! - **A downloaded widget** (widgets/addon/), at its own size, shrunk to fit.
//! - **The checkout** (widgets/checkout.rs): its room left empty (clear), with the checkout's own
//!   window in it.
//!
//! Widgets that leave with their message come with it ([`Media::set_widgets`]); the others come and
//! go with what they show ([`Media::sync`]) and hold the bar open meanwhile.

use crate::widgets::addon::AddOn;
use crate::widgets::checkout::Room;
use crate::widgets::flight::FlightCard;
use crate::widgets::list::{Item, List};
use crate::widgets::player::Player;
use crate::widgets::timer::Timer;
use crate::widgets::game::Game;
use crate::widgets::wallet_card::Shown as WalletCard;
use crate::widgets::{At, Input, Kind, Leaves, Widget};
use crate::bar_style::GAP;

/// The widgets showing, laid out at the bar's scale.
#[derive(Default)]
pub(crate) struct Media {
    dpi: f32,
    /// Projord Wallet's card, with its message.
    pay: Option<WalletCard>,
    list: Option<List>,
    /// A flight found, with its message.
    flight: Option<FlightCard>,
    player: Option<Player>,
    player_version: u64,
    /// The next timer to end (exact/timer.rs).
    timer: Option<Timer>,
    /// The game showing (game_host.rs), drawn from its own picture.
    game: Option<Game>,
    /// A downloaded widget (widgets/addon/), and when it came (its clock).
    addon: Option<(AddOn, std::time::Instant)>,
    checkout: Option<Room>,
    pub reduce: bool,
    /// The room across the bubble inside its padding: panels stretch to it, so they span the
    /// bubble with the same padding on both sides.
    pub fill_w: f32,
    /// The most height the list may take (overlay.rs sets it from the screen); 0: no limit.
    pub room_h: f32,
}

impl Media {
    /// The widgets that go with a new message: the list's items (None takes them down), and the
    /// Wallet card and flight offered for it.
    pub fn set_widgets(&mut self, items: Option<Vec<Item>>, dpi: f32, max_w: f32) {
        self.dpi = dpi;
        self.pay = crate::widgets::wallet_card::take().map(|f| WalletCard::new(&f, dpi));
        let max_h = if self.room_h > 0.0 { self.room_h } else { f32::INFINITY };
        self.list = items.and_then(|i| List::new(i, dpi, max_w, max_h));
        let now = chrono::Utc::now().fixed_offset();
        self.flight = crate::widgets::flight::take().and_then(|f| FlightCard::new(&f, dpi, max_w, now));
    }

    /// For pictures: the payment card as if it came `s` seconds ago, at that moment's tilt.
    #[cfg(test)]
    pub fn card_age(&mut self, s: f32) {
        if let Some(p) = self.pay.as_mut() {
            p.set_age(s);
            p.frame(self.reduce);
        }
    }

    /// Whether a widget that leaves with its message is showing.
    pub fn has_message_widgets(&self) -> bool {
        self.widgets().any(|w| w.kind().leaves() == Leaves::WithMessage)
    }

    /// Takes in the latest player and checkout state. Returns whether the size may have changed.
    pub fn sync(&mut self, dpi: f32, max_w: f32) -> bool {
        self.dpi = dpi;
        if let Some(p) = self.pay.as_mut() {
            p.frame(self.reduce);
        }
        let mut changed = false;
        let checkout = crate::widgets::checkout::is_open();
        if checkout != self.checkout.is_some() {
            changed = true;
        }
        self.checkout = checkout.then_some(Room { dpi });
        match crate::media::shown() {
            Some((now, v)) if v != self.player_version => {
                self.player_version = v;
                self.player = Some(Player::new(now, dpi, max_w, self.player.take()));
                changed = true;
            }
            Some(_) => {}
            None => {
                if self.player.take().is_some() {
                    changed = true;
                }
                self.player_version = 0;
            }
        }
        if let Some(p) = self.player.as_mut() {
            p.take_frame();
        }
        let (timer, resized) = Timer::sync(self.timer.take(), dpi, max_w);
        self.timer = timer;
        changed |= resized;
        let (game, resized) = Game::sync(self.game.take(), dpi, max_w, self.reduce);
        self.game = game;
        changed |= resized;
        // A downloaded widget: taken in, closed, or run for this frame; Pano says its lines.
        let (new, close) = crate::widgets::addon::take();
        if close && self.addon.take().is_some() {
            changed = true;
        }
        if let Some(w) = new {
            self.addon = Some((w, std::time::Instant::now()));
            changed = true;
        }
        // An installed widget asked for by name (an interruption while Pano is asleep).
        if let Some(name) = crate::widgets::addon::take_to_open() {
            match crate::widgets::addon::open_installed(&name, dpi, max_w) {
                Ok(w) => {
                    self.addon = Some((w, std::time::Instant::now()));
                    changed = true;
                }
                Err(e) => crate::logs::append("widgets", &format!("{name} didn't open: {e:#}")),
            }
        }
        if let Some((w, since)) = self.addon.as_mut() {
            w.step(since.elapsed().as_secs_f32());
            let said = w.take_said();
            if !said.is_empty() {
                crate::widgets::addon::say(said);
            }
            if !w.running() {
                self.addon = None;
                changed = true;
            }
        }
        changed
    }

    /// Every widget showing, in the order they stack.
    fn widgets(&self) -> impl Iterator<Item = &dyn Widget> {
        let all: [Option<&dyn Widget>; 8] = [
            self.pay.as_ref().map(|w| w as &dyn Widget),
            self.list.as_ref().map(|w| w as &dyn Widget),
            self.flight.as_ref().map(|w| w as &dyn Widget),
            self.player.as_ref().map(|w| w as &dyn Widget),
            self.timer.as_ref().map(|w| w as &dyn Widget),
            self.game.as_ref().map(|w| w as &dyn Widget),
            self.addon.as_ref().map(|(w, _)| w as &dyn Widget),
            self.checkout.as_ref().map(|w| w as &dyn Widget),
        ];
        all.into_iter().flatten()
    }

    /// Whether the bar should stay up for a widget (a player or a checkout), whatever else expires.
    pub fn holds(&self) -> bool {
        self.widgets().any(|w| w.kind().leaves() == Leaves::WhenOver)
    }

    pub fn is_empty(&self) -> bool {
        self.widgets().next().is_none()
    }

    /// Each widget showing, top to bottom: its top (y) and its size, GAP apart. A panel's size is
    /// its own; it's drawn stretched to `fill_w`. Without allocating: it's asked for every pixel.
    fn blocks(&self) -> impl Iterator<Item = (&dyn Widget, f32, f32, f32)> {
        let gap = GAP * self.dpi;
        let mut y = 0.0;
        self.widgets().map(move |w| {
            let (bw, bh) = w.size();
            let top = y;
            y += bh + gap;
            (w, top, bw, bh)
        })
    }

    /// Its size in pixels (0, 0 when empty).
    pub fn size(&self) -> (f32, f32) {
        self.blocks().fold((0.0, 0.0), |(w, _), (_, y, bw, bh)| (w.max(bw), y + bh))
    }

    /// The checkout's room, from the media area's top left (x, y, w, h).
    pub fn checkout_room(&self) -> Option<(f32, f32, f32, f32)> {
        let lead = Room::lead(self.dpi);
        self.blocks().find(|b| b.0.kind() == Kind::Checkout).map(|(_, y, w, h)| (lead, y, w - lead, h))
    }

    /// Whether the next frame looks different: a moving orb, or a playing track.
    #[cfg(test)]
    pub fn animating(&self) -> bool {
        self.animating_besides_card() || self.card_moving()
    }

    /// Whether anything but the payment card moves.
    pub fn animating_besides_card(&self) -> bool {
        self.widgets().any(|w| w.kind() != Kind::WalletCard && w.moving(self.reduce))
    }

    /// Whether the payment card tilts.
    pub fn card_moving(&self) -> bool {
        self.pay.as_ref().is_some_and(|p| p.moving(self.reduce))
    }

    /// What the payment card draws on this frame (left, top, right, bottom) from the media
    /// area's top left.
    pub fn card_drawn(&self) -> Option<[f32; 4]> {
        self.pay.as_ref().map(|p| {
            let (l, t) = p.at(self.fill_w);
            let b = p.drawn();
            [l + b[0], t + b[1], l + b[2], t + b[3]]
        })
    }

    /// Whether a point (from the media area's top left) is in the room of a widget that takes
    /// clicks (the checkout): drawn clear, so its window shows and takes clicks there.
    pub fn in_checkout(&self, x: f32, y: f32) -> bool {
        self.blocks().any(|(w, _, _, _)| w.kind().input() == Input::Page)
            && self.checkout_room().is_some_and(|(rx, ry, rw, rh)| x >= rx && y >= ry && x < rx + rw && y < ry + rh)
    }

    /// The game's block: its top from the media area's top, and its size.
    fn game_block(&self) -> Option<(&Game, f32, f32, f32)> {
        let top = self.blocks().find(|b| b.0.kind() == Kind::Game).map(|(_, y, w, h)| (y, w, h))?;
        self.game.as_ref().map(|g| (g, top.0, top.1, top.2))
    }

    /// Whether a press at a point (from the media area's top left) is the game's: then it goes
    /// to the game, not to dragging the bubble.
    pub fn game_hit(&self, x: f32, y: f32) -> bool {
        self.game_block().is_some_and(|(g, top, w, h)| x >= 0.0 && x < w && y >= top && y < top + h && g.hit(x, y - top))
    }

    /// Hands the game a mouse or touch event at a point (from the media area's top left).
    pub fn game_pointer(&self, ev: crate::games::Ev, x: f32, y: f32) -> bool {
        self.game_block().is_some_and(|(g, top, ..)| g.pointer(ev, x, y - top))
    }

    /// The payment card's colour at the point (from the media area's top left) where it hides
    /// it completely: the bubble draws nothing else there.
    pub fn solid(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let p = self.pay.as_ref()?;
        let (l, t) = p.at(self.fill_w);
        p.solid(x - l, y - t)
    }

    /// Draws the pixel at (x, y) from the media area's top left over `c`/`a`, at opacity `k`:
    /// the widget whose block holds the point draws it, over any widget reaching past its own
    /// block there (the Wallet card's tilt and shadow).
    pub fn paint(&self, x: f32, y: f32, t: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let at = At { t, room: self.fill_w, reduce: self.reduce };
        for (w, top, bw, bh) in self.blocks() {
            let inside = y >= top && y < top + bh;
            let (up, down) = w.reach();
            if !inside && !(y >= top - up && y < top + bh + down) {
                continue;
            }
            if x >= 0.0 && x < bw.max(at.room) {
                w.paint(x, y - top, &at, c, a, k);
            }
            if inside {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar_style::{LINE, PAD, PIC};
    use crate::widgets::list::Pic;

    #[test]
    fn widgets_take_room() {
        let mut m = Media::default();
        assert_eq!(m.size(), (0.0, 0.0));
        m.set_widgets(Some(vec![Item { pic: Pic::Orb("pro".into()), lines: vec!["Pro".into(), "$20 a month".into()] }, Item { pic: Pic::Tokens(2), lines: vec!["$10 pack".into()] }]), 1.0, 560.0);
        let (w, h) = m.size();
        assert!(w > PIC + GAP && w <= 560.0, "{w}");
        // Two items in a panel: two rows of the picture's height, the gap and the padding.
        assert_eq!(h, PAD * 2.0 + PIC * 2.0 + GAP);
        assert!(m.animating(), "Pro's orb breathes");
        assert!(m.has_message_widgets() && !m.holds());
        m.reduce = true;
        assert!(!m.animating());
        m.set_widgets(None, 1.0, 560.0);
        assert!(m.is_empty());
    }

    /// Plans in a list: every row the same height, whatever its lines, the names and the rest
    /// each in one column, and the panel's padding the same on every side.
    #[test]
    fn a_list_of_plans_is_even() {
        let mut m = Media::default();
        let item = |id: &str, lines: &[&str]| Item { pic: Pic::Orb(id.into()), lines: lines.iter().map(|l| l.to_string()).collect() };
        m.set_widgets(
            Some(vec![
                item("free", &["Free", "Costs nothing"]),
                item("pro", &["Pro", "$20 a month, or $200 a year", "7 times Free's usage"]),
                item("enterprise", &["Enterprise", "Priced for your team"]),
            ]),
            1.0,
            560.0,
        );
        let list = m.list.as_ref().unwrap();
        let l = list.cols;
        assert_eq!(l.h, PIC.max(2.0 * LINE), "every row as tall as the tallest");
        assert!(l.text_x >= l.name_x + list.rows[2].name.w as f32 + GAP, "the names' column fits the longest");
        assert_eq!(list.rows[0].y, PAD, "padding above");
        let (w, h) = m.size();
        assert_eq!(h, list.rows[2].y + l.h + PAD, "and below");
        assert!(w <= 560.0, "{w} x {h}");
        // The panel is faintly lit; its corner is clear.
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(w - 2.0, h / 2.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.03 && a < 0.1, "{a}");
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(0.5, 0.5, 1.0, &mut c, &mut a, 1.0);
        assert!(a < 0.01, "{a}");
        // The orb is drawn in the middle of its row's picture.
        let r = &list.rows[1];
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(PAD + PIC / 2.0, r.y + l.h / 2.0 - 1.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "{a}");
        let _ = c;
    }

    #[test]
    fn draws_an_orb_and_a_list() {
        let mut m = Media::default();
        m.set_widgets(Some(vec![Item { pic: Pic::Orb("max".into()), lines: vec!["Max".into()] }]), 1.0, 560.0);
        let (mut c, mut a) = ([0.0; 3], 0.0);
        m.paint(PAD + PIC / 2.0, PAD + PIC / 2.0 - 1.0, 1.0, &mut c, &mut a, 1.0);
        assert!(a > 0.9, "the orb's middle is solid");
        let (mut c2, mut a2) = ([0.0; 3], 0.0);
        m.paint(1.0, 1.0, 1.0, &mut c2, &mut a2, 1.0);
        assert!(a2 < 0.05, "the panel's corner is clear");
        // One line and no others: the panel ends PAD after the name.
        let list = m.list.as_ref().unwrap();
        assert_eq!(m.size().0, list.cols.name_x + list.rows[0].name.w as f32 + PAD);
    }

    /// Every widget lays out within the room it's given, at 100% and 200%, so the bubble never
    /// grows past its widest line for one.
    #[test]
    fn every_widget_fits_its_room() {
        for dpi in [1.0, 2.0] {
            let room = (crate::bar_style::MAX_TEXT_W + crate::bar_style::CONTENT_X - PAD) * dpi;
            let long = "A very long line of words that has to wrap inside the widget's room to fit it".to_string();
            let list = List::new(vec![Item { pic: Pic::Tokens(3), lines: vec![long.clone(), long.clone(), long.clone()] }], dpi, room, f32::INFINITY).unwrap();
            let w = crate::wallet::tests::sample();
            let card = WalletCard::new(&w.face(&w.cards[0], &serde_json::Value::Null).unwrap(), dpi);
            let now = crate::media::Now {
                app: "Tunes".into(),
                title: long.clone(),
                artist: long.clone(),
                cover: None,
                position: 1.0,
                duration: 2.0,
                playing: true,
                stopped: false,
                read_at: std::time::Instant::now(),
            };
            let player = Player::new(now, dpi, room, None);
            let room_w = Room { dpi };
            let s = crate::widgets::addon::manifest::tests::Signer::new("w1");
            let keys = [(s.id, s.public)];
            let dir = crate::widgets::addon::manifest::tests::folder(&s, &crate::widgets::addon::sandbox::tests::wasm(crate::widgets::addon::sandbox::tests::DRAWS), "1.0.0", &["draw"]);
            let revoked = crate::widgets::addon::manifest::Revoked::default();
            let t = crate::widgets::addon::manifest::Trust { keys: &keys, revoked: &revoked, highest: None, now: 1_800_000_000, panoram: "1.0.0" };
            let addon = AddOn::load(&dir, &t, dpi, room).unwrap();
            let sign = crate::clock::timer::Sign { left: std::time::Duration::from_secs(300), total: std::time::Duration::from_secs(600), more: 2, lang: "en", label: Some(long.clone()) };
            let key = ("5:00".to_string(), 2, "en", Some(long.clone()));
            let timer = Timer::lay_out(sign, key, std::time::Instant::now(), dpi, room);
            let _one = crate::game_host::tests::SLOT.lock().unwrap_or_else(|e| e.into_inner());
            crate::game_host::start("pool", None, None).unwrap();
            let (game, _) = Game::sync(None, dpi, room, true);
            crate::game_host::quit();
            let game = game.expect("the game shows");
            let flight = FlightCard::new(&crate::widgets::flight::tests::sample(), dpi, room, chrono::Utc::now().fixed_offset()).unwrap();
            let all: [&dyn Widget; 8] = [&card, &list, &flight, &player, &timer, &game, &addon, &room_w];
            for k in crate::widgets::ALL {
                let wdg = all.iter().find(|w| w.kind() == *k).expect("every widget is checked here");
                let (ww, wh) = wdg.size();
                assert!(ww <= room + 0.5 && wh > 0.0, "{k:?} at {dpi}x: {ww} wide, room {room}");
            }
        }
    }
}

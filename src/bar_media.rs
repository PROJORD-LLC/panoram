//! Where the bar's widgets (widgets/, docs/WIDGETS.md) sit: under the words, a GAP apart, in
//! [`crate::widgets::ALL`]'s order. Kept apart from overlay.rs, which draws the bar, the orb and the
//! words; the bar asks this for its size and for each pixel in its area, and this asks each widget.
//!
//! - **Projord Wallet's card** (widgets/wallet_card.rs), centred in the bubble.
//! - **The list** (widgets/list.rs), in a panel spanning the bubble PAD from both its sides.
//! - **A flight** (widgets/flight.rs), in a panel too.
//! - **A forecast** (widgets/weather.rs), in a panel too.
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
use crate::widgets::weather::WeatherCard;
use crate::widgets::list::{Item, List};
use crate::widgets::player::Player;
use crate::widgets::maths::Maths;
use crate::widgets::progress::Progress;
use crate::widgets::timer::Timer;
use crate::widgets::wallet_card::Shown as WalletCard;
use crate::widgets::{At, Input, Kind, Leaves, Widget};
use crate::bar_style::{CIRCLE, CONTENT_X, GAP, LINE, ORB_C, ORB_REACH, PAD};

/// Where the bubble's parts go, from its top left, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    /// The bubble's size.
    pub w: f32,
    pub h: f32,
    /// The widgets' area's top: GAP under the words, and never inside the orb's reach (the
    /// orb's row is the words' first line).
    pub media_top: f32,
}

/// The highest the widgets' area's top goes: under the farthest the orb draws at its largest
/// (listening or speaking, with its glow), so a widget never meets the orb, words or none, and
/// the orb keeps its own room whatever it does.
pub(crate) fn media_floor(dpi: f32) -> f32 {
    ((ORB_C + ORB_REACH).max(PAD + LINE + GAP) * dpi).ceil()
}

/// The widgets' area's top under words `words_h` tall (None: no words), and the free room above
/// it that a widget's tilt or shadow may use: the gap under the words, none under the orb's
/// reach.
pub(crate) fn media_top(words_h: Option<f32>, dpi: f32) -> (f32, f32) {
    let words_end = PAD * dpi + words_h.unwrap_or(0.0);
    let floor = media_floor(dpi);
    let top = (words_end + GAP * dpi).max(floor);
    (top, top - words_end.max(floor))
}

/// Lays out the bubble: the orb in its circle at the top left, the words beside it (`text`: their
/// block's size, with `icons_w` of source icons before them), and the widgets in their own room
/// under both, PAD from the bubble's sides. The bubble grows to hold each part whole, so none
/// covers another. Tells `media` the room above it and across. None when there's nothing to show
/// (the circle).
pub(crate) fn place(text: Option<(f32, f32)>, icons_w: f32, media: &mut Media, dpi: f32) -> Option<Place> {
    let (pad, circle) = (PAD * dpi, CIRCLE * dpi);
    let (top, above) = media_top(text.map(|t| t.1), dpi);
    media.above = above;
    let (mw, mh) = media.size();
    let words_w = text.map_or(0.0, |(tw, _)| (CONTENT_X + PAD) * dpi + icons_w + tw);
    let words_h = text.map_or(0.0, |(_, th)| th);
    let place = if mh <= 0.0 {
        text.map(|_| Place { w: words_w, h: (words_h + 2.0 * pad).max(circle), media_top: 0.0 })
    } else {
        Some(Place { w: words_w.max(mw + 2.0 * pad).max(circle), h: top + mh + pad, media_top: top })
    };
    if let Some(p) = place {
        media.fill_w = p.w - 2.0 * pad;
    }
    place
}

/// The widgets showing, laid out at the bar's scale.
#[derive(Default)]
pub(crate) struct Media {
    dpi: f32,
    /// Projord Wallet's card, with its message.
    pay: Option<WalletCard>,
    list: Option<List>,
    /// A flight found, with its message.
    flight: Option<FlightCard>,
    /// A forecast found, with its message.
    weather: Option<WeatherCard>,
    /// A formula worked out, with its message.
    maths: Option<Maths>,
    player: Option<Player>,
    player_version: u64,
    /// The next timer to end (exact/timer.rs).
    timer: Option<Timer>,
    /// What's downloading (transfers.rs).
    progress: Option<Progress>,
    /// A downloaded widget (widgets/addon/), and when it came (its clock).
    addon: Option<(AddOn, std::time::Instant)>,
    checkout: Option<Room>,
    /// Packs drawing some of these widgets instead of their built-in code (widgets/packed.rs).
    packs: crate::widgets::packed::Packs,
    pub reduce: bool,
    /// The room across the bubble inside its padding: panels stretch to it, so they span the
    /// bubble with the same padding on both sides.
    pub fill_w: f32,
    /// The most height the widgets may take together (overlay.rs sets it from the screen, under
    /// the words); the list shrinks to what the others leave. 0: no limit.
    pub room_h: f32,
    /// The free room above the area (bar_media `place`): what the first widget's tilt or shadow
    /// may use before it's moved down.
    above: f32,
}

impl Media {
    /// The widgets that go with a new message: the list's items (None takes them down), and the
    /// Wallet card and flight offered for it.
    pub fn set_widgets(&mut self, items: Option<Vec<Item>>, dpi: f32, max_w: f32) {
        self.dpi = dpi;
        self.pay = crate::widgets::wallet_card::take().map(|f| WalletCard::new(&f, dpi));
        let now = chrono::Utc::now().fixed_offset();
        self.flight = crate::widgets::flight::take().and_then(|f| FlightCard::new(&f, dpi, max_w, now));
        self.weather = crate::widgets::weather::take().map(|w| WeatherCard::new(&w, dpi, max_w, crate::weather::fahrenheit()));
        self.maths = crate::widgets::maths::take().and_then(|m| Maths::new(&m, dpi, max_w));
        // The list gets the room the other widgets leave (it shrinks its rows to fit).
        self.list = None;
        let others = self.size().1;
        let max_h = if self.room_h > 0.0 { (self.room_h - others - if others > 0.0 { GAP * dpi } else { 0.0 }).max((2.0 * PAD + crate::bar_style::PIC) * dpi) } else { f32::INFINITY };
        self.list = items.and_then(|i| List::new(i, dpi, max_w, max_h));
        self.sync_packs(dpi, max_w);
    }

    /// Opens, feeds, steps or closes the packs drawing widgets showing. Returns whether a size
    /// may have changed.
    fn sync_packs(&mut self, dpi: f32, max_w: f32) -> bool {
        let mut packs = std::mem::take(&mut self.packs);
        let changed = packs.sync(self.natives(), dpi, max_w, self.reduce);
        self.packs = packs;
        changed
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
        // Left out while the window or tab playing it is in front: it's on screen there already.
        // Pano's own clip has no other window, so it always shows.
        let shown = crate::media::shown().filter(|_| crate::clip::active() || !crate::media::source_in_front());
        match shown {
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
        let (progress, resized) = Progress::sync(self.progress.take(), dpi, max_w, self.reduce);
        self.progress = progress;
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
        changed |= self.sync_packs(dpi, max_w);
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

    /// Every widget showing, in the order they stack: a pack's drawing where one draws it.
    fn widgets(&self) -> impl Iterator<Item = &dyn Widget> {
        self.natives().map(|w| self.packs.get(w.kind()).map_or(w, |p| p as &dyn Widget))
    }

    /// Every widget showing, as its built-in code draws it.
    fn natives(&self) -> impl Iterator<Item = &dyn Widget> {
        let all: [Option<&dyn Widget>; 10] = [
            self.pay.as_ref().map(|w| w as &dyn Widget),
            self.list.as_ref().map(|w| w as &dyn Widget),
            self.flight.as_ref().map(|w| w as &dyn Widget),
            self.weather.as_ref().map(|w| w as &dyn Widget),
            self.maths.as_ref().map(|w| w as &dyn Widget),
            self.player.as_ref().map(|w| w as &dyn Widget),
            self.timer.as_ref().map(|w| w as &dyn Widget),
            self.progress.as_ref().map(|w| w as &dyn Widget),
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
    /// its own; it's drawn stretched to `fill_w`. A widget drawing past its block (the Wallet
    /// card's tilt and shadow, [`Widget::reach`]) may use the gap, and past the gap it's given the
    /// room, so what it draws never meets the words above or another widget. The area's top is
    /// GAP under the words, or right under the orb's circle. Without allocating: it's asked for every pixel.
    fn blocks(&self) -> impl Iterator<Item = (&dyn Widget, f32, f32, f32)> {
        let gap = GAP * self.dpi;
        // The bottom of the block above (the words' bottom for the first), and how far it draws
        // past it.
        let (mut above, mut spill, mut free) = (0.0, 0.0f32, self.above);
        self.widgets().map(move |w| {
            let (bw, bh) = w.size();
            let (up, down) = w.reach();
            let top = above + (up + spill - free).max(0.0);
            free = gap;
            above = top + bh + gap;
            spill = down;
            (w, top, bw, bh)
        })
    }

    /// Its size in pixels (0, 0 when empty): every block, and how far the last draws past its
    /// block beyond the bubble's padding.
    pub fn size(&self) -> (f32, f32) {
        let pad = crate::bar_style::PAD * self.dpi;
        self.blocks().fold((0.0, 0.0), |(w, _), (wd, y, bw, bh)| (w.max(bw), y + bh + (wd.reach().1 - pad).max(0.0)))
    }

    /// The checkout's room, from the media area's top left (x, y, w, h).
    pub fn checkout_room(&self) -> Option<(f32, f32, f32, f32)> {
        self.blocks().find(|b| b.0.kind() == Kind::Checkout).map(|(_, y, w, h)| (0.0, y, w, h))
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
        let top = self.card_top()?;
        self.pay.as_ref().map(|p| {
            let (l, t) = p.at(self.fill_w);
            let t = t + top;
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

    /// The payment card's colour at the point (from the media area's top left) where it hides
    /// it completely: the bubble draws nothing else there.
    pub fn solid(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let p = self.pay.as_ref()?;
        let (l, t) = p.at(self.fill_w);
        p.solid(x - l, y - t - self.card_top()?)
    }

    /// The Wallet card's block's top, from the media area's top.
    fn card_top(&self) -> Option<f32> {
        self.blocks().find(|b| b.0.kind() == Kind::WalletCard).map(|b| b.1)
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
    use crate::bar_style::PIC;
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

    /// One of each widget, laid out at `dpi` in `room`: a long title or label each, so they wrap.
    fn every_widget(dpi: f32, room: f32) -> Media {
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
        let dir = crate::widgets::addon::manifest::tests::folder(&crate::widgets::addon::sandbox::tests::wasm(crate::widgets::addon::sandbox::tests::DRAWS), "1.0.0", &["draw"]);
        let addon = AddOn::load(&dir, dpi, room).unwrap();
        let sign = crate::clock::timer::Sign { left: std::time::Duration::from_secs(300), total: std::time::Duration::from_secs(600), more: 2, lang: "en", label: Some(long.clone()) };
        let key = ("5:00".to_string(), 2, "en", Some(long.clone()));
        let timer = Timer::lay_out(sign, key, std::time::Instant::now(), dpi, room);
        let maths = Maths::new(r"\left(\prod_{k=1}^{\infty} e^{4/k}\frac{k}{k+4}\right) e^{-4\gamma} - 2 = 22", dpi, room).unwrap();
        let progress = Progress::lay_out(crate::widgets::progress::tests::key(&long), dpi, room);
        let flight = FlightCard::new(&crate::widgets::flight::tests::sample(), dpi, room, chrono::Utc::now().fixed_offset()).unwrap();
        let weather = WeatherCard::new(&crate::weather::tests::sample(), dpi, room, false);
        Media {
            dpi,
            pay: Some(card),
            list: Some(list),
            flight: Some(flight),
            weather: Some(weather),
            maths: Some(maths),
            player: Some(player),
            timer: Some(timer),
            progress: Some(progress),
            addon: Some((addon, std::time::Instant::now())),
            checkout: Some(Room { dpi }),
            reduce: true,
            ..Media::default()
        }
    }

    /// Moves the widgets whose bit is set in `bits` (in [`crate::widgets::ALL`]'s order) between
    /// `a` and `b`.
    fn swap_widgets(a: &mut Media, b: &mut Media, bits: u32) {
        use std::mem::swap;
        let on = |i: u32| bits & (1 << i) != 0;
        if on(0) {
            swap(&mut a.pay, &mut b.pay);
        }
        if on(1) {
            swap(&mut a.list, &mut b.list);
        }
        if on(2) {
            swap(&mut a.flight, &mut b.flight);
        }
        if on(3) {
            swap(&mut a.weather, &mut b.weather);
        }
        if on(4) {
            swap(&mut a.maths, &mut b.maths);
        }
        if on(5) {
            swap(&mut a.player, &mut b.player);
        }
        if on(6) {
            swap(&mut a.timer, &mut b.timer);
        }
        if on(7) {
            swap(&mut a.progress, &mut b.progress);
        }
        if on(8) {
            swap(&mut a.addon, &mut b.addon);
        }
        if on(9) {
            swap(&mut a.checkout, &mut b.checkout);
        }
    }

    /// Every widget lays out within the room it's given, at 100% and 200%, so the bubble never
    /// grows past its widest line for one.
    #[test]
    fn every_widget_fits_its_room() {
        for dpi in [1.0, 2.0] {
            let room = (crate::bar_style::MAX_TEXT_W + CONTENT_X - PAD) * dpi;
            let m = every_widget(dpi, room);
            let all: Vec<&dyn Widget> = m.widgets().collect();
            for k in crate::widgets::ALL {
                let wdg = all.iter().find(|w| w.kind() == *k).expect("every widget is checked here");
                let (ww, wh) = wdg.size();
                assert!(ww <= room + 0.5 && wh > 0.0, "{k:?} at {dpi}x: {ww} wide, room {room}");
            }
        }
    }

    /// Each widget has its own room in the bubble (owner, Dec 23, 2026: widgets overlapped the
    /// orb): whatever it draws, its tilt and shadow included, never meets the orb's circle, the
    /// words or another widget, and stays inside the bubble. Every widget alone, every two, all
    /// at once; with no words, one line, several, and source icons; at 100%, 125%, 150% and 200%.
    #[test]
    fn widgets_never_overlap_the_orb_the_words_or_each_other() {
        type R = [f32; 4];
        let meets = |a: R, b: R| a[0] < b[2] - 0.5 && b[0] < a[2] - 0.5 && a[1] < b[3] - 0.5 && b[1] < a[3] - 0.5;
        let n = crate::widgets::ALL.len() as u32;
        for dpi in [1.0, 1.25, 1.5, 2.0] {
            let room = (crate::bar_style::MAX_TEXT_W + CONTENT_X - PAD) * dpi;
            let mut full = every_widget(dpi, room);
            let mut sets: Vec<u32> = (0..n).map(|i| 1 << i).collect();
            for i in 0..n {
                for j in i + 1..n {
                    sets.push(1 << i | 1 << j);
                }
            }
            sets.push((1 << n) - 1);
            let texts = [None, Some((120.0, LINE)), Some((crate::bar_style::MAX_TEXT_W, 4.0 * LINE)), Some((200.0, 2.0 * LINE))];
            for bits in sets {
                let mut m = Media { dpi, reduce: true, ..Media::default() };
                swap_widgets(&mut full, &mut m, bits);
                for (ti, text) in texts.iter().enumerate() {
                    let text = text.map(|(w, h)| (w * dpi, h * dpi));
                    let icons = if ti == 3 { 3.0 * crate::bar_style::ICON_STEP * dpi } else { 0.0 };
                    let p = place(text, icons, &mut m, dpi).expect("a widget opens the bubble");
                    let what = format!("widgets {bits:#010b}, text {ti}, at {dpi}x");
                    // The orb as far as it draws at its largest (listening or speaking).
                    let (oc, or) = (ORB_C * dpi, ORB_REACH * dpi);
                    let mut taken: Vec<(String, R)> = vec![("the orb".into(), [oc - or, oc - or, oc + or, oc + or])];
                    if let Some((tw, th)) = text {
                        let x = CONTENT_X * dpi + icons;
                        taken.push(("the words".into(), [x, PAD * dpi, x + tw, PAD * dpi + th]));
                    }
                    for (w, top, bw, bh) in m.blocks() {
                        let (up, down) = w.reach();
                        let wide = if w.kind().panel() { bw.max(m.fill_w) } else { bw };
                        let (x, y) = (PAD * dpi, p.media_top + top);
                        let r = [x, y - up, x + wide, y + bh + down];
                        assert!(r[0] >= -0.5 && r[1] >= -0.5 && r[2] <= p.w + 0.5 && r[3] <= p.h + 0.5, "{:?} leaves the bubble {}x{}: {r:?} ({what})", w.kind(), p.w, p.h);
                        for (name, o) in &taken {
                            assert!(!meets(r, *o), "{:?} {r:?} meets {name} {o:?} ({what})", w.kind());
                        }
                        taken.push((format!("{:?}", w.kind()), r));
                    }
                    // The Wallet card as drawn on this frame, inside its room.
                    if let Some(c) = m.card_drawn() {
                        let r = [c[0] + PAD * dpi, c[1] + p.media_top, c[2] + PAD * dpi, c[3] + p.media_top];
                        for (name, o) in taken.iter().filter(|t| t.0 != "WalletCard") {
                            assert!(!meets(r, *o), "the card drawn {r:?} meets {name} {o:?} ({what})");
                        }
                    }
                }
                swap_widgets(&mut full, &mut m, bits);
            }
        }
    }

    /// The bubble stays on the screen with a widget under a line of words: on a 1366 x 768
    /// laptop at 100% and a 1080p screen at 100%, 150% and 200%.
    #[test]
    fn widgets_fit_the_screen() {
        for (dpi, screen_h) in [(1.0, 728.0), (1.0, 1032.0), (1.5, 1032.0), (2.0, 1032.0)] {
            let room = (crate::bar_style::MAX_TEXT_W + CONTENT_X - PAD) * dpi;
            let mut full = every_widget(dpi, room);
            for i in 0..crate::widgets::ALL.len() as u32 {
                let mut m = Media { dpi, reduce: true, ..Media::default() };
                swap_widgets(&mut full, &mut m, 1 << i);
                let p = place(Some((300.0 * dpi, LINE * dpi)), 0.0, &mut m, dpi).unwrap();
                let most = (screen_h - 2.0 * crate::bar_style::EDGE) * dpi;
                assert!(p.h <= most, "{:?} at {dpi}x makes the bubble {} tall on a screen {most} tall", m.widgets().next().unwrap().kind(), p.h);
                swap_widgets(&mut full, &mut m, 1 << i);
            }
        }
    }

    /// The list gets the height the screen leaves under the words and the other widgets.
    #[test]
    fn the_list_fits_what_the_screen_leaves() {
        let mut m = Media { room_h: 300.0, ..Media::default() };
        let many: Vec<Item> = (0..12).map(|i| Item { pic: Pic::Tokens(1), lines: vec![format!("Pack {i}"), "Never expires".into()] }).collect();
        m.set_widgets(Some(many), 1.0, 560.0);
        assert!(m.size().1 <= 300.0, "{:?}", m.size());
    }

    /// With no words, a widget sits under the orb's reach, not in it; with words, GAP under them.
    #[test]
    fn widgets_go_under_the_orb() {
        let item = || Some(vec![Item { pic: Pic::Tokens(1), lines: vec!["$5 pack".into()] }]);
        let mut m = Media::default();
        m.set_widgets(item(), 1.0, 560.0);
        let (_, mh) = m.size();
        let p = place(None, 0.0, &mut m, 1.0).unwrap();
        assert_eq!(p.media_top, media_floor(1.0));
        assert!(p.media_top >= ORB_C + ORB_REACH);
        assert_eq!(p.h, media_floor(1.0) + mh + PAD);
        m.set_widgets(item(), 2.0, 1120.0);
        let p = place(Some((400.0, 6.0 * LINE)), 0.0, &mut m, 2.0).unwrap();
        assert_eq!(p.media_top, (PAD + 3.0 * LINE + GAP) * 2.0);
        // Words alone keep their old size.
        let mut empty = Media::default();
        let p = place(Some((200.0, LINE)), 0.0, &mut empty, 1.0).unwrap();
        assert_eq!((p.w, p.h), (CONTENT_X + PAD + 200.0, CIRCLE));
        assert_eq!(place(None, 0.0, &mut empty, 1.0), None);
    }
}

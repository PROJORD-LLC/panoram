//! Solitaire by voice: what people say at the table ("put the red seven on the black eight",
//! "ace of spades up", "next card", "undo"), turned into a command. Handled on the computer, no AI
//! call: the words are matched here, and the widget finds the move they mean.

use super::rules::Card;

/// A card as people name it: any of its rank, suit and colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardRef {
    pub rank: Option<u8>,
    pub suit: Option<u8>,
    pub red: Option<bool>,
}

impl CardRef {
    pub fn matches(self, c: Card) -> bool {
        self.rank.is_none_or(|r| r == c.rank()) && self.suit.is_none_or(|s| s == c.suit()) && self.red.is_none_or(|r| r == c.red())
    }
    pub fn any(self) -> bool {
        self.rank.is_some() || self.suit.is_some() || self.red.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Card(CardRef),
    /// A column, 0 to 6 (people count from one).
    Column(u8),
    EmptyColumn,
    Foundation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    NewGame,
    Undo,
    Hint,
    Draw,
    Finish,
    /// Draw one (false) or three (true) from now on, in a new game.
    DrawThree(bool),
    /// Only deals that can be won, on or off.
    Winnable(bool),
    /// A card somewhere, or wherever it best goes.
    Move { card: CardRef, to: Option<Target> },
    /// Whatever card is in this column (its top run's bottom card), onto a target.
    MoveColumn { from: u8, to: Option<Target> },
}

fn number(w: &str) -> Option<u8> {
    Some(match w {
        "one" | "1" | "won" => 1,
        "two" | "2" | "too" | "to" => 2,
        "three" | "3" => 3,
        "four" | "4" | "for" => 4,
        "five" | "5" => 5,
        "six" | "6" => 6,
        "seven" | "7" => 7,
        _ => return None,
    })
}

/// A rank word: ace is 0, king 12.
fn rank(w: &str) -> Option<u8> {
    Some(match w {
        "ace" | "aces" | "a" => 0,
        "two" | "2" | "twos" | "deuce" => 1,
        "three" | "3" | "threes" => 2,
        "four" | "4" | "fours" => 3,
        "five" | "5" | "fives" => 4,
        "six" | "6" | "sixes" => 5,
        "seven" | "7" | "sevens" => 6,
        "eight" | "8" | "eights" => 7,
        "nine" | "9" | "nines" => 8,
        "ten" | "10" | "tens" => 9,
        "jack" | "jacks" | "j" => 10,
        "queen" | "queens" | "q" => 11,
        "king" | "kings" | "k" => 12,
        _ => return None,
    })
}

fn suit(w: &str) -> Option<u8> {
    Some(match w {
        "spade" | "spades" => 0,
        "heart" | "hearts" => 1,
        "diamond" | "diamonds" => 2,
        "club" | "clubs" => 3,
        _ => return None,
    })
}

fn words(said: &str) -> Vec<String> {
    said.to_lowercase()
        .replace(['.', ',', '!', '?', '\'', '"'], " ")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// The card named in these words, if any.
fn card(ws: &[String]) -> CardRef {
    let mut c = CardRef::default();
    for (i, w) in ws.iter().enumerate() {
        let w = w.as_str();
        // "a" is an ace only as "an a"/"the a"; otherwise the word "a".
        if w == "a" && !(i > 0 && matches!(ws[i - 1].as_str(), "the" | "an")) {
            continue;
        }
        if let Some(r) = rank(w) {
            c.rank = Some(r);
        } else if w == "to" && i > 0 && matches!(ws[i - 1].as_str(), "red" | "black" | "the") {
            // "two" heard as "to".
            c.rank = Some(1);
        } else if let Some(s) = suit(w) {
            c.suit = Some(s);
        } else if w == "red" {
            c.red = Some(true);
        } else if w == "black" {
            c.red = Some(false);
        }
    }
    c
}

fn target(ws: &[String]) -> Option<Target> {
    let s = ws.join(" ");
    if ["foundation", "foundations", "home", "up top", "the top"].iter().any(|k| s.contains(k)) || s == "up" {
        return Some(Target::Foundation);
    }
    if s.contains("empty") || s.contains("space") || s.contains("blank") || s.contains("open column") || s.contains("open spot") {
        return Some(Target::EmptyColumn);
    }
    if let Some(i) = ws.iter().position(|w| matches!(w.as_str(), "column" | "pile" | "row" | "stack")) {
        if let Some(n) = ws.get(i + 1).and_then(|w| number(w)) {
            return Some(Target::Column(n - 1));
        }
        if let Some(n) = i.checked_sub(1).and_then(|k| ordinal(&ws[k])) {
            return Some(Target::Column(n - 1));
        }
    }
    let c = card(ws);
    c.any().then_some(Target::Card(c))
}

fn ordinal(w: &str) -> Option<u8> {
    Some(match w {
        "first" | "1st" => 1,
        "second" | "2nd" => 2,
        "third" | "3rd" => 3,
        "fourth" | "4th" => 4,
        "fifth" | "5th" => 5,
        "sixth" | "6th" => 6,
        "seventh" | "7th" | "last" => 7,
        _ => return None,
    })
}

/// What these words ask the game to do, or None when they aren't a solitaire command.
pub fn parse(said: &str) -> Option<Cmd> {
    let ws = words(said);
    let s = format!(" {} ", ws.join(" "));
    let has = |k: &str| s.contains(&format!(" {k} "));
    if has("new game") || has("deal again") || has("redeal") || has("start over") || has("new deal") || has("deal me") || has("restart") {
        return Some(Cmd::NewGame);
    }
    if has("undo") || has("take that back") || has("take it back") || has("go back") {
        return Some(Cmd::Undo);
    }
    if has("hint") || has("help me") || has("what should i") || has("what can i") || has("any moves") || has("what now") {
        return Some(Cmd::Hint);
    }
    if has("auto complete") || has("autocomplete") || has("finish it") || has("finish the game") || has("play it out") || has("auto finish") {
        return Some(Cmd::Finish);
    }
    if has("draw three") || has("draw 3") || has("three at a time") || has("three cards") {
        return Some(Cmd::DrawThree(true));
    }
    if has("draw one") || has("draw 1") || has("one at a time") {
        return Some(Cmd::DrawThree(false));
    }
    if has("winnable") || has("solvable") {
        let off = has("off") || has("any deal") || has("dont") || has("don t") || has("not") || has("stop");
        return Some(Cmd::Winnable(!off));
    }
    let draw_words = ["draw", "flip", "next card", "turn over", "deal", "next", "stock", "another card", "turn a card", "new card", "hit me"];
    // Split the source and destination at the first word that leads into the destination.
    let split = (0..ws.len()).find(|&i| {
        matches!(ws[i].as_str(), "onto" | "on" | "to" | "into" | "under" | "over" | "up" | "home" | "in")
            // "two" heard as "to": right after a colour ("the black to") it's the number.
            && !(ws[i] == "to" && i > 0 && matches!(ws[i - 1].as_str(), "red" | "black" | "the"))
    });
    let (src, dst) = match split {
        Some(i) if ws[i] == "up" || ws[i] == "home" => (&ws[..i], &ws[i..]),
        Some(i) => (&ws[..i], &ws[i + 1..]),
        None => (&ws[..], &ws[ws.len()..]),
    };
    let to = target(dst);
    // "Move column three onto the red jack".
    if let Some(i) = src.iter().position(|w| matches!(w.as_str(), "column" | "pile" | "stack")) {
        if let Some(n) = src.get(i + 1).and_then(|w| number(w)).or_else(|| i.checked_sub(1).and_then(|k| ordinal(&src[k]))) {
            return Some(Cmd::MoveColumn { from: n - 1, to });
        }
    }
    let c = card(src);
    if !c.any() {
        if draw_words.iter().any(|k| has(k)) {
            return Some(Cmd::Draw);
        }
        return None;
    }
    // "Play"/"move"/"put" or a card with a destination: a move. A card named alone is a move too
    // (wherever it best goes).
    Some(Cmd::Move { card: c, to })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red(rank: u8) -> CardRef {
        CardRef { rank: Some(rank), suit: None, red: Some(true) }
    }
    fn black(rank: u8) -> CardRef {
        CardRef { rank: Some(rank), suit: None, red: Some(false) }
    }

    #[test]
    fn moves_people_say() {
        assert_eq!(parse("Move the red seven onto the black eight"), Some(Cmd::Move { card: red(6), to: Some(Target::Card(black(7))) }));
        assert_eq!(parse("put the red 7 on the black 8."), Some(Cmd::Move { card: red(6), to: Some(Target::Card(black(7))) }));
        assert_eq!(
            parse("seven of hearts to the eight of spades"),
            Some(Cmd::Move { card: CardRef { rank: Some(6), suit: Some(1), red: None }, to: Some(Target::Card(CardRef { rank: Some(7), suit: Some(0), red: None })) })
        );
        assert_eq!(parse("ace of spades up"), Some(Cmd::Move { card: CardRef { rank: Some(0), suit: Some(0), red: None }, to: Some(Target::Foundation) }));
        assert_eq!(parse("play the ace"), Some(Cmd::Move { card: CardRef { rank: Some(0), ..Default::default() }, to: None }));
        assert_eq!(parse("king to the empty column"), Some(Cmd::Move { card: CardRef { rank: Some(12), ..Default::default() }, to: Some(Target::EmptyColumn) }));
        assert_eq!(parse("move the black jack to column 3"), Some(Cmd::Move { card: black(10), to: Some(Target::Column(2)) }));
        assert_eq!(parse("the black two onto the red three"), Some(Cmd::Move { card: black(1), to: Some(Target::Card(red(2))) }));
        assert_eq!(parse("the black to onto the red three"), Some(Cmd::Move { card: black(1), to: Some(Target::Card(red(2))) }));
        assert_eq!(parse("move column four onto the red jack"), Some(Cmd::MoveColumn { from: 3, to: Some(Target::Card(red(10))) }));
        assert_eq!(parse("queen of diamonds to the foundation"), Some(Cmd::Move { card: CardRef { rank: Some(11), suit: Some(2), red: None }, to: Some(Target::Foundation) }));
    }

    #[test]
    fn controls_people_say() {
        assert_eq!(parse("draw"), Some(Cmd::Draw));
        assert_eq!(parse("next card please"), Some(Cmd::Draw));
        assert_eq!(parse("flip"), Some(Cmd::Draw));
        assert_eq!(parse("Undo that"), Some(Cmd::Undo));
        assert_eq!(parse("give me a hint"), Some(Cmd::Hint));
        assert_eq!(parse("new game"), Some(Cmd::NewGame));
        assert_eq!(parse("finish it"), Some(Cmd::Finish));
        assert_eq!(parse("let's do draw three"), Some(Cmd::DrawThree(true)));
        assert_eq!(parse("only winnable deals"), Some(Cmd::Winnable(true)));
        assert_eq!(parse("turn winnable deals off"), Some(Cmd::Winnable(false)));
        assert_eq!(parse("what's the weather"), None);
        assert_eq!(parse("open my email"), None);
    }

    #[test]
    fn refs_match_cards() {
        let r7 = Card::new(1, 6);
        assert!(red(6).matches(r7));
        assert!(!black(6).matches(r7));
        assert!(CardRef { rank: Some(6), suit: Some(1), red: None }.matches(r7));
    }
}

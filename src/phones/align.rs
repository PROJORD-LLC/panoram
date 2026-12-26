//! Finding the name inside what was said. The words around it ("it's pronounced", "no, it's")
//! are known from the transcript, and the voice's own guide says how they sound; lining those
//! sounds up with what the recognizer heard leaves the name's sounds between them.

/// The voice's phonemes as the recognizer writes sounds: one per symbol, misaki's one-symbol
/// diphthongs and affricates split ("A" is e ɪ, "ʤ" is d ʒ), stress, spaces and punctuation gone.
pub fn to_heard(ps: &str) -> Vec<String> {
    let mut out = vec![];
    for c in ps.chars() {
        let parts: &[&str] = match c {
            'A' => &["e", "ɪ"],
            'I' => &["a", "ɪ"],
            'O' => &["o", "ʊ"],
            'W' => &["a", "ʊ"],
            'Y' => &["ɔ", "ɪ"],
            'Q' => &["ə", "ʊ"],
            'ʤ' => &["d", "ʒ"],
            'ʧ' => &["t", "ʃ"],
            'ᵊ' => &["ə"],
            'ɡ' => &["g"],
            'ˈ' | 'ˌ' | ' ' => &[],
            c if c.is_alphabetic() || "ːʔ".contains(c) => {
                out.push(c.to_string());
                continue;
            }
            _ => &[],
        };
        out.extend(parts.iter().map(|p| p.to_string()));
    }
    out
}

fn is_vowel(s: &str) -> bool {
    s.chars().next().is_some_and(|c| "aeiouæɑɐɒɔəɚɛɜɝɪʊʌɨɯøœɤyʏɵɘɞɶʉ".contains(c))
}

/// How unlike two sounds are: 0 the same, less for two vowels or two consonants.
fn cost(a: &str, b: &str) -> f32 {
    if a == b {
        return 0.0;
    }
    let near = |x: &str, y: &str| matches!((x, y), ("ɹ", "˞") | ("˞", "ɹ") | ("ɹ", "r") | ("r", "ɹ") | ("ɾ", "t") | ("t", "ɾ") | ("ɾ", "d") | ("d", "ɾ") | ("h", "ħ") | ("ħ", "h"));
    if near(a, b) {
        return 0.2;
    }
    match (is_vowel(a), is_vowel(b)) {
        (true, true) => 0.4,
        (false, false) => 0.7,
        _ => 1.0,
    }
}

const GAP: f32 = 0.8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Before,
    Name,
    After,
}

/// The name's sounds as heard: what lies between the sounds of the words before it and of those
/// after it. `text` is what Whisper heard, `name` the name in it (any case), `sounds` the voice's
/// guide for one word. None when the name isn't in `text` or nothing is left between.
pub fn name_sounds<'a>(heard: &[&'a str], text: &str, name: &str, sounds: &dyn Fn(&str) -> String) -> Option<Vec<&'a str>> {
    let words: Vec<String> = text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string()).filter(|w| !w.is_empty()).collect();
    let name_words: Vec<String> = name.split_whitespace().map(|w| w.to_lowercase()).collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    // The last place the name is said.
    let at = (0..=lower.len().checked_sub(name_words.len())?).rev().find(|&i| lower[i..i + name_words.len()] == name_words[..])?;
    let mut expected: Vec<(String, Part)> = vec![];
    for (i, w) in words.iter().enumerate() {
        let part = if i < at {
            Part::Before
        } else if i < at + name_words.len() {
            Part::Name
        } else {
            Part::After
        };
        expected.extend(to_heard(&sounds(w)).into_iter().map(|s| (s, part)));
    }
    let span = between(heard, &expected)?;
    Some(heard[span.0..span.1].to_vec())
}

/// Lines up `expected` with `heard` (edit distance, with sounds' likeness as the cost); returns
/// the heard range after the last sound matched to a word before the name and before the first
/// matched to a word after it.
fn between(heard: &[&str], expected: &[(String, Part)]) -> Option<(usize, usize)> {
    let stood = line_up(heard, expected);
    let n = heard.len();
    let start = stood.iter().rposition(|p| *p == Some(Part::Before)).map(|k| k + 1).unwrap_or(0);
    let end = stood.iter().position(|p| *p == Some(Part::After)).unwrap_or(n);
    (start < end).then_some((start, end))
}

/// For each heard sound, the tag of the expected sound it was lined up with (None: heard but not
/// expected). Edit distance, with sounds' likeness as the cost.
fn line_up<T: Copy>(heard: &[&str], expected: &[(String, T)]) -> Vec<Option<T>> {
    let (n, m) = (heard.len(), expected.len());
    // d[i][j]: the cost of heard[..i] against expected[..j].
    let mut d = vec![vec![0f32; m + 1]; n + 1];
    for i in 1..=n {
        d[i][0] = i as f32 * GAP;
    }
    for j in 1..=m {
        d[0][j] = j as f32 * GAP;
    }
    for i in 1..=n {
        for j in 1..=m {
            let sub = d[i - 1][j - 1] + cost(heard[i - 1], &expected[j - 1].0);
            d[i][j] = sub.min(d[i - 1][j] + GAP).min(d[i][j - 1] + GAP);
        }
    }
    // Back from the end: which expected sound each heard one stood for.
    let mut stood: Vec<Option<T>> = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if (d[i][j] - (d[i - 1][j - 1] + cost(heard[i - 1], &expected[j - 1].0))).abs() < 1e-4 {
            stood[i - 1] = Some(expected[j - 1].1);
            i -= 1;
            j -= 1;
        } else if (d[i][j] - (d[i - 1][j] + GAP)).abs() < 1e-4 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    stood
}

/// Every word's sounds as heard, in order: what lies after the sounds lined up with the words
/// before it and before those of the words after it. None for a word nothing was heard for.
pub fn word_sounds<'a>(heard: &[&'a str], words: &[String], sounds: &dyn Fn(&str) -> String) -> Vec<Option<Vec<&'a str>>> {
    let mut expected: Vec<(String, usize)> = vec![];
    for (i, w) in words.iter().enumerate() {
        expected.extend(to_heard(&sounds(w)).into_iter().map(|s| (s, i)));
    }
    let stood = line_up(heard, &expected);
    (0..words.len())
        .map(|w| {
            let start = stood.iter().rposition(|p| p.is_some_and(|k| k < w)).map(|k| k + 1).unwrap_or(0);
            let end = stood.iter().position(|p| p.is_some_and(|k| k > w)).unwrap_or(heard.len());
            (start < end && stood[start..end].iter().any(|p| *p == Some(w))).then(|| heard[start..end].to_vec())
        })
        .collect()
}

/// Edit distance between two strings, by character.
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(row[j - 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny guide: the words in these tests, as misaki writes them.
    fn guide(w: &str) -> String {
        match w.to_lowercase().as_str() {
            "it's" => "ɪts",
            "pronounced" => "pɹənˈWnst",
            "no" => "nˈO",
            "muhammad" => "muhˈæməd",
            "jordan" => "ʤˈɔɹdən",
            "maria" => "məɹˈiə",
            "thanks" => "θˈæŋks",
            "my" => "mI",
            "name" => "nˈAm",
            "is" => "ɪz",
            _ => "",
        }
        .to_string()
    }

    fn toks(s: &str) -> Vec<&'static str> {
        s.split(' ').map(|t| super::super::TOKENS.iter().find(|x| **x == t).copied().unwrap_or("")).collect()
    }

    #[test]
    fn each_word_gets_its_own_sounds() {
        let heard: Vec<&str> = "m a ɪ n e ɪ m ɪ z m u h a m m a d".split(' ').collect();
        let words: Vec<String> = ["my", "name", "is", "muhammad"].iter().map(|w| w.to_string()).collect();
        let got = word_sounds(&heard, &words, &guide);
        let joined: Vec<String> = got.iter().map(|w| w.as_ref().map(|s| s.concat()).unwrap_or_default()).collect();
        assert_eq!(joined, ["maɪ", "neɪm", "ɪz", "muhammad"]);
    }

    #[test]
    fn finds_the_name_between_the_words_around_it() {
        // As the recognizer heard these (the first two from a synthetic English voice).
        let heard = toks("ɪ t s p ɹ ə n a ʊ n s t d ʒ ɔ ɹ d ə n");
        assert_eq!(name_sounds(&heard, "It's pronounced Jordan.", "Jordan", &guide).unwrap().join(" "), "d ʒ ɔ ɹ d ə n");
        let heard = toks("n o ʊ ɪ t ɛ s m ɜ ˞ i ə");
        assert_eq!(name_sounds(&heard, "No, it's Maria.", "Maria", &guide).unwrap().join(" "), "m ɜ ˞ i ə");
        // An Arabic Muhammad, said with ħ and full vowels, then "thanks".
        let heard = toks("ɪ t s p ɹ ə n a ʊ n s t m u ħ a m m a d θ æ ŋ k s");
        assert_eq!(name_sounds(&heard, "It's pronounced Muhammad, thanks.", "muhammad", &guide).unwrap().join(" "), "m u ħ a m m a d");
        // The name alone.
        let heard = toks("m u ħ a m m a d");
        assert_eq!(name_sounds(&heard, "Muhammad.", "Muhammad", &guide).unwrap().join(" "), "m u ħ a m m a d");
        // Not said.
        assert!(name_sounds(&heard, "It's pronounced right.", "Muhammad", &guide).is_none());
    }

    #[test]
    fn splits_the_voices_symbols() {
        assert_eq!(to_heard("ʤˈɔɹdən").join(" "), "d ʒ ɔ ɹ d ə n");
        assert_eq!(to_heard("nˈO").join(" "), "n o ʊ");
        assert_eq!(distance("muhammad", "muhæmæd"), 3);
    }
}

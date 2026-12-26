//! The recognizer's sounds (IPA) as the sounds Pano's voice makes (Kokoro's phoneme symbols, as
//! misaki writes them: "A" for the vowel in "day", "ʤ" for the j in "Jordan", and so on).
//!
//! The voice speaks English well, so a sound outside English becomes the nearest one it says
//! well: ħ (Arabic ح) is h, ʕ (ع) a catch in the throat (ʔ), q (ق) a k. A few sounds English lacks
//! but the voice knows from its other languages stay as heard: the plain vowels a, e and o, a
//! rolled r and x (Spanish j, Arabic خ), so a name keeps its own vowels and r.

/// What each of the recognizer's single sounds becomes ("" leaves it out).
fn single(c: char) -> &'static str {
    match c {
        // English, as the voice writes it.
        'b' | 'd' | 'f' | 'h' | 'j' | 'k' | 'l' | 'm' | 'n' | 'p' | 's' | 't' | 'v' | 'w' | 'z' => match c {
            'b' => "b",
            'd' => "d",
            'f' => "f",
            'h' => "h",
            'j' => "j",
            'k' => "k",
            'l' => "l",
            'm' => "m",
            'n' => "n",
            'p' => "p",
            's' => "s",
            't' => "t",
            'v' => "v",
            'w' => "w",
            _ => "z",
        },
        'g' | 'ɡ' => "ɡ",
        'ŋ' => "ŋ",
        'ɹ' => "ɹ",
        'ʃ' => "ʃ",
        'ʒ' => "ʒ",
        'θ' => "θ",
        'ð' => "ð",
        'ɾ' => "ɾ",
        'ʔ' => "ʔ",
        'i' => "i",
        'u' => "u",
        'ɑ' => "ɑ",
        'ɔ' => "ɔ",
        'ɛ' => "ɛ",
        'ɜ' => "ɜ",
        'ɪ' => "ɪ",
        'ʊ' => "ʊ",
        'ʌ' => "ʌ",
        'æ' => "æ",
        'ə' => "ə",
        // Kept as heard: the voice says them from its other languages.
        'a' => "a",
        'e' => "e",
        'o' => "o",
        'r' => "r",
        'x' => "x",
        'ː' => "ː",
        // The nearest sound the voice says well.
        'ħ' | 'ɦ' | 'ʜ' | 'ç' => "h",
        'ʕ' | 'ʡ' | 'ʢ' => "ʔ",
        'q' | 'c' => "k",
        'χ' => "x",
        'ʁ' | 'ʀ' | 'ɻ' => "ɹ",
        'ɣ' | 'ɢ' | 'ɟ' | 'ɠ' | 'ʛ' | 'ʄ' => "ɡ",
        'ɬ' | 'ɭ' | 'ʟ' | 'ɺ' | 'ɮ' => "l",
        'ʎ' => "lj",
        'ɲ' => "nj",
        'ɳ' => "n",
        'ɴ' => "ŋ",
        'ɱ' => "m",
        'ʈ' => "t",
        'ɖ' | 'ɗ' | 'ᶑ' => "d",
        'ɓ' => "b",
        'ʙ' => "r",
        'ɽ' => "ɾ",
        'ʂ' | 'ɕ' | 'ɧ' => "ʃ",
        'ʐ' | 'ʑ' => "ʒ",
        'β' | 'ʋ' | 'ⱱ' => "v",
        'ɸ' => "f",
        'ɥ' | 'ʍ' | 'ɰ' => "w",
        'y' | 'ʉ' | 'ɯ' => "u",
        'ø' | 'œ' => "ɜ",
        'ɶ' => "æ",
        'ɐ' | 'ɘ' | 'ɵ' => "ə",
        'ɒ' => "ɑ",
        'ɨ' => "ɪ",
        'ɤ' | 'ɞ' => "ʌ",
        'ʏ' => "ʊ",
        // Clicks: the nearest stop.
        'ǀ' | 'ǁ' | 'ǂ' | 'ǃ' | 'ʘ' => "k",
        // Marks the voice has no use for: breath, palatal, lip rounding, pharyngeal, nasal and
        // the rest are left out.
        _ => "",
    }
}

/// Pairs the voice writes as one symbol.
const PAIRS: &[(&str, &str)] = &[
    ("dʒ", "ʤ"),
    ("tʃ", "ʧ"),
    ("eɪ", "A"),
    ("aɪ", "I"),
    ("oʊ", "O"),
    ("əʊ", "O"),
    ("aʊ", "W"),
    ("ɔɪ", "Y"),
    ("ɜ˞", "ɜɹ"),
    ("ə˞", "əɹ"),
];

/// The recognizer's sounds as the voice's phonemes, without stress.
pub fn to_voice(heard: &[&str]) -> String {
    let joined: String = heard.concat();
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    'next: while i < chars.len() {
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            for (from, to) in PAIRS {
                if two == *from {
                    out.push_str(to);
                    i += 2;
                    continue 'next;
                }
            }
        }
        match chars[i] {
            // r-coloured vowels written as one.
            'ɝ' => out.push_str("ɜɹ"),
            'ɚ' => out.push_str("əɹ"),
            // A length mark after nothing to lengthen goes.
            'ː' if out.is_empty() => {}
            c => out.push_str(single(c)),
        }
        i += 1;
    }
    out
}

/// Vowels: each is one syllable's centre (diphthongs are one symbol).
fn is_vowel(c: char) -> bool {
    crate::voices::is_vowel(c)
}

/// `sounds` with primary stress where the English pronunciation of the same word puts it
/// (`english`, from the voice's own guide): on the same syllable, counted from the start, or the
/// last one when the heard word has fewer. Without stress in `english`, the first syllable.
pub fn with_stress(sounds: &str, english: &str) -> String {
    let mut stressed = 0usize;
    let mut vowels = 0usize;
    let mut mark = false;
    for c in english.chars() {
        if c == 'ˈ' {
            mark = true;
        } else if is_vowel(c) {
            if mark {
                stressed = vowels;
                break;
            }
            vowels += 1;
        }
    }
    let count = sounds.chars().filter(|&c| is_vowel(c)).count();
    if count == 0 {
        return sounds.to_string();
    }
    let at = stressed.min(count - 1);
    let mut out = String::new();
    let mut seen = 0;
    for c in sounds.chars() {
        if is_vowel(c) {
            if seen == at {
                out.push('ˈ');
            }
            seen += 1;
        }
        out.push(c);
    }
    out
}

/// Phonemes without stress marks or spaces, to compare.
pub fn bare(ps: &str) -> String {
    ps.chars().filter(|c| !matches!(c, 'ˈ' | 'ˌ' | ' ')).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> String {
        let toks: Vec<String> = s.split(' ').map(str::to_string).collect();
        let refs: Vec<&str> = toks.iter().map(String::as_str).collect();
        to_voice(&refs)
    }

    #[test]
    fn english_sounds_become_the_voices_symbols() {
        // As the recognizer heard "Jordan" and "Maria" in a synthetic English voice.
        assert_eq!(v("d ʒ ɔ ɹ d ə n"), "ʤɔɹdən");
        assert_eq!(v("m ɜ ˞ i ə"), "mɜɹiə");
        assert_eq!(v("n o ʊ"), "nO");
        assert_eq!(v("m a ɪ k ə l"), "mIkəl");
        assert_eq!(v("t ʃ ɑ ɹ l i"), "ʧɑɹli");
        assert_eq!(v("g ɹ e ɪ s"), "ɡɹAs");
    }

    #[test]
    fn sounds_the_voice_lacks_become_the_nearest() {
        // Arabic: محمد with its ħ, عمر with ʕ, قاسم with q.
        assert_eq!(v("m u ħ a m m a d"), "muhammad");
        assert_eq!(v("ʕ u m a r"), "ʔumar");
        assert_eq!(v("q a ː s i m"), "kaːsim");
        assert_eq!(v("x a ː l i d"), "xaːlid");
        assert_eq!(v("χ a l i d"), "xalid");
        // Marks it can't use go: breath, palatal, pharyngeal, nasal.
        assert_eq!(v("tʰ a ̃ ɲ a"), "tanja");
        assert_eq!(v("s ˤ a ː l i ħ"), "saːlih");
        // Front rounded vowels and other far sounds.
        assert_eq!(v("j y ʁ ɡ ə n"), "juɹɡən");
        assert_eq!(v("ɕ i ɲ"), "ʃinj");
        // Every symbol it makes is one the voice has.
        for t in super::super::TOKENS.iter().skip(4) {
            for c in v(t).chars() {
                assert!(crate::voices::has_symbol(c), "{t} gave {c}, which the voice lacks");
            }
        }
    }

    #[test]
    fn stress_follows_the_english_word() {
        // English "Muhammad" is muhˈæməd: the second syllable.
        assert_eq!(with_stress("muhammad", "muhˈæməd"), "muhˈammad");
        assert_eq!(with_stress("ʤɔɹdən", "ʤˈɔɹdən"), "ʤˈɔɹdən");
        // Fewer syllables heard: the last one.
        assert_eq!(with_stress("mAs", "mIsˈɛl"), "mˈAs");
        assert_eq!(with_stress("priə", "pɹˈiə"), "prˈiə");
        assert_eq!(bare("muhˈammad"), "muhammad");
    }
}

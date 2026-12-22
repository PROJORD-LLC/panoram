//! Hindi text (Devanagari) to Kokoro phonemes.
//!
//! Kokoro v1.0 learned Hindi from the phonemes misaki 0.9.4 gives (`EspeakG2P('hi')`), so this
//! aims to give the same symbols, written from Hindi's standard spelling-to-sound rules:
//! consonant and vowel-sign tables, conjuncts through the virama, nukta letters, anusvara and
//! chandrabindu (nasal vowels, or a nasal consonant of the next consonant's place), visarga,
//! and schwa deletion (word-final, and medial in a V C _ C V context). Stress goes on the last
//! heaviest syllable before the final one (the final one if it alone is extra heavy, the first
//! if all are light), with secondary stress on alternate syllables, counted before schwas drop.
//! Numbers are read as Hindi words (Indian grouping: हज़ार, लाख, करोड़, अरब).
//!
//! The caller sends only Devanagari, digits, spaces and punctuation; Latin words go to English.
//! No espeak-ng rules or lists are used: the rules come from Hindi's standard spelling, tuned by
//! comparing with misaki's output (espeak-ng was only run to make that reference).
//!
//! Measured against misaki (`projord-ai/training/pronounce/hi/`): 1.2% phoneme error rate, 90% of 309
//! sentences exact (0.2% / 94% if ₹ were dropped as misaki does); 0.5% on 109 held-out sentences.

/// Read ₹ as "रुपये" after the amount. misaki drops the sign silently; a listener needs it.
const READ_RUPEE_SIGN: bool = true;
const CLUSTER_DELETE: bool = true;

pub fn phonemes(text: &str) -> String {
    let toks = tokenize(text);
    let mut out = String::new();
    let mut need_space = false;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Word(w) => {
                let clause_end = match toks.get(i + 1) {
                    None | Some(Tok::Punct(_)) | Some(Tok::Clause) => true,
                    _ => false,
                };
                let p = word(w, clause_end);
                if p.is_empty() {
                    continue;
                }
                if need_space {
                    out.push(' ');
                }
                out.push_str(&p);
                need_space = true;
            }
            Tok::Glue(w) => {
                // second half of a hyphenated word: no space
                let p = word(w, false);
                out.push_str(&p);
                need_space = true;
            }
            Tok::Num(s) => {
                let p = number_text(s);
                if p.is_empty() {
                    continue;
                }
                if need_space {
                    out.push(' ');
                }
                out.push_str(&p);
                need_space = true;
            }
            Tok::Punct(c) => {
                if out.is_empty() {
                    continue;
                }
                out.push(*c);
                need_space = true;
            }
            Tok::Clause => {}
        }
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// Tokens

#[derive(Debug, Clone)]
enum Tok {
    Word(String),
    Glue(String),
    Num(String),
    Punct(char),
    Clause,
}

fn is_deva_letter(c: char) -> bool {
    let u = c as u32;
    (0x0900..=0x097F).contains(&u) && !(0x0964..=0x096F).contains(&u)
}

fn tokenize(text: &str) -> Vec<Tok> {
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0x0966..=0x096F).contains(&u) {
                char::from_u32('0' as u32 + (u - 0x0966)).unwrap()
            } else {
                c
            }
        })
        .collect();
    let mut toks = Vec::new();
    let mut i = 0;
    let n = chars.len();
    let mut pending_rupee = false;
    while i < n {
        let c = chars[i];
        if is_deva_letter(c) || c == '\u{200C}' || c == '\u{200D}' {
            let st = i;
            while i < n && (is_deva_letter(chars[i]) || chars[i] == '\u{200C}' || chars[i] == '\u{200D}') {
                i += 1;
            }
            let w: String = chars[st..i].iter().filter(|c| !matches!(c, '\u{200C}' | '\u{200D}')).collect();
            let glue = st > 0 && chars[st - 1] == '-' && st >= 2 && is_deva_letter(chars[st - 2]);
            toks.push(if glue { Tok::Glue(w) } else { Tok::Word(w) });
        } else if c.is_ascii_digit() {
            let st = i;
            while i < n {
                if chars[i].is_ascii_digit() {
                    i += 1;
                } else if matches!(chars[i], ',' | '.' | ':') && i + 1 < n && chars[i + 1].is_ascii_digit() {
                    i += 1;
                } else {
                    break;
                }
            }
            toks.push(Tok::Num(chars[st..i].iter().collect()));
            if i < n && chars[i] == '%' {
                toks.push(Tok::Word("\u{1}प्रतिशत".to_string()));
                i += 1;
            }
            if pending_rupee {
                toks.push(Tok::Word("रुपये".to_string()));
                pending_rupee = false;
            }
        } else if c == '.' && i + 1 < n && chars[i + 1].is_ascii_digit() {
            // ".5": the point is said as a pause mark, then the digits
            toks.push(Tok::Punct('.'));
            i += 1;
        } else {
            match c {
                ',' | '.' | '!' | '?' | ';' | ':' => toks.push(Tok::Punct(c)),
                '।' | '॥' => toks.push(Tok::Clause),
                '%' => toks.push(Tok::Word("\u{1}प्रतिशत".to_string())),
                '₹' => pending_rupee = READ_RUPEE_SIGN,
                _ => {}
            }
            i += 1;
        }
    }
    toks
}

// ---------------------------------------------------------------------------------------------
// Letters

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VK {
    Schwa,
    AA,
    I,
    II,
    U,
    UU,
    E,
    AI,
    O,
    AU,
    AO,
    /// final "-अय" (समय, विषय): said ɛj
    EJ,
}

#[derive(Clone, Copy, Debug)]
struct Vow {
    k: VK,
    indep: bool,
    /// 0 none, 1 anusvara, 2 chandrabindu
    nasal: u8,
    visarga: bool,
    /// -1 not set, 0 none, 3 secondary, 4 primary
    stress: i8,
    deleted: bool,
    /// kept final schwa of a one-letter word ("न"): always ə
    weak: bool,
}

#[derive(Clone, Copy, Debug)]
enum It {
    C { ph: &'static str, joined: bool, silent: bool },
    V(Vow),
}

fn consonant(c: char) -> Option<&'static str> {
    Some(match c {
        'क' => "k",
        'ख' => "kʰ",
        'ग' => "ɡ",
        'घ' => "ɡʰ",
        'ङ' => "ŋ",
        'च' => "c",
        'छ' => "cʰ",
        'ज' => "ɟ",
        'झ' => "ɟʰ",
        'ञ' => "ɲ",
        'ट' => "ʈ",
        'ठ' => "ʈʰ",
        'ड' => "ɖ",
        'ढ' => "ɖʰ",
        'ण' => "ɳ",
        'त' => "t",
        'थ' => "tʰ",
        'द' => "d",
        'ध' => "dʰ",
        'न' | 'ऩ' => "n",
        'प' => "p",
        'फ' => "pʰ",
        'ब' => "b",
        'भ' => "bʰ",
        'म' => "m",
        'य' | '\u{095F}' => "j",
        'र' | 'ऱ' => "ɾ",
        'ल' | 'ळ' | 'ऴ' => "l",
        'व' => "ʋ",
        'श' => "ʃ",
        'ष' => "ʂ",
        'स' => "s",
        'ह' => "h",
        '\u{0958}' => "q",
        '\u{0959}' => "x",
        '\u{095A}' => "ɣ",
        '\u{095B}' => "z",
        '\u{095C}' => "r.",
        '\u{095D}' => "r.h",
        '\u{095E}' => "f",
        _ => return None,
    })
}

fn with_nukta(ph: &'static str) -> &'static str {
    match ph {
        "k" => "q",
        "kʰ" => "x",
        "ɡ" => "ɣ",
        "ɟ" => "z",
        "ɟʰ" => "z",
        "ɖ" => "r.",
        "ɖʰ" => "r.h",
        "pʰ" => "f",
        other => other,
    }
}

fn vowel_letter(c: char) -> Option<VK> {
    Some(match c {
        'अ' => VK::Schwa,
        'आ' => VK::AA,
        'इ' => VK::I,
        'ई' => VK::II,
        'उ' => VK::U,
        'ऊ' => VK::UU,
        'ए' | 'ऎ' => VK::E,
        'ऐ' | 'ऍ' => VK::AI,
        'ओ' | 'ऒ' => VK::O,
        'औ' => VK::AU,
        'ऑ' => VK::AO,
        _ => return None,
    })
}

fn vowel_sign(c: char) -> Option<VK> {
    Some(match c {
        'ा' => VK::AA,
        'ि' => VK::I,
        'ी' => VK::II,
        'ु' => VK::U,
        'ू' => VK::UU,
        'े' | 'ॆ' => VK::E,
        'ै' | 'ॅ' => VK::AI,
        'ो' | 'ॊ' => VK::O,
        'ौ' => VK::AU,
        'ॉ' => VK::AO,
        _ => return None,
    })
}

fn vow(k: VK, indep: bool) -> It {
    It::V(Vow { k, indep, nasal: 0, visarga: false, stress: -1, deleted: false, weak: false })
}

fn parse(w: &str) -> Vec<It> {
    let mut items: Vec<It> = Vec::new();
    let mut pending = false; // last consonant still waiting for its vowel
    let chars: Vec<char> = w.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\u{093C}' {
            // nukta on the last consonant
            if let Some(It::C { ph, .. }) = items.last_mut() {
                *ph = with_nukta(ph);
            }
            i += 1;
            continue;
        }
        if c == '्' {
            pending = false;
            if let Some(It::C { joined, .. }) = items.last_mut() {
                *joined = true;
            }
            i += 1;
            continue;
        }
        if let Some(k) = vowel_sign(c) {
            if pending {
                items.push(vow(k, false));
                pending = false;
            }
            i += 1;
            continue;
        }
        if c == 'ृ' || c == 'ॄ' {
            if pending {
                if let Some(It::C { joined, .. }) = items.last_mut() {
                    *joined = true;
                }
                items.push(It::C { ph: "ɾ", joined: false, silent: false });
                items.push(vow(VK::I, false));
                pending = false;
            }
            i += 1;
            continue;
        }
        // anything else closes a pending inherent vowel
        if pending {
            items.push(vow(VK::Schwa, false));
            pending = false;
        }
        if let Some(ph) = consonant(c) {
            items.push(It::C { ph, joined: false, silent: false });
            pending = true;
        } else if let Some(k) = vowel_letter(c) {
            items.push(vow(k, true));
        } else if c == 'ऋ' || c == 'ॠ' {
            items.push(It::C { ph: "ɾ", joined: false, silent: false });
            items.push(vow(VK::I, false));
        } else if c == 'ं' || c == 'ँ' || c == 'ः' {
            if let Some(It::V(v)) = items.last_mut() {
                if c == 'ः' {
                    v.visarga = true;
                } else if v.nasal == 0 {
                    v.nasal = if c == 'ं' { 1 } else { 2 };
                }
            }
        }
        i += 1;
    }
    if pending {
        items.push(vow(VK::Schwa, false));
    }
    // a join flag only counts when another consonant follows
    for j in 0..items.len() {
        let next_is_c = matches!(items.get(j + 1), Some(It::C { .. }));
        if let It::C { joined, .. } = &mut items[j] {
            if !next_is_c {
                *joined = false;
            }
        }
    }
    items
}

// ---------------------------------------------------------------------------------------------
// Words

/// Words Hindi says without stress (postpositions, "to be", a few pronouns).
const UNSTRESSED: &[&str] = &[
    "का", "की", "के", "को", "से", "में", "है", "हैं", "हूँ", "हूं", "हो", "था", "थी", "थे", "थीं",
    "मैं", "ये", "वो", "वे", "और", "क्या",
];

/// Words that keep only a light (secondary) stress: pronouns and helpers.
const LIGHT: &[&str] = &[
    "हम", "तुम", "आप", "वह", "यह", "मेरा", "मेरी", "मेरे", "तेरा", "तेरी", "तेरे", "हमारा",
    "हमारी", "हमारे", "तुम्हारा", "तुम्हारी", "तुम्हारे", "आपका", "आपकी", "आपके", "आपको",
    "उसका", "उसकी", "उसके", "उनका", "उनकी", "उनके", "इसका", "इनका", "रहा", "रही", "रहे",
    "तक", "मुझे", "तुझे", "तुम्हें", "इन्हें", "अगर", "यदि",
];

fn word(w: &str, clause_end: bool) -> String {
    if let Some(rest) = w.strip_prefix('\u{1}') {
        // "प्रतिशत" for %, said with the stress on ति
        return say(rest, Some(1));
    }
    let mut items = parse(&w);
    if items.is_empty() {
        return String::new();
    }
    let unstressed = UNSTRESSED.contains(&w) && !(clause_end && w == "में");
    let light = LIGHT.contains(&w);
    pronounce(&mut items, None, unstressed, light, false)
}

fn vowel_idx(items: &[It]) -> Vec<usize> {
    items.iter().enumerate().filter(|(_, it)| matches!(it, It::V(_))).map(|(i, _)| i).collect()
}

fn is_plain_inherent(it: &It) -> bool {
    matches!(it, It::V(v) if v.k == VK::Schwa && !v.indep && v.nasal == 0 && !v.visarga)
}

fn cons_ph(it: &It) -> Option<&'static str> {
    match it {
        It::C { ph, .. } => Some(ph),
        _ => None,
    }
}

fn is_nasal_cons(ph: &str) -> bool {
    matches!(ph, "n" | "m" | "ɳ" | "ŋ" | "ɲ")
}

/// Does a nasal sign on this vowel come out as a consonant (n, m, ŋ ...)?
fn nasal_is_consonant(v: &Vow, last: bool) -> bool {
    match v.nasal {
        0 => false,
        1 => (v.k == VK::Schwa) || (v.indep && matches!(v.k, VK::U | VK::II | VK::UU)),
        _ => {
            if v.k == VK::E {
                false
            } else if v.k == VK::Schwa || v.indep {
                !(v.indep && last && v.k != VK::Schwa)
            } else {
                !last
            }
        }
    }
}

fn is_long(k: VK) -> bool {
    matches!(k, VK::AA | VK::II | VK::UU | VK::E | VK::AI | VK::O | VK::AU)
}

/// Turns parsed letters into phonemes. `force` puts the primary stress on that vowel.
fn pronounce(
    items: &mut Vec<It>,
    force: Option<usize>,
    unstressed: bool,
    light: bool,
    keep_schwas: bool,
) -> String {
    // 1. final "-अय" (समय, विषय, हिमालय): the य becomes ɛj
    let n = items.len();
    if n >= 4 {
        if let (It::C { ph: "j", .. }, true, true) =
            (&items[n - 2], is_plain_inherent(&items[n - 1]), is_plain_inherent(&items[n - 3]))
        {
            if matches!(items[n - 4], It::C { .. }) {
                if let It::C { silent, .. } = &mut items[n - 2] {
                    *silent = true;
                }
                if let It::V(v) = &mut items[n - 1] {
                    v.k = VK::EJ;
                }
            }
        }
    }
    // final ए/एँ after आ (बाएँ, जाएँ, शुभकामनाएँ) with a nasal sign: said as j
    let n = items.len();
    if n >= 2 {
        if let (It::V(prev), It::V(last)) = (items[n - 2], items[n - 1]) {
            if last.indep && last.k == VK::E && last.nasal > 0 && prev.k == VK::AA {
                items[n - 1] = It::C { ph: "j", joined: false, silent: false };
            } else if last.indep && last.k == VK::O && last.nasal > 0 && prev.k == VK::AA {
                items[n - 1] = It::C { ph: "w", joined: false, silent: false };
            }
        }
    }

    // 2. word-final schwa
    let vix = vowel_idx(items);
    let n = items.len();
    if let Some(&last) = vix.last() {
        if last == n - 1 && is_plain_inherent(&items[last]) {
            if vix.len() == 1 {
                if let It::V(v) = &mut items[last] {
                    v.weak = true;
                }
            } else {
                // a final cluster ending in य, र, म, न, ल keeps its schwa (सत्य, पत्र, आत्म, रत्न, शुक्ल)
                let keep = if n >= 3 {
                    match (cons_ph(&items[n - 3]), cons_ph(&items[n - 2])) {
                        (Some(c1), Some(c2)) => match c2 {
                            "j" => true,
                            "ɾ" => true,
                            "m" | "n" | "l" => c1 != "ɾ" && !is_nasal_cons(c1),
                            _ => false,
                        },
                        _ => false,
                    }
                } else {
                    false
                };
                if !keep {
                    items.remove(last);
                }
            }
        }
    }

    // 3. syllable weights
    let vix = vowel_idx(items);
    let nv = vix.len();
    if nv == 0 {
        return render(items);
    }
    let mut weight = vec![0i32; nv];
    for (s, &i) in vix.iter().enumerate() {
        let v = match items[i] {
            It::V(v) => v,
            _ => unreachable!(),
        };
        let lastv = s + 1 == nv;
        let mut w = if (is_long(v.k) && !(v.indep && v.k == VK::UU))
            || (v.nasal > 0 && v.k != VK::Schwa && !(v.indep && v.k == VK::UU))
        {
            1
        } else {
            0
        };
        let end = if lastv { items.len() } else { vix[s + 1] };
        let mut cons = (i + 1..end).filter(|&j| matches!(items[j], It::C { silent: false, .. })).count();
        if nasal_is_consonant(&v, i + 1 == items.len()) {
            cons += 1;
        }
        if v.visarga {
            cons += 1;
        }
        if lastv {
            w += cons.min(2) as i32;
        } else if cons >= 2 {
            w += 1;
        }
        weight[s] = w;
    }

    // 4. primary stress: last heaviest syllable before the final one
    let mut stress = vec![-1i8; nv];
    let primary = if let Some(f) = force {
        f.min(nv - 1)
    } else if nv == 1 {
        0
    } else {
        let mut maxw = 0;
        let mut at = 0;
        for s in 0..nv - 1 {
            if weight[s] >= maxw {
                maxw = weight[s];
                at = s;
            }
        }
        if weight[nv - 1] >= 2 && maxw < 2 {
            nv - 1
        } else if maxw <= 0 {
            0
        } else {
            at
        }
    };
    stress[primary] = 4;
    // secondary stress on syllables between two unstressed ones
    for s in 0..nv {
        if stress[s] >= 0 {
            continue;
        }
        let prev = if s == 0 { 0 } else { stress[s - 1] };
        let next = if s + 1 < nv { stress[s + 1] } else { 0 };
        if prev <= 1 && next <= 1 && !(force.is_some() && s < primary) {
            stress[s] = 3;
        }
    }
    for s in 0..nv {
        if stress[s] < 0 {
            stress[s] = 0;
        }
        if unstressed {
            stress[s] = 0;
        } else if light && stress[s] == 4 {
            stress[s] = 3;
        }
        if let It::V(v) = &mut items[vix[s]] {
            v.stress = stress[s];
        }
    }

    // 5. medial schwa deletion: V C _ C V, where the next vowel is not a schwa
    for s in 1..nv.saturating_sub(1) {
        let i = vix[s];
        if keep_schwas || !is_plain_inherent(&items[i]) {
            continue;
        }
        if let It::V(v) = items[i] {
            if v.stress == 4 {
                continue;
            }
        }
        if i < 2 || i + 1 >= items.len() {
            continue;
        }
        if i + 2 >= items.len() && !matches!(items[i + 1], It::V(_)) {
            continue;
        }
        let prev_c = match items[i - 1] {
            It::C { ph, silent: false, .. } => ph,
            _ => continue,
        };
        if prev_c == "h" || prev_c == "r.h" {
            continue;
        }
        let pv = match items[i - 2] {
            It::V(v) => v,
            _ => continue,
        };
        if nasal_is_consonant(&pv, false) || pv.visarga {
            continue;
        }
        let before_vowel = matches!(items[i + 1], It::V(nv1) if nv1.indep && nv1.k != VK::Schwa);
        if !before_vowel {
            if !matches!(items[i + 1], It::C { .. }) {
                continue;
            }
            // the next said vowel, after one consonant or a cluster
            let mut j = i + 1;
            while j < items.len() && matches!(items[j], It::C { .. }) {
                j += 1;
            }
            match items.get(j) {
                Some(It::V(nv2)) if nv2.k != VK::Schwa && (j == i + 2 || CLUSTER_DELETE) => {}
                _ => continue,
            }
        }
        if let It::V(v) = &mut items[i] {
            v.deleted = true;
        }
    }

    render(items)
}

fn place_nasal(next: Option<&str>) -> &'static str {
    let p = match next {
        Some(p) => p,
        None => return "n",
    };
    let b = p.trim_end_matches('ʰ');
    match b {
        "k" | "ɡ" | "q" | "x" | "ɣ" => "ŋ",
        "c" | "ɟ" | "j" => "ɲ",
        "ʈ" | "ɖ" => "ɳ",
        "p" | "b" | "m" => "m",
        _ => "n",
    }
}

fn render(items: &[It]) -> String {
    let mut out = String::new();
    let n = items.len();
    // index of the last vowel that is still said
    let last_v = items.iter().rposition(|it| matches!(it, It::V(v) if !v.deleted));
    let mut skip_next = false;
    for i in 0..n {
        match items[i] {
            It::C { ph, joined, silent } => {
                if silent {
                    continue;
                }
                if skip_next {
                    skip_next = false;
                    continue;
                }
                // next consonant directly after (written conjunct)
                let next = if joined {
                    match items.get(i + 1) {
                        Some(It::C { ph: p2, .. }) => Some(*p2),
                        _ => None,
                    }
                } else {
                    None
                };
                let prev_joined_k = i > 0 && matches!(items[i - 1], It::C { ph: "k", joined: true, .. });
                if let Some(p2) = next {
                    // ज्ञ
                    if ph == "ɟ" && p2 == "ɲ" {
                        out.push_str("ɡj");
                        skip_next = true;
                        continue;
                    }
                    if ph == "ɾ" {
                        let soft = matches!(
                            p2,
                            "m" | "n" | "ɳ" | "j" | "s" | "ʃ" | "ʂ" | "f" | "z" | "ʋ" | "l"
                        );
                        out.push_str(if soft { "r" } else { "ɾ" });
                        continue;
                    }
                    let b1 = ph;
                    let b2 = p2.trim_end_matches('ʰ');
                    if b1 == b2 {
                        let asp = p2 != b2;
                        let s: String = match (b1, asp) {
                            ("k" | "ɡ" | "c" | "ɟ" | "t" | "d" | "p", false) => format!("{}ː", b1),
                            ("t" | "d" | "p", true) => format!("{}ː", p2),
                            ("k" | "ɡ" | "b", true) => format!("{}{}", b1, p2),
                            (_, true) => format!("{}{}", p2, p2),
                            _ => format!("{}{}", b1, b1),
                        };
                        out.push_str(&s);
                        skip_next = true;
                        continue;
                    }
                    if p2 == "j" && ph == "ʈ" {
                        out.push_str("ʈʈ");
                        continue;
                    }
                    if p2 == "j" && matches!(ph, "k" | "p" | "t") {
                        out.push_str(ph);
                        out.push('ː');
                        continue;
                    }
                }
                if ph == "ʂ" && prev_joined_k {
                    out.push('ʃ');
                    continue;
                }
                if ph == "ɲ" && i > 0 && matches!(items[i - 1], It::C { ph: "ɟ", joined: true, .. }) {
                    out.push('j');
                    continue;
                }
                out.push_str(ph);
            }
            It::V(v) => {
                if v.deleted {
                    continue;
                }
                let is_last = Some(i) == last_v;
                let word_end = i + 1 == n;
                match v.stress {
                    4 => out.push('ˈ'),
                    3 => out.push('ˌ'),
                    _ => {}
                }
                let next_c = items[i + 1..].iter().find_map(|it| match it {
                    It::C { ph, silent: false, .. } => Some(*ph),
                    _ => None,
                });
                let closed = items[i + 1..].iter().any(|it| matches!(it, It::C { silent: false, .. }))
                    || v.nasal > 0;
                let base = match v.k {
                    VK::Schwa => {
                        if v.indep || (v.stress == 4 && !v.weak) {
                            "ʌ"
                        } else {
                            "ə"
                        }
                    }
                    VK::AA => "aː",
                    VK::I => "ɪ",
                    VK::II => {
                        if v.stress >= 3 && (!is_last || closed) {
                            "iː"
                        } else {
                            "i"
                        }
                    }
                    VK::U => "ʊ",
                    VK::UU => {
                        if v.indep {
                            "u"
                        } else {
                            "uː"
                        }
                    }
                    VK::E => "eː",
                    VK::AI => "ɛː",
                    VK::O => "oː",
                    VK::AU => "ɔː",
                    VK::AO => "ɔ",
                    VK::EJ => "ɛj",
                };
                let nasal_vowel = |k: VK| -> &'static str {
                    match k {
                        VK::AA => "a\u{303}",
                        VK::I | VK::II => "i\u{303}",
                        VK::U | VK::UU => "u\u{303}",
                        VK::E => "e\u{303}ː",
                        VK::AI => "ɛ\u{303}",
                        VK::O => "o\u{303}",
                        VK::AU | VK::AO => "ɔ\u{303}",
                        _ => "ə\u{303}",
                    }
                };
                match v.nasal {
                    0 => out.push_str(base),
                    1 => {
                        if nasal_is_consonant(&v, word_end) {
                            out.push_str(base);
                            out.push_str(place_nasal(next_c));
                        } else if v.indep && v.k == VK::II {
                            out.push_str(base);
                            out.push('n');
                        } else {
                            out.push_str(nasal_vowel(v.k));
                        }
                    }
                    _ => {
                        if v.k == VK::E {
                            out.push_str("e\u{303}ː");
                        } else if v.k == VK::Schwa || (v.indep && !word_end) {
                            out.push_str(base);
                            out.push('n');
                        } else {
                            out.push_str(nasal_vowel(v.k));
                            if !word_end {
                                out.push('n');
                            }
                        }
                    }
                }
                if v.visarga {
                    out.push('h');
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Numbers

/// Hindi number names 0-99 (they are irregular). Marks after a name: `@N` puts the stress on
/// syllable N, `+w` says व as w (इक्यावन), `+k` keeps every medial schwa (इक्यानबे). A few are
/// spelled as said (अरतीस, पच्पन) so the general rules give the spoken form.
const UNITS: [&str; 100] = [
    "शून्य", "एक", "दो", "तीन", "चार", "पांच", "छह", "सात", "आठ", "नौ",
    "दस", "ग्यारह", "बारह", "तेरह", "चौदह", "पंद्रह", "सोलह", "सत्रह", "अठारह", "उन्निस@1",
    "बीस", "इक्कीस", "बाईस@0", "तेईस@0", "चौबीस@0", "पच्चीस@0", "छब्बीस", "सत्ताईस@1", "अत्थाईस@1+a", "उन्तीस@0",
    "तीस", "इकतीस", "बत्तीस@0", "तैंतीस@0", "चौंतीस@0", "पैंतीस@0", "छत्तीस@0", "सैंतीस@0", "अर्तीस@0", "उनतालीस@2",
    "चालीस@0", "इकतालीस@2", "बयालीस@1", "तैंतालीस@1", "चौवालीस@1", "पैंतालीस@1", "छियालीस@1", "सैंतालीस@1", "अरतालीस@2", "उन्चास@0",
    "पचास", "इकयावन+w", "बावन+w", "तिरेपन@0", "चौवन+w", "पच्पन", "छप्पन", "सतावन+w", "अट्ठावन+w+a", "उन्सठ",
    "साठ", "इक्सठ", "बासठ", "तिरेसठ@0", "चौंसठ", "पैंसठ", "छियासठ", "सड़्सठ", "अड़्सठ", "उनह्त्तर@0",
    "सत्तर", "इक्हत्तर@0", "बहत्तर@0", "तिहत्तर@0", "चौहत्तर", "पच्हत्तर", "छिहत्तर", "सत्हत्तर", "अत्हत्तर", "उनासी",
    "अस्सी", "इकयासी", "बयासी", "तिरासी", "चौरासी", "पचासी", "छियासी", "सत्तासी", "अत्थासी+a", "नवासी+w",
    "नब्बे", "इक्यानबे+k", "बानबे+k", "तिरानबे+k", "चौरानबे+k", "पन्चानबे+k", "छियानबे+k", "सत्तानबे+k", "अत्थानबे+k", "निञ्यानबे+k",
];

fn say(w: &str, force: Option<usize>) -> String {
    let mut items = parse(w);
    pronounce(&mut items, force, false, false, false)
}

fn under100(n: usize) -> String {
    let mut w = UNITS[n];
    let (mut force, mut wv, mut keep, mut open_a) = (None, false, false, false);
    loop {
        if let Some(p) = w.rfind(['@', '+']) {
            let tag = &w[p + 1..];
            match tag {
                "w" => wv = true,
                "k" => keep = true,
                "a" => open_a = true,
                _ => force = tag.parse().ok(),
            }
            w = &w[..p];
        } else {
            break;
        }
    }
    let mut items = parse(w);
    let mut s = pronounce(&mut items, force, false, false, keep);
    if wv {
        s = s.replace('ʋ', "w");
    }
    if open_a {
        s = s.replacen('ʌ', "a", 1);
    }
    if n > 20 && n != 30 && s.ends_with("iːs") {
        s.truncate(s.len() - "iːs".len());
        s.push_str("is");
    }
    s
}

/// Text of a digit run such as "1,250", "3.5", "14:30" or "007".
fn number_text(s: &str) -> String {
    let mut out = String::new();
    let mut group = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            group.push(c);
        } else {
            out.push_str(&digits_group(&group));
            out.push(c);
            group.clear();
        }
    }
    out.push_str(&digits_group(&group));
    out
}

fn digits_group(g: &str) -> String {
    if g.is_empty() {
        return String::new();
    }
    if g.len() > 1 && g.starts_with('0') {
        // leading zeros are said one by one
        let rest = &g[1..];
        let sep = if g.len() == 2 { " " } else { "" };
        return format!("{}{}{}", under100(0), sep, digits_group(rest));
    }
    if g.len() > 11 {
        return g.chars().map(|c| under100(c as usize - '0' as usize)).collect::<Vec<_>>().join(" ");
    }
    let n: u64 = g.parse().unwrap_or(0);
    integer(n)
}

fn integer(n: u64) -> String {
    if n < 100 {
        return under100(n as usize);
    }
    let mut parts: Vec<String> = Vec::new();
    let mut rest = n;
    let scales: [(u64, &str, Option<usize>, bool); 4] = [
        (1_000_000_000, "अरब", None, true),
        (10_000_000, "करोड़", None, false),
        (100_000, "लाख", None, true),
        (1_000, "हजार", Some(0), true),
    ];
    for (size, name, f, stressed_start) in scales {
        if rest >= size {
            let q = rest / size;
            rest %= size;
            let mut head = if q < 100 { under100(q as usize) } else { integer(q) };
            if stressed_start {
                // a stressed word follows: the count loses its last light stress
                if let Some(p) = head.rfind('ˌ') {
                    head.remove(p);
                }
            }
            parts.push(head);
            parts.push(say(name, f));
        }
    }
    if rest >= 100 {
        let h = (rest / 100) as usize;
        rest %= 100;
        let mut d = under100(h);
        if d.ends_with('ɾ') {
            d.pop();
            d.push('r');
        }
        parts.push(format!("{}{}", d, say("सौ", None)));
    }
    if rest > 0 {
        parts.push(under100(rest as usize));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::phonemes;

    #[test]
    fn schwa_deletion() {
        assert_eq!(phonemes("कमला"), "kˈʌmlˌaː");
        assert_eq!(phonemes("समझना"), "sˈʌməɟʰnaː");
        assert_eq!(phonemes("कमल"), "kˈʌməl");
    }

    #[test]
    fn nasals() {
        assert_eq!(phonemes("संदेश"), "səndˈeːʃ");
        assert_eq!(phonemes("हिंदी"), "hˈi\u{303}di");
        assert_eq!(phonemes("पाँच"), "pˈa\u{303}nc");
    }

    #[test]
    fn numbers_and_punctuation() {
        assert_eq!(phonemes("25"), "pˈʌcːis");
        assert_eq!(phonemes("ठीक है, चलो।"), "ʈʰˈiːk hɛː, cˈʌloː");
    }
}

//! Japanese text to Kokoro phonemes.
//!
//! Kokoro's Japanese voices learned the phonemes of misaki 0.9.4's `JAG2P()` (the cutlet version):
//! MeCab splits the sentence into words with UniDic 3.1.0, each word's reading comes from UniDic,
//! and cutlet's kana table turns the reading into phonemes. This file does the same steps:
//!
//! 1. Clean the text as cutlet does (full-width letters and digits to half-width, half-width kana
//!    to full-width) and read each run of digits as kana (misaki's `num2kana`).
//! 2. Split it into words with MeCab's method (the cheapest path through all the words the
//!    dictionary knows at each point), using `ja.dic`: 520,000 of UniDic's 879,000 entries (every
//!    entry MeCab used on 100 MB of Tatoeba, Wikinews and Wikipedia text, then the cheapest of the
//!    rest), and MeCab's word-to-word cost table shrunk from 15,626 x 15,388 to 512 x 512 groups.
//! 3. Join words that misaki's word list knows, and turn kana into phonemes with cutlet's table
//!    and its rules for ん and っ.
//!
//! Data: `ja.dic` (9.1 MB, 4.1 MB gzipped) is built from UniDic 3.1.0 (BSD licence, the UniDic
//! Consortium) by `projord-ai/training/pronounce/ja/build_data.py`, and carries misaki's `ja_words.txt`
//! (Apache 2.0). The kana table and number reading follow misaki's `cutlet.py` (MIT, from cutlet)
//! and `num2kana.py` (MIT).
//!
//! Measured against misaki (phoneme error after dropping symbols Kokoro doesn't know):
//! 320 assistant sentences in `projord-ai/training/pronounce/ja`: 0.00%, all exact; 2,000 Tatoeba, Wikinews
//! and Wikipedia sentences: 0.06%, 98.7% exact; 1,000 sentences from Wikipedia articles not used
//! to pick the words: 0.17%, 91.4% exact. The misses are rare words and names that fall back to
//! MeCab's unknown-word guesses, or small cost differences that change where a word splits.
//! One deliberate difference: numbers over nine digits are read digit by digit, where misaki
//! would say an English error message.

use std::collections::HashMap;
use std::path::Path;

/// The Japanese dictionary, loaded once from a language pack folder.
pub struct Japanese {
    nl: usize,
    conn: Vec<i16>,
    bos_rc: u16,
    eos_lc: u16,
    unk: Vec<Vec<(u16, u16, i16)>>,
    soff: Vec<u32>,
    estart: Vec<u32>,
    ents: Vec<u64>,
    sblob: Vec<u8>,
    pblob: Vec<u8>,
    words: Vec<u8>,
    word_starts: Vec<u32>,
    kana: HashMap<&'static str, &'static str>,
}

struct Node {
    rc: u16,
    total: i64,
    prev: usize,
    surface: (usize, usize),
    hira: String,
    unk: bool,
    ctype: u8,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.p + n > self.b.len() {
            return Err("ja.dic is cut short".into());
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
}

/// Undoes the build script's front coding: each item is (bytes shared with the one before,
/// length of the rest, the rest). Returns the items back to back and where each starts.
fn unfront(b: &[u8], n: usize) -> Result<(Vec<u8>, Vec<u32>), String> {
    let mut out: Vec<u8> = Vec::with_capacity(b.len() * 2);
    let mut starts = Vec::with_capacity(n + 1);
    let (mut p, mut prev) = (0usize, 0usize);
    for _ in 0..n {
        if p + 2 > b.len() {
            return Err("ja.dic: word table is cut short".into());
        }
        let (keep, rest) = (b[p] as usize, b[p + 1] as usize);
        p += 2;
        if keep > out.len() - prev || p + rest > b.len() {
            return Err("ja.dic: word table is damaged".into());
        }
        let start = out.len();
        out.extend_from_within(prev..prev + keep);
        out.extend_from_slice(&b[p..p + rest]);
        p += rest;
        starts.push(start as u32);
        prev = start;
    }
    starts.push(out.len() as u32);
    Ok((out, starts))
}

const SPACE: u8 = 1;
const SYMBOL: u8 = 3;
const HIRAGANA: u8 = 6;
const KATAKANA: u8 = 7;
// MeCab's settings in UniDic's char.def: (invoke always, group a run, longest unknown length)
const CAT_RULES: [(bool, bool, usize); 11] = [
    (false, true, 0),
    (false, true, 0),
    (false, false, 2),
    (true, true, 0),
    (true, true, 0),
    (true, true, 0),
    (false, true, 2),
    (true, true, 2),
    (false, true, 0),
    (true, true, 0),
    (true, true, 0),
];

fn char_info(c: char) -> (u8, u16) {
    let o = c as u32;
    let mut r = (0u8, 1u16);
    for &(a, b, d, m) in CHAR_DEF {
        if a <= o && o <= b {
            r = (d, m);
        }
    }
    r
}

impl Japanese {
    /// Reads `ja.dic` from `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(dir.join("ja.dic")).map_err(|e| format!("ja.dic: {e}"))?;
        let mut r = Reader { b: &bytes, p: 0 };
        if r.take(4)? != b"PJA3" {
            return Err("ja.dic: not a Panoram Japanese dictionary".into());
        }
        let nr = r.u32()? as usize;
        let nl = r.u32()? as usize;
        let bos_rc = r.u16()?;
        let eos_lc = r.u16()?;
        let conn = r.take(nr * nl * 2)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        let nunk = r.u32()? as usize;
        let mut unk = vec![Vec::new(); 11];
        for _ in 0..nunk {
            let b = r.take(8)?;
            let cat = b[0] as usize;
            if cat < 11 {
                unk[cat].push((
                    u16::from_le_bytes([b[2], b[3]]),
                    u16::from_le_bytes([b[4], b[5]]),
                    i16::from_le_bytes([b[6], b[7]]),
                ));
            }
        }
        let nsurf = r.u32()? as usize;
        let nent = r.u32()? as usize;
        let slen = r.u32()? as usize;
        let plen = r.u32()? as usize;
        let nwords = r.u32()? as usize;
        let wlen = r.u32()? as usize;
        let counts = r.take(nsurf)?;
        let mut estart = Vec::with_capacity(nsurf + 1);
        let mut e = 0u32;
        for &c in counts {
            estart.push(e);
            e += c as u32;
        }
        estart.push(e);
        if e as usize != nent {
            return Err("ja.dic: tables don't agree".into());
        }
        let ents = r.take(nent * 8)?.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        let (sblob, soff) = unfront(r.take(slen)?, nsurf)?;
        let pblob = r.take(plen)?.to_vec();
        let (words, word_starts) = unfront(r.take(wlen)?, nwords)?;
        Ok(Japanese {
            nl,
            conn,
            bos_rc,
            eos_lc,
            unk,
            soff,
            estart,
            ents,
            sblob,
            pblob,
            words,
            word_starts,
            kana: KANA.iter().copied().collect(),
        })
    }

    /// Phonemes for a run of Japanese text (kana, kanji, digits, spaces, punctuation).
    pub fn phonemes(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let text = normalize(text);
        let chars: Vec<char> = text.chars().collect();
        let nodes = self.tokenize(&text, &chars);
        // cutlet: known words are read from their reading; unknown katakana like hiragana
        let words: Vec<(String, String, u8)> = nodes
            .into_iter()
            .map(|n| {
                let s: String = chars[n.surface.0..n.surface.1].iter().collect();
                let ct = if n.ctype == KATAKANA || !n.unk { HIRAGANA } else { n.ctype };
                (s, n.hira, ct)
            })
            .collect();
        self.romaji(words)
    }

    /// misaki's word list, sorted by bytes.
    fn known_word(&self, w: &str) -> bool {
        let n = self.word_starts.len() - 1;
        let word = |i: usize| &self.words[self.word_starts[i] as usize..self.word_starts[i + 1] as usize];
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if word(mid) < w.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo < n && word(lo) == w.as_bytes()
    }

    fn surface(&self, i: usize) -> &[u8] {
        &self.sblob[self.soff[i] as usize..self.soff[i + 1] as usize]
    }

    fn find(&self, key: &[u8]) -> (usize, bool) {
        let n = self.soff.len() - 1;
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.surface(mid) < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (lo, lo < n && self.surface(lo) == key)
    }

    fn pron(&self, off: usize, len: usize) -> String {
        let b = &self.pblob[off..off + len];
        let mut s = String::new();
        let mut i = 0;
        while i < b.len() {
            let x = b[i];
            i += 1;
            match x {
                0..=0x7F => s.push(x as char),
                0x80..=0xDF => s.push(char::from_u32(0x3040 + (x as u32 - 0x80)).unwrap_or(' ')),
                0xE0 => s.push('ー'),
                0xE1..=0xE4 => s.push(char::from_u32(0x30F7 + (x as u32 - 0xE1)).unwrap_or(' ')),
                _ => {
                    let w = match b.get(i) {
                        Some(&c) if c >= 0xF0 => 4,
                        Some(&c) if c >= 0xE0 => 3,
                        Some(&c) if c >= 0xC0 => 2,
                        _ => 1,
                    };
                    let e = (i + w).min(b.len());
                    s.push_str(&String::from_utf8_lossy(&b[i..e]));
                    i = e;
                }
            }
        }
        s
    }

    fn cost(&self, rc: u16, lc: u16) -> i64 {
        self.conn[rc as usize * self.nl + lc as usize] as i64
    }

    /// MeCab's lattice search: every dictionary word (and MeCab's unknown-word guesses) starting
    /// at each point, keeping the cheapest path of word costs plus word-to-word costs.
    fn tokenize(&self, text: &str, chars: &[char]) -> Vec<Node> {
        let n = chars.len();
        let mut boff = Vec::with_capacity(n + 1);
        let mut o = 0;
        for c in chars {
            boff.push(o);
            o += c.len_utf8();
        }
        boff.push(o);
        let tb = text.as_bytes();
        let mut nodes: Vec<Node> = vec![Node {
            rc: self.bos_rc,
            total: 0,
            prev: usize::MAX,
            surface: (0, 0),
            hira: String::new(),
            unk: false,
            ctype: 0,
        }];
        let mut ends: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        ends[0].push(0);
        // candidates: (end, lc, rc, cost, hira, unk, ctype)
        let mut cands: Vec<(usize, u16, u16, i16, String, bool, u8)> = Vec::new();
        for i in 0..n {
            if ends[i].is_empty() {
                continue;
            }
            let mut j = i;
            while j < n && char_info(chars[j]).0 == SPACE {
                j += 1;
            }
            if j >= n {
                let carried = ends[i].clone();
                ends[n].extend(carried);
                continue;
            }
            cands.clear();
            let (ct, mask) = char_info(chars[j]);
            // dictionary words starting at j
            let mut k = j + 1;
            while k <= n {
                let key = &tb[boff[j]..boff[k]];
                let (idx, hit) = self.find(key);
                if hit {
                    for e in self.estart[idx] as usize..self.estart[idx + 1] as usize {
                        let v = self.ents[e];
                        let lc = (v & 511) as u16;
                        let rc = (v >> 9 & 511) as u16;
                        let c = ((v >> 18 & 0xFFFF) as i32 - 32768) as i16;
                        let len = (v >> 34 & 63) as usize;
                        let hira = if len == 63 {
                            kata2hira(&text[boff[j]..boff[k]])
                        } else {
                            self.pron((v >> 40) as usize, len)
                        };
                        cands.push((k, lc, rc, c, hira, false, ct));
                    }
                }
                let more = idx + usize::from(hit) < self.soff.len() - 1 && self.surface(idx + usize::from(hit)).starts_with(key);
                if !more {
                    break;
                }
                k += 1;
            }
            let (invoke, group, length) = CAT_RULES[ct as usize];
            if cands.is_empty() || invoke {
                let add = |e: usize, cands: &mut Vec<(usize, u16, u16, i16, String, bool, u8)>| {
                    let s: String = chars[j..e].iter().collect();
                    for &(lc, rc, c) in &self.unk[ct as usize] {
                        cands.push((e, lc, rc, c, kata2hira(&s), true, ct));
                    }
                };
                let mut group_end = usize::MAX;
                if group {
                    let (mut p, mut cm, mut clen) = (j + 1, mask, 0);
                    while p < n {
                        let m2 = char_info(chars[p]).1;
                        if cm & m2 == 0 {
                            break;
                        }
                        p += 1;
                        clen += 1;
                        cm = m2;
                    }
                    if clen <= 24 {
                        add(p, &mut cands);
                    }
                    group_end = p;
                }
                let (mut p, cm) = (j + 1, mask);
                for _ in 0..length {
                    if p > n {
                        break;
                    }
                    if p != group_end {
                        add(p, &mut cands);
                    }
                    if p >= n || cm & char_info(chars[p]).1 == 0 {
                        break;
                    }
                    p += 1;
                }
                if cands.is_empty() {
                    add(j + 1, &mut cands);
                }
            }
            for (e, lc, rc, c, hira, unk, ctp) in cands.drain(..) {
                let mut best = (i64::MAX, 0usize);
                for &pi in &ends[i] {
                    let x = nodes[pi].total + self.cost(nodes[pi].rc, lc);
                    if x < best.0 {
                        best = (x, pi);
                    }
                }
                nodes.push(Node {
                    rc,
                    total: best.0 + c as i64,
                    prev: best.1,
                    surface: (j, e),
                    hira,
                    unk,
                    ctype: ctp,
                });
                ends[e].push(nodes.len() - 1);
            }
        }
        let mut best = (i64::MAX, usize::MAX);
        for &pi in &ends[n] {
            let x = nodes[pi].total + self.cost(nodes[pi].rc, self.eos_lc);
            if x < best.0 {
                best = (x, pi);
            }
        }
        let mut path = Vec::new();
        let mut at = best.1;
        while at != usize::MAX && at != 0 {
            path.push(at);
            at = nodes[at].prev;
        }
        let mut out = Vec::with_capacity(path.len());
        let mut taken: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
        for &p in path.iter().rev() {
            if let Some(nd) = taken[p].take() {
                out.push(nd);
            }
        }
        out
    }

    /// cutlet's `_romaji_tokens`, `_romaji_word` and the spacing clean-up in misaki.
    fn romaji(&self, words: Vec<(String, String, u8)>) -> String {
        // join runs that misaki's word list knows
        let mut groups: Vec<(String, String, u8)> = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let z = (i + 1..words.len()).find(|&z| words[z].2 != words[i].2).unwrap_or(words.len());
            let mut joined = None;
            for j in (i + 1..=z).rev() {
                let s: String = words[i..j].iter().map(|w| w.0.as_str()).collect();
                if self.known_word(&s) {
                    joined = Some(j);
                    break;
                }
            }
            let j = joined.unwrap_or(i + 1);
            groups.push((
                words[i..j].iter().map(|w| w.0.as_str()).collect(),
                words[i..j].iter().map(|w| w.1.as_str()).collect(),
                words[i].2,
            ));
            i = j;
        }
        let mut out: Vec<(String, bool)> = Vec::new();
        for (surface, hira, ct) in &groups {
            let roma = self.romaji_word(surface, hira, *ct);
            let mut space = false;
            if "「『«".contains(surface.as_str()) || "([".contains(roma.as_str()) {
                if let Some(po) = out.last_mut() {
                    po.1 = true;
                }
            } else if "」』»".contains(surface.as_str()) || "]).,?!:".contains(roma.as_str()) {
                if let Some(po) = out.last_mut() {
                    po.1 = false;
                }
                space = true;
            } else if roma != " " {
                space = true;
            }
            out.push((roma, space));
        }
        let mut s = String::new();
        for (r, sp) in &out {
            s.push_str(&r.replace('っ', ""));
            if *sp {
                s.push(' ');
            }
        }
        let s: Vec<&str> = s.split_whitespace().collect();
        let s = s.join(" ").replace('(', "«").replace(')', "»");
        // drop spaces next to ʔ, as misaki's last regex does
        let c: Vec<char> = s.chars().collect();
        let mut r = String::with_capacity(s.len());
        for (k, &ch) in c.iter().enumerate() {
            if ch == ' ' {
                let prev = if k > 0 { Some(c[k - 1]) } else { None };
                let next = c.get(k + 1).copied();
                let before = next == Some('ʔ') && !prev.is_some_and(|p| "!\",.:;?»—…”".contains(p));
                let after = prev == Some('ʔ') && !next.is_some_and(|n| "\"«“".contains(n));
                if before || after {
                    continue;
                }
            }
            r.push(ch);
        }
        r
    }

    fn romaji_word(&self, surface: &str, hira: &str, ct: u8) -> String {
        if surface.is_ascii() {
            return surface.to_string();
        }
        if ct == SYMBOL {
            return surface
                .chars()
                .map(|c| {
                    let mut b = [0u8; 4];
                    let k: &str = c.encode_utf8(&mut b);
                    self.kana.get(k).map(|v| v.to_string()).unwrap_or_else(|| c.to_string())
                })
                .collect();
        }
        if ct != HIRAGANA {
            return String::new();
        }
        let h: Vec<char> = hira.chars().collect();
        let mut out = String::new();
        for k in 0..h.len() {
            let pk = if k > 0 { Some(h[k - 1]) } else { None };
            let nk = h.get(k + 1).copied();
            out.push_str(&self.single(pk, h[k], nk));
        }
        out
    }

    fn get(&self, s: &str) -> Option<&'static str> {
        self.kana.get(s).copied()
    }

    fn single(&self, pk: Option<char>, kk: char, nk: Option<char>) -> String {
        let one = |c: char| c.to_string();
        if "〃々ゝゞヽ".contains(kk) {
            if "ゝヽ".contains(kk) {
                return pk.map(one).unwrap_or_default();
            }
            if kk == 'ゞ' {
                let Some(p) = pk else { return String::new() };
                let from = "かきくけこさしすせそたちつてとはひふへほ";
                let to: Vec<char> = "がぎぐげござじずぜぞだぢづでどばびぶべぼ".chars().collect();
                return match from.chars().position(|c| c == p) {
                    Some(i) => self.get(&one(to[i])).unwrap_or("").to_string(),
                    None => String::new(),
                };
            }
            return String::new();
        }
        if let Some(p) = pk {
            if let Some(v) = self.get(&format!("{p}{kk}")) {
                return v.to_string();
            }
        }
        if let Some(n) = nk {
            if self.get(&format!("{kk}{n}")).is_some() {
                return String::new();
            }
            if "ゃゅょぁぃぅぇぉ".contains(n) {
                if kk == 'っ' {
                    return String::new();
                }
                let mut a = self.get(&one(kk)).unwrap_or("").to_string();
                a.pop();
                return a + self.get(&one(n)).unwrap_or("");
            }
        }
        if "ゃゅょぁぃぅぇぉ".contains(kk) {
            return String::new();
        }
        match kk {
            'ー' => "ː".into(),
            'っ' => "ʔ".into(),
            'ん' => {
                if let Some(t) = nk.and_then(|n| self.get(&one(n))) {
                    let f = t.chars().next().unwrap_or(' ');
                    if "mpb".contains(f) {
                        return "m".into();
                    } else if "kɡ".contains(f) {
                        return "ŋ".into();
                    } else if "ɲʨʥ".contains(f) {
                        return "ɲ".into();
                    } else if "ntdɾz".contains(f) {
                        return "n".into();
                    }
                }
                "ɴ".into()
            }
            _ => self.get(&one(kk)).unwrap_or("").to_string(),
        }
    }
}

fn kata2hira(s: &str) -> String {
    s.chars()
        .map(|c| match c as u32 {
            0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

const HALF_KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

/// cutlet's text clean-up (the parts of Unicode NFKC that matter here), then digits as kana.
fn normalize(text: &str) -> String {
    let src: Vec<char> = text.chars().collect();
    let mut t = String::with_capacity(text.len());
    for (i, &c) in src.iter().enumerate() {
        let next_digit = src.get(i + 1).is_some_and(|n| n.is_ascii_digit() || ('０'..='９').contains(n));
        match c {
            '〜' | '～' if next_digit => t.push_str("から"),
            'ㇰ'..='ㇿ' => t.push("クシストヌハヒフヘホムラリルレロ".chars().nth(c as usize - 0x31F0).unwrap_or(c)),
            '\u{FF01}'..='\u{FF5E}' => t.push(char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)),
            '\u{3000}' => t.push(' '),
            '…' => t.push_str("..."),
            '‥' => t.push_str(".."),
            '\u{FF61}'..='\u{FF9D}' => t.push(HALF_KANA.chars().nth(c as usize - 0xFF61).unwrap_or(c)),
            '\u{FF9E}' | '\u{3099}' | '\u{309B}' => voice(&mut t, false, c),
            '\u{FF9F}' | '\u{309A}' | '\u{309C}' => voice(&mut t, true, c),
            '①'..='⑳' => t.push_str(&(c as u32 - 0x245F).to_string()),
            _ => t.push(c),
        }
    }
    // each run of digits becomes " " + its reading
    let mut out = String::with_capacity(t.len() * 2);
    let mut digits = String::new();
    for c in t.chars().chain(std::iter::once('\0')) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            out.push(' ');
            out.push_str(&number(&digits));
            digits.clear();
        }
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// A dakuten or handakuten mark after a kana joins it, as NFKC does.
fn voice(t: &mut String, semi: bool, mark: char) {
    let (plain, voiced) = if semi {
        ("はひふへほハヒフヘホ", "ぱぴぷぺぽパピプペポ")
    } else {
        (
            "かきくけこさしすせそたちつてとはひふへほカキクケコサシスセソタチツテトハヒフヘホウ",
            "がぎぐげござじずぜぞだぢづでどばびぶべぼガギグゲゴザジズゼゾダヂヅデドバビブベボヴ",
        )
    };
    if let Some(last) = t.chars().last() {
        if let Some(i) = plain.chars().position(|c| c == last) {
            t.pop();
            t.push(voiced.chars().nth(i).unwrap());
            return;
        }
    }
    if mark == '\u{FF9E}' || mark == '\u{FF9F}' {
        t.push(if semi { '\u{309A}' } else { '\u{3099}' });
    }
}

const ONES: [&str; 10] = ["ゼロ", "いち", "に", "さん", "よん", "ご", "ろく", "なな", "はち", "きゅう"];

/// misaki's num2kana `Convert(n, 'hiragana')` for up to nine digits.
fn number(d: &str) -> String {
    let d = d.trim_start_matches('0');
    if d.is_empty() {
        return ONES[0].into();
    }
    if d.len() > 9 {
        return d.bytes().map(|b| ONES[(b - b'0') as usize]).collect();
    }
    let b = d.as_bytes();
    match b.len() {
        1 => one(b[0]).into(),
        2 => two(b),
        3 => three(b),
        4 => four(b, true),
        _ => big(b),
    }
}

fn one(c: u8) -> &'static str {
    ONES[(c - b'0') as usize]
}

fn two(b: &[u8]) -> String {
    if b[0] == b'0' {
        return one(b[1]).into();
    }
    if b == b"10" {
        return "じゅう".into();
    }
    if b[0] == b'1' {
        return format!("じゅう{}", one(b[1]));
    }
    if b[1] == b'0' {
        return format!("{}じゅう", one(b[0]));
    }
    format!("{}じゅう{}", one(b[0]), one(b[1]))
}

fn three(b: &[u8]) -> String {
    let mut s = match b[0] {
        b'1' => "ひゃく".to_string(),
        b'3' => "さんびゃく".into(),
        b'6' => "ろっぴゃく".into(),
        b'8' => "はっぴゃく".into(),
        c => format!("{}ひゃく", one(c)),
    };
    if &b[1..] != b"00" {
        if b[1] == b'0' {
            s += one(b[2]);
        } else {
            s += &two(&b[1..]);
        }
    }
    s
}

fn four(b: &[u8], alone: bool) -> String {
    if b == b"0000" {
        return String::new();
    }
    let mut b = b;
    while b[0] == b'0' {
        b = &b[1..];
    }
    match b.len() {
        1 => return one(b[0]).into(),
        2 => return two(b),
        3 => return three(b),
        _ => {}
    }
    let mut s = match b[0] {
        b'1' if alone => "せん".to_string(),
        b'1' => "いっせん".into(),
        b'3' => "さんぜん".into(),
        b'8' => "はっせん".into(),
        c => format!("{}せん", one(c)),
    };
    if &b[1..] != b"000" {
        if b[1] == b'0' {
            s += &two(&b[2..]);
        } else {
            s += &three(&b[1..]);
        }
    }
    s
}

fn big(b: &[u8]) -> String {
    let n = b.len();
    let head = &b[..n - 4];
    let mut s = match head.len() {
        1 => format!("{}まん", one(head[0])),
        2 => format!("{}まん", two(head)),
        3 => format!("{}まん", three(head)),
        4 => format!("{}まん", four(head, false)),
        _ => {
            let mut s = format!("{}おく{}", one(b[0]), four(&b[1..5], false));
            if &b[1..5] != b"0000" {
                s += "まん";
            }
            s
        }
    };
    s += &four(&b[n - 4..], false);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Option<Japanese> {
        let dir = std::env::var("PANORAM_JA_DIR").unwrap_or_else(|_| "models/pronounce/ja".into());
        Japanese::load(Path::new(&dir)).ok()
    }

    #[test]
    fn numbers_read_like_misaki() {
        assert_eq!(number("14"), "じゅうよん");
        assert_eq!(number("300"), "さんびゃく");
        assert_eq!(number("1980"), "せんきゅうひゃくはちじゅう");
        assert_eq!(number("38000"), "さんまんはっせん");
        assert_eq!(number("123456"), "じゅうにまんさんぜんよんひゃくごじゅうろく");
        assert_eq!(number("0"), "ゼロ");
    }

    #[test]
    fn cleans_text() {
        assert_eq!(normalize("ＡＢ　ｶﾞ"), "AB ガ");
        assert_eq!(normalize("3〜5"), " さんから ご");
    }

    #[test]
    fn sentences_when_data_is_present() {
        let Some(ja) = data() else { return };
        assert_eq!(ja.phonemes("クロームを開きました。"), "kɯɾoːmɯ o çiɾakʲi maɕita");
        assert_eq!(ja.phonemes("今は14:30です。"), "ima βa ʥɨːjoɴ: saɴ ʥɨː desɨ");
        assert_eq!(ja.phonemes("もう一度言っていただけますか？"), "moː iʨido iʔte itadake masɨ ka?");
    }
}

const KANA: &[(&str, &str)] = &[
    ("«", "“"), ("»", "”"), ("—", "—"), ("、", ","), ("。", "."), ("《", "("), ("》", ")"), ("「", "“"),
    ("」", "”"), ("『", "“"), ("』", "”"), ("【", "["), ("】", "]"), ("〜", "—"), ("ぁ", "a"), ("あ", "a"),
    ("ぃ", "i"), ("い", "i"), ("いぇ", "je"), ("ぅ", "ɯ"), ("う", "ɯ"), ("うぃ", "βi"), ("うぇ", "βe"),
    ("うぉ", "βo"), ("ぇ", "e"), ("え", "e"), ("ぉ", "o"), ("お", "o"), ("か", "ka"), ("が", "ɡa"),
    ("き", "kʲi"), ("きぇ", "kʲe"), ("きゃ", "kʲa"), ("きゅ", "kʲɨ"), ("きょ", "kʲo"), ("ぎ", "ɡʲi"),
    ("ぎゃ", "ɡʲa"), ("ぎゅ", "ɡʲɨ"), ("ぎょ", "ɡʲo"), ("く", "kɯ"), ("くぁ", "kᵝa"), ("くぃ", "kᵝi"),
    ("くぇ", "kᵝe"), ("くぉ", "kᵝo"), ("ぐ", "ɡɯ"), ("ぐぁ", "ɡᵝa"), ("ぐぃ", "ɡᵝi"), ("ぐぇ", "ɡᵝe"),
    ("ぐぉ", "ɡᵝo"), ("け", "ke"), ("げ", "ɡe"), ("こ", "ko"), ("ご", "ɡo"), ("さ", "sa"), ("ざ", "ʣa"),
    ("し", "ɕi"), ("しぇ", "ɕe"), ("しゃ", "ɕa"), ("しゅ", "ɕɨ"), ("しょ", "ɕo"), ("じ", "ʥi"), ("じぇ", "ʥe"),
    ("じゃ", "ʥa"), ("じゅ", "ʥɨ"), ("じょ", "ʥo"), ("す", "sɨ"), ("ず", "zɨ"), ("せ", "se"), ("ぜ", "ʣe"),
    ("そ", "so"), ("ぞ", "ʣo"), ("た", "ta"), ("だ", "da"), ("ち", "ʨi"), ("ちぇ", "ʨe"), ("ちゃ", "ʨa"),
    ("ちゅ", "ʨɨ"), ("ちょ", "ʨo"), ("ぢ", "ʥi"), ("ぢゃ", "ʥa"), ("ぢゅ", "ʥɨ"), ("ぢょ", "ʥo"), ("つ", "ʦɨ"),
    ("つぁ", "ʦa"), ("つぃ", "ʦʲi"), ("つぇ", "ʦe"), ("つぉ", "ʦo"), ("づ", "zɨ"), ("て", "te"),
    ("てぃ", "tʲi"), ("てゅ", "tʲɨ"), ("で", "de"), ("でぃ", "dʲi"), ("でゅ", "dʲɨ"), ("と", "to"),
    ("とぅ", "tɯ"), ("ど", "do"), ("どぅ", "dɯ"), ("な", "na"), ("に", "ɲi"), ("にぇ", "ɲe"), ("にゃ", "ɲa"),
    ("にゅ", "ɲɨ"), ("にょ", "ɲo"), ("ぬ", "nɯ"), ("ね", "ne"), ("の", "no"), ("は", "ha"), ("ば", "ba"),
    ("ぱ", "pa"), ("ひ", "çi"), ("ひぇ", "çe"), ("ひゃ", "ça"), ("ひゅ", "çɨ"), ("ひょ", "ço"), ("び", "bʲi"),
    ("びゃ", "bʲa"), ("びゅ", "bʲɨ"), ("びょ", "bʲo"), ("ぴ", "pʲi"), ("ぴゃ", "pʲa"), ("ぴゅ", "pʲɨ"),
    ("ぴょ", "pʲo"), ("ふ", "ɸɯ"), ("ふぁ", "ɸa"), ("ふぃ", "ɸʲi"), ("ふぇ", "ɸe"), ("ふぉ", "ɸo"),
    ("ふゅ", "ɸʲɨ"), ("ふょ", "ɸʲo"), ("ぶ", "bɯ"), ("ぷ", "pɯ"), ("へ", "he"), ("べ", "be"), ("ぺ", "pe"),
    ("ほ", "ho"), ("ぼ", "bo"), ("ぽ", "po"), ("ま", "ma"), ("み", "mʲi"), ("みゃ", "mʲa"), ("みゅ", "mʲɨ"),
    ("みょ", "mʲo"), ("む", "mɯ"), ("め", "me"), ("も", "mo"), ("ゃ", "ja"), ("や", "ja"), ("ゅ", "jɯ"),
    ("ゆ", "jɯ"), ("ょ", "jo"), ("よ", "jo"), ("ら", "ɾa"), ("り", "ɾʲi"), ("りゃ", "ɾʲa"), ("りゅ", "ɾʲɨ"),
    ("りょ", "ɾʲo"), ("る", "ɾɯ"), ("れ", "ɾe"), ("ろ", "ɾo"), ("ゎ", "βa"), ("わ", "βa"), ("ゐ", "i"),
    ("ゑ", "e"), ("を", "o"), ("ゔ", "vɯ"), ("ゔぁ", "va"), ("ゔぃ", "vʲi"), ("ゔぇ", "ve"), ("ゔぉ", "vo"),
    ("ゔゅ", "bʲɨ"), ("ゔょ", "bʲo"), ("ゕ", "ka"), ("ゖ", "ke"), ("\u{3099}", ""), ("\u{309a}", ""),
    ("ヷ", "va"), ("ヸ", "vʲi"), ("ヹ", "ve"), ("ヺ", "vo"), ("・", " "), ("！", "!"), ("（", "("),
    ("）", ")"), ("，", ","), ("：", ":"), ("；", ";"), ("？", "?"), ("～", "—"),
];
// (first, last, default category, categories mask); later rows win, as in MeCab
const CHAR_DEF: &[(u32, u32, u8, u16)] = &[
    (0x0020, 0x0020, 1, 0b10),
    (0x00D0, 0x00D0, 1, 0b10),
    (0x0009, 0x0009, 1, 0b10),
    (0x000B, 0x000B, 1, 0b10),
    (0x000A, 0x000A, 1, 0b10),
    (0x0021, 0x002F, 3, 0b1000),
    (0x0030, 0x0039, 4, 0b10000),
    (0x003A, 0x0040, 3, 0b1000),
    (0x0041, 0x005A, 5, 0b100000),
    (0x005B, 0x0060, 3, 0b1000),
    (0x0061, 0x007A, 5, 0b100000),
    (0x007B, 0x007E, 3, 0b1000),
    (0x00A1, 0x00BF, 3, 0b1000),
    (0x00C0, 0x00FF, 5, 0b100000),
    (0x0100, 0x017F, 5, 0b100000),
    (0x0180, 0x0236, 5, 0b100000),
    (0x1E00, 0x1EF9, 5, 0b100000),
    (0x0400, 0x04F9, 10, 0b10000000000),
    (0x0500, 0x050F, 10, 0b10000000000),
    (0x0374, 0x03FB, 9, 0b1000000000),
    (0x3041, 0x309F, 6, 0b1000000),
    (0x30A1, 0x30FF, 7, 0b10000000),
    (0x31F0, 0x31FF, 7, 0b10000000),
    (0x30FC, 0x30FC, 7, 0b10000000),
    (0xFF66, 0xFF9D, 7, 0b10000000),
    (0xFF9E, 0xFF9F, 7, 0b10000000),
    (0x2E80, 0x2EF3, 2, 0b100),
    (0x2F00, 0x2FD5, 2, 0b100),
    (0x3005, 0x3005, 2, 0b100),
    (0x3007, 0x3007, 2, 0b100),
    (0x3400, 0x4DB5, 2, 0b100),
    (0x4E00, 0x9FA5, 2, 0b100),
    (0xF900, 0xFA2D, 2, 0b100),
    (0xFA30, 0xFA6A, 2, 0b100),
    (0x4E00, 0x4E00, 8, 0b100000100),
    (0x4E8C, 0x4E8C, 8, 0b100000100),
    (0x4E09, 0x4E09, 8, 0b100000100),
    (0x56DB, 0x56DB, 8, 0b100000100),
    (0x4E94, 0x4E94, 8, 0b100000100),
    (0x516D, 0x516D, 8, 0b100000100),
    (0x4E03, 0x4E03, 8, 0b100000100),
    (0x516B, 0x516B, 8, 0b100000100),
    (0x4E5D, 0x4E5D, 8, 0b100000100),
    (0x5341, 0x5341, 8, 0b100000100),
    (0x767E, 0x767E, 8, 0b100000100),
    (0x5343, 0x5343, 8, 0b100000100),
    (0x4E07, 0x4E07, 8, 0b100000100),
    (0x5104, 0x5104, 8, 0b100000100),
    (0x5146, 0x5146, 8, 0b100000100),
    (0xFF10, 0xFF19, 4, 0b10000),
    (0xFF21, 0xFF3A, 5, 0b100000),
    (0xFF41, 0xFF5A, 5, 0b100000),
    (0xFF01, 0xFF0F, 3, 0b1000),
    (0xFF1A, 0xFF20, 3, 0b1000),
    (0xFF3B, 0xFF40, 3, 0b1000),
    (0xFF5B, 0xFF65, 3, 0b1000),
    (0xFFE0, 0xFFEF, 3, 0b1000),
    (0x2000, 0x206F, 3, 0b1000),
    (0x2070, 0x209F, 4, 0b10000),
    (0x20A0, 0x20CF, 3, 0b1000),
    (0x20D0, 0x20FF, 3, 0b1000),
    (0x2100, 0x214F, 3, 0b1000),
    (0x2150, 0x218F, 4, 0b10000),
    (0x2100, 0x214B, 3, 0b1000),
    (0x2190, 0x21FF, 3, 0b1000),
    (0x2200, 0x22FF, 3, 0b1000),
    (0x2300, 0x23FF, 3, 0b1000),
    (0x2460, 0x24FF, 3, 0b1000),
    (0x2501, 0x257F, 3, 0b1000),
    (0x2580, 0x259F, 3, 0b1000),
    (0x25A0, 0x25FF, 3, 0b1000),
    (0x2600, 0x26FE, 3, 0b1000),
    (0x2700, 0x27BF, 3, 0b1000),
    (0x27F0, 0x27FF, 3, 0b1000),
    (0x27C0, 0x27EF, 3, 0b1000),
    (0x2800, 0x28FF, 3, 0b1000),
    (0x2900, 0x297F, 3, 0b1000),
    (0x2B00, 0x2BFF, 3, 0b1000),
    (0x2A00, 0x2AFF, 3, 0b1000),
    (0x3300, 0x33FF, 3, 0b1000),
    (0x3200, 0x32FE, 3, 0b1000),
    (0x3000, 0x303F, 3, 0b1000),
    (0xFE30, 0xFE4F, 3, 0b1000),
    (0xFE50, 0xFE6B, 3, 0b1000),
    (0x3007, 0x3007, 3, 0b100001000),
];

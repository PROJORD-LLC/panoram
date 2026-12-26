//! Mandarin text to Kokoro phonemes.
//!
//! Kokoro's Mandarin voices learned the phonemes from misaki 0.9.4's `ZHG2P()` (version None),
//! so this file does the same steps in the same order:
//!
//! 1. A small clean-up misaki lacks: digit-group commas (1,299), currency signs (¥ $ €),
//!    clock times (14:30 → 14点30分) and temperatures (-3℃ → 零下3摄氏度).
//! 2. Digits to Chinese numerals, as cn2an's `transform(text, "an2cn")` does: ranges before
//!    measure words, dates, fractions, percentages, ℃, then plain and decimal numbers.
//! 3. Chinese punctuation to ASCII punctuation, as misaki maps it.
//! 4. Each run of Han characters is cut into words the way jieba 0.42.1 does (its word list,
//!    then its hidden Markov model for unknown words). Words are joined by spaces.
//! 5. Each word gets pypinyin 0.56's reading (its longest-match phrase readings, else each
//!    character's first reading, no tone sandhi), already turned into Kokoro phonemes with
//!    misaki's pinyin-to-IPA table and tone arrows ↓→↗↘.
//!
//! Data files (from `projord-ai/training/pronounce/zh/build_data.py`): `words.txt` and `hmm.txt`
//! (jieba, MIT), `chars.txt` and `phrases.txt` (pypinyin's data, MIT). About 5.6 MB on disk,
//! 2.1 MB gzipped.
//!
//! Measured against misaki (`projord-ai/training/pronounce/zh/`): 328 assistant-style sentences and
//! 2,989 random lines (rare characters, numbers, dates, money) all come out exactly the same.
//! Loading takes about 25 ms and 14 MB; a sentence takes about 15 µs.
//! Not matched on purpose: step 1 above, where misaki reads badly.

use std::collections::{HashMap, HashSet};
use std::path::Path;

const MIN_FLOAT: f64 = -3.14e100;

pub struct Mandarin {
    /// Each Han character's first reading, in phonemes.
    chars: HashMap<char, String>,
    /// pypinyin phrases whose reading differs from the characters' first readings.
    phrases: HashMap<String, String>,
    phrase_prefixes: HashSet<String>,
    /// jieba words (Han only), sorted by UTF-8 bytes: (start, len, count) into `word_text`.
    word_text: String,
    words: Vec<(u32, u32, u32)>,
    log_total: f64,
    /// jieba's HMM for unknown words, states B M E S.
    start: [f64; 4],
    trans: [[f64; 4]; 4],
    emit: HashMap<char, [f64; 4]>,
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    String::from_utf8(crate::pronounce::data::read_in(dir, name)?).map_err(|e| format!("{}: {e}", dir.join(name).display()))
}

fn parse_f(s: &str) -> Result<f64, String> {
    if s.is_empty() {
        return Ok(MIN_FLOAT);
    }
    s.parse::<f64>().map_err(|e| format!("bad number {s:?}: {e}"))
}

impl Mandarin {
    /// Reads `chars.txt`, `phrases.txt`, `words.txt` and `hmm.txt` (or their gzipped copies) from `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut chars = HashMap::new();
        for line in read(dir, "chars.txt")?.lines() {
            if let Some((c, p)) = line.split_once('\t') {
                if let Some(c) = c.chars().next() {
                    chars.insert(c, p.to_string());
                }
            }
        }
        let mut phrases = HashMap::new();
        let mut phrase_prefixes = HashSet::new();
        for line in read(dir, "phrases.txt")?.lines() {
            if let Some((w, p)) = line.split_once('\t') {
                let mut prefix = String::new();
                for c in w.chars() {
                    prefix.push(c);
                    phrase_prefixes.insert(prefix.clone());
                }
                phrases.insert(w.to_string(), p.replace(' ', ""));
            }
        }
        let text = read(dir, "words.txt")?;
        let mut lines = text.lines();
        let total: f64 = lines
            .next()
            .and_then(|l| l.strip_prefix("total\t"))
            .and_then(|t| t.parse().ok())
            .ok_or("words.txt: first line must be total")?;
        let mut word_text = String::with_capacity(text.len());
        let mut words = Vec::with_capacity(360_000);
        for line in lines {
            if let Some((w, f)) = line.split_once('\t') {
                let f: u32 = f.parse().map_err(|_| format!("words.txt: bad count in {line:?}"))?;
                words.push((word_text.len() as u32, w.len() as u32, f));
                word_text.push_str(w);
            }
        }
        let mut start = [MIN_FLOAT; 4];
        let mut trans = [[MIN_FLOAT; 4]; 4];
        let mut emit = HashMap::new();
        for line in read(dir, "hmm.txt")?.lines() {
            let mut cols = line.split('\t');
            let key = cols.next().unwrap_or("");
            let mut vals = [MIN_FLOAT; 4];
            for v in vals.iter_mut() {
                *v = parse_f(cols.next().unwrap_or(""))?;
            }
            match key {
                "start" => start = vals,
                "transB" => trans[0] = vals,
                "transM" => trans[1] = vals,
                "transE" => trans[2] = vals,
                "transS" => trans[3] = vals,
                k => {
                    if let Some(c) = k.chars().next() {
                        emit.insert(c, vals);
                    }
                }
            }
        }
        Ok(Self {
            chars,
            phrases,
            phrase_prefixes,
            word_text,
            words,
            log_total: total.ln(),
            start,
            trans,
            emit,
        })
    }

    /// Phonemes for Mandarin text (Han characters, digits, spaces and punctuation).
    pub fn phonemes(&self, text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        let text = prenorm(text);
        let text = an2cn_transform(&text);
        let text = map_punctuation(&text);
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            let han = is_han(chars[i]);
            let mut j = i;
            while j < chars.len() && is_han(chars[j]) == han {
                j += 1;
            }
            if han {
                let words = self.cut(&chars[i..j]);
                for (n, w) in words.iter().enumerate() {
                    if n > 0 {
                        out.push(' ');
                    }
                    self.word_phonemes(w, &mut out);
                }
            } else {
                out.extend(&chars[i..j]);
            }
            i = j;
        }
        out.replace('\u{32F}', "")
    }

    // ---- jieba ----

    /// Index of the first word >= `s` in byte order.
    fn lower_bound(&self, s: &str) -> usize {
        let (mut lo, mut hi) = (0, self.words.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.word(mid) < s.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn word(&self, i: usize) -> &[u8] {
        let (s, l, _) = self.words[i];
        &self.word_text.as_bytes()[s as usize..(s + l) as usize]
    }

    /// (is a prefix of some word, count if it is a word itself).
    fn lookup(&self, s: &str) -> (bool, u32) {
        let i = self.lower_bound(s);
        if i < self.words.len() && self.word(i).starts_with(s.as_bytes()) {
            let f = if self.word(i) == s.as_bytes() { self.words[i].2 } else { 0 };
            (true, f)
        } else {
            (false, 0)
        }
    }

    fn freq(&self, s: &str) -> u32 {
        self.lookup(s).1
    }

    /// jieba.lcut(run, cut_all=False, HMM=True) for a run of Han characters.
    fn cut(&self, run: &[char]) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < run.len() {
            // jieba only treats U+4E00..U+9FD5 as Han; later characters stand alone.
            if run[i] > '\u{9FD5}' {
                out.push(run[i].to_string());
                i += 1;
                continue;
            }
            let mut j = i;
            while j < run.len() && run[j] <= '\u{9FD5}' {
                j += 1;
            }
            self.cut_dag(&run[i..j], &mut out);
            i = j;
        }
        out
    }

    fn cut_dag(&self, s: &[char], out: &mut Vec<String>) {
        let n = s.len();
        // DAG: for each start, the ends of dictionary words starting there.
        let mut dag: Vec<Vec<usize>> = Vec::with_capacity(n);
        for k in 0..n {
            let mut ends = Vec::new();
            let mut frag = String::new();
            let mut i = k;
            while i < n {
                frag.push(s[i]);
                let (is_prefix, f) = self.lookup(&frag);
                if !is_prefix {
                    break;
                }
                if f > 0 {
                    ends.push(i);
                }
                i += 1;
            }
            if ends.is_empty() {
                ends.push(k);
            }
            dag.push(ends);
        }
        // Best route from the right, ties going to the longer word (Python's max on tuples).
        let mut route: Vec<(f64, usize)> = vec![(0.0, 0); n + 1];
        for idx in (0..n).rev() {
            let mut best: Option<(f64, usize)> = None;
            for &x in &dag[idx] {
                let w: String = s[idx..=x].iter().collect();
                let f = self.freq(&w).max(1) as f64;
                let p = f.ln() - self.log_total + route[x + 1].0;
                best = match best {
                    Some((bp, bx)) if bp > p || (bp == p && bx > x) => Some((bp, bx)),
                    _ => Some((p, x)),
                };
            }
            route[idx] = best.unwrap();
        }
        let mut buf: Vec<char> = Vec::new();
        let mut x = 0;
        while x < n {
            let y = route[x].1 + 1;
            if y - x == 1 {
                buf.push(s[x]);
            } else {
                self.flush(&mut buf, out);
                out.push(s[x..y].iter().collect());
            }
            x = y;
        }
        self.flush(&mut buf, out);
    }

    fn flush(&self, buf: &mut Vec<char>, out: &mut Vec<String>) {
        if buf.is_empty() {
            return;
        }
        if buf.len() == 1 {
            out.push(buf[0].to_string());
        } else {
            let w: String = buf.iter().collect();
            if self.freq(&w) == 0 {
                self.hmm_cut(buf, out);
            } else {
                out.extend(buf.iter().map(|c| c.to_string()));
            }
        }
        buf.clear();
    }

    /// jieba.finalseg: Viterbi over states B M E S.
    fn hmm_cut(&self, s: &[char], out: &mut Vec<String>) {
        const PREV: [[usize; 2]; 4] = [[2, 3], [1, 0], [0, 1], [3, 2]]; // B<-ES, M<-MB, E<-BM, S<-SE
        let em = |c: char, y: usize| self.emit.get(&c).map_or(MIN_FLOAT, |e| e[y]);
        let n = s.len();
        let mut v = vec![[0f64; 4]; n];
        let mut back = vec![[0usize; 4]; n];
        for y in 0..4 {
            v[0][y] = self.start[y] + em(s[0], y);
        }
        for t in 1..n {
            for y in 0..4 {
                let e = em(s[t], y);
                let mut best: Option<(f64, usize)> = None;
                for &y0 in &PREV[y] {
                    let p = v[t - 1][y0] + self.trans[y0][y] + e;
                    // Python compares (prob, state letter); letters order B < E < M < S.
                    best = match best {
                        Some((bp, by)) if bp > p || (bp == p && letter(by) > letter(y0)) => Some((bp, by)),
                        _ => Some((p, y0)),
                    };
                }
                let (p, y0) = best.unwrap();
                v[t][y] = p;
                back[t][y] = y0;
            }
        }
        let (e, st) = (v[n - 1][2], v[n - 1][3]);
        let mut state = if e > st { 2 } else { 3 };
        let mut path = vec![0usize; n];
        for t in (0..n).rev() {
            path[t] = state;
            state = back[t][state];
        }
        let (mut begin, mut next) = (0, 0);
        for i in 0..n {
            match path[i] {
                0 => begin = i,
                2 => {
                    out.push(s[begin..=i].iter().collect());
                    next = i + 1;
                }
                3 => {
                    out.push(s[i].to_string());
                    next = i + 1;
                }
                _ => {}
            }
        }
        if next < n {
            out.push(s[next..].iter().collect());
        }
    }

    // ---- pypinyin ----

    /// pypinyin's strict longest-match cut into phrases, then readings.
    fn word_phonemes(&self, w: &str, out: &mut String) {
        let chars: Vec<char> = w.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let mut last = 0;
            let mut cur = String::new();
            for k in i..chars.len() {
                cur.push(chars[k]);
                if !self.phrase_prefixes.contains(&cur) {
                    break;
                }
                if self.phrases.contains_key(&cur) {
                    last = k + 1;
                }
            }
            if last > 0 {
                let p: String = chars[i..last].iter().collect();
                out.push_str(&self.phrases[&p]);
                i = last;
            } else {
                match self.chars.get(&chars[i]) {
                    Some(p) => out.push_str(p),
                    None => out.push(chars[i]),
                }
                i += 1;
            }
        }
    }
}

fn letter(state: usize) -> char {
    ['B', 'M', 'E', 'S'][state]
}

fn is_han(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

// ---- text clean-up ----

fn digits(s: &[char], i: usize) -> usize {
    s[i.min(s.len())..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/// Length of `\d+(\.\d+)?` at `i` (0 if none).
fn number_len(s: &[char], i: usize) -> usize {
    let d = digits(s, i);
    if d == 0 {
        return 0;
    }
    if s.get(i + d) == Some(&'.') {
        let f = digits(s, i + d + 1);
        if f > 0 {
            return d + 1 + f;
        }
    }
    d
}

fn text(s: &[char]) -> String {
    s.iter().collect()
}

/// Runs `f` at each position; `f` returns (chars consumed, replacement) or None.
fn scan(s: &str, f: impl Fn(&[char], usize) -> Option<(usize, String)>) -> String {
    let s: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() * 3);
    let mut i = 0;
    while i < s.len() {
        match f(&s, i) {
            Some((n, r)) if n > 0 => {
                out.push_str(&r);
                i += n;
            }
            _ => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    out
}

fn int_str(d: &[char]) -> String {
    let t = text(d);
    let t = t.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}

/// What misaki lacks: see the module comment. Mirrors `prenorm` in make_reference.py.
fn prenorm(t: &str) -> String {
    let t: String = t
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            c => c,
        })
        .collect();
    // 1,299 -> 1299
    let t = scan(&t, |s, i| {
        (s[i] == ',' && i > 0 && s[i - 1].is_ascii_digit() && digits(s, i + 1) == 3)
            .then(|| (1, String::new()))
    });
    // ¥25 -> 25元, $5 -> 5美元, €5 -> 5欧元
    let t = scan(&t, |s, i| {
        let unit = match s[i] {
            '¥' | '￥' => "元",
            '$' => "美元",
            '€' => "欧元",
            _ => return None,
        };
        let mut j = i + 1;
        while j < s.len() && s[j].is_whitespace() {
            j += 1;
        }
        let n = number_len(s, j);
        (n > 0).then(|| (j + n - i, text(&s[j..j + n]) + unit))
    });
    // 14:30 -> 14点30分, 14:30:05 -> 14点30分零5秒
    let t = scan(&t, |s, i| {
        if i > 0 && s[i - 1].is_ascii_digit() {
            return None;
        }
        let h = digits(s, i);
        let ok_h = match h {
            1 => true,
            2 => matches!(s[i], '0' | '1') || (s[i] == '2' && ('0'..='3').contains(&s[i + 1])),
            _ => false,
        };
        let colon = |j: usize| matches!(s.get(j), Some(':') | Some('：'));
        let two = |j: usize| matches!(s.get(j), Some('0'..='5')) && s.get(j + 1).is_some_and(|c| c.is_ascii_digit());
        if !ok_h || !colon(i + h) || !two(i + h + 1) {
            return None;
        }
        let m = i + h + 1;
        let (sec, end) = if colon(m + 2) && two(m + 3) && !s.get(m + 5).is_some_and(|c| c.is_ascii_digit()) {
            (Some(m + 3), m + 5)
        } else if !s.get(m + 2).is_some_and(|c| c.is_ascii_digit()) {
            (None, m + 2)
        } else {
            return None;
        };
        let part = |j: usize, unit: &str| {
            let z = if s[j] == '0' && s[j + 1] != '0' { "零" } else { "" };
            format!("{z}{}{unit}", int_str(&s[j..j + 2]))
        };
        let mut out = int_str(&s[i..i + h]) + "点";
        if text(&s[m..m + 2]) != "00" || sec.is_some() {
            out += &part(m, "分");
        }
        if let Some(j) = sec {
            out += &part(j, "秒");
        }
        Some((end - i, out))
    });
    // 3-5℃ -> 3到5摄氏度
    let t = scan(&t, |s, i| {
        let a = number_len(s, i);
        if a == 0 || !matches!(s.get(i + a), Some('-') | Some('~') | Some('～')) {
            return None;
        }
        let b = number_len(s, i + a + 1);
        (b > 0 && s.get(i + a + 1 + b) == Some(&'℃')).then(|| {
            (a + b + 2, format!("{}到{}摄氏度", text(&s[i..i + a]), text(&s[i + a + 1..i + a + 1 + b])))
        })
    });
    // -3℃ -> 零下3摄氏度
    scan(&t, |s, i| {
        let minus = s[i] == '-' && !(i > 0 && s[i - 1].is_ascii_digit());
        let j = if minus { i + 1 } else { i };
        let n = number_len(s, j);
        if n > 0 && s.get(j + n) == Some(&'℃') {
            let num = text(&s[j..j + n]);
            Some((j + n + 1 - i, if minus { format!("零下{num}摄氏度") } else { format!("{num}摄氏度") }))
        } else {
            None
        }
    })
}

// ---- cn2an an2cn ----

const NUM: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const UNIT: [&str; 16] = ["", "十", "百", "千", "万", "十", "百", "千", "亿", "十", "百", "千", "万", "十", "百", "千"];
const MEASURE: [&str; 33] = [
    "斤", "克", "千克", "公斤", "吨", "米", "厘米", "毫米", "公里", "升", "毫升", "元", "角", "分", "个", "只", "条",
    "张", "块", "瓶", "杯", "份", "本", "辆", "台", "匹", "头", "位", "亩", "小时", "分钟", "秒", "天",
];

fn digit(c: char) -> usize {
    (c as u32 - '0' as u32) as usize
}

fn integer_low(d: &str) -> Option<String> {
    let d = d.trim_start_matches('0');
    let d = if d.is_empty() { "0" } else { d };
    let n = d.len();
    if n > UNIT.len() {
        return None;
    }
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        let v = digit(c);
        if v != 0 {
            out += NUM[v];
            out += UNIT[n - i - 1];
        } else {
            if (n - i - 1) % 4 == 0 {
                out += NUM[0];
                out += UNIT[n - i - 1];
            }
            if i > 0 && !out.ends_with('零') {
                out += NUM[0];
            }
        }
    }
    let out = out.replace("零零", "零").replace("零万", "万").replace("零亿", "亿").replace("亿万", "亿");
    let out = out.trim_matches('零');
    // ([万亿])零([一-九][千]) -> \1\2
    let c: Vec<char> = out.chars().collect();
    let mut s = String::new();
    let mut i = 0;
    while i < c.len() {
        if i + 3 < c.len()
            && matches!(c[i], '万' | '亿')
            && c[i + 1] == '零'
            && "一二三四五六七八九壹贰叁肆伍陆柒捌玖".contains(c[i + 2])
            && matches!(c[i + 3], '千' | '仟')
        {
            s.push(c[i]);
            s.push(c[i + 2]);
            s.push(c[i + 3]);
            i += 4;
        } else {
            s.push(c[i]);
            i += 1;
        }
    }
    if s.starts_with("一十") {
        s = s['一'.len_utf8()..].to_string();
    }
    if s.is_empty() {
        s = "零".into();
    }
    Some(s)
}

/// cn2an's an2cn(inputs, "low"); None where cn2an raises (then the text is kept).
fn an2cn_low(s: &str) -> Option<String> {
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => ("负", r),
        None => ("", s),
    };
    let parts: Vec<&str> = s.split('.').collect();
    let body = match parts.as_slice() {
        [i] => integer_low(i)?,
        [i, d] => {
            let mut o = integer_low(i)?;
            if !d.is_empty() {
                o += "点";
            }
            for c in d.chars().take(16) {
                o += NUM[digit(c)];
            }
            o
        }
        _ => return None,
    };
    Some(format!("{sign}{body}"))
}

fn an2cn_direct(s: &[char]) -> String {
    s.iter().map(|&c| if c == '.' { "点" } else { NUM[digit(c)] }).collect()
}

/// cn2an.transform(text, "an2cn").
fn an2cn_transform(t: &str) -> String {
    // range: \d+(\.\d+)?-\d+(\.\d+)?(?=measure word) -> A到B
    let t = scan(t, |s, i| {
        let a = number_len(s, i);
        if a == 0 || s.get(i + a) != Some(&'-') {
            return None;
        }
        let b = number_len(s, i + a + 1);
        let end = i + a + 1 + b;
        let rest = text(&s[end.min(s.len())..]);
        if b == 0 || !MEASURE.iter().any(|m| rest.starts_with(m)) {
            return None;
        }
        let conv = || Some(format!("{}到{}", an2cn_low(&text(&s[i..i + a]))?, an2cn_low(&text(&s[i + a + 1..end]))?));
        Some((end - i, conv().unwrap_or_else(|| text(&s[i..end]))))
    });
    // date: (\d{2,4}年)?(\d{1,2}月)?(\d{1,2}日)?
    let t = scan(&t, |s, i| {
        let mut out = String::new();
        let mut j = i;
        let d = digits(s, j);
        if (2..=4).contains(&d) && s.get(j + d) == Some(&'年') {
            out += &an2cn_direct(&s[j..j + d]);
            out.push('年');
            j += d + 1;
        }
        for unit in ['月', '日'] {
            let d = digits(s, j);
            if (1..=2).contains(&d) && s.get(j + d) == Some(&unit) {
                out += &an2cn_low(&text(&s[j..j + d]))?;
                out.push(unit);
                j += d + 1;
            }
        }
        Some((j - i, out))
    });
    // fraction: \d+/\d+ -> B分之A
    let t = scan(&t, |s, i| {
        let a = digits(s, i);
        if a == 0 || s.get(i + a) != Some(&'/') {
            return None;
        }
        let b = digits(s, i + a + 1);
        if b == 0 {
            return None;
        }
        let end = i + a + 1 + b;
        let conv = || Some(format!("{}分之{}", an2cn_low(&text(&s[i + a + 1..end]))?, an2cn_low(&text(&s[i..i + a]))?));
        Some((end - i, conv().unwrap_or_else(|| text(&s[i..end]))))
    });
    // percent: -?(\d+\.)?\d+% -> 百分之…
    let t = scan(&t, |s, i| {
        let j = if s[i] == '-' { i + 1 } else { i };
        let n = number_len(s, j);
        if n == 0 || s.get(j + n) != Some(&'%') {
            return None;
        }
        let conv = an2cn_low(&text(&s[i..j + n])).map(|x| format!("百分之{x}"));
        Some((j + n + 1 - i, conv.unwrap_or_else(|| text(&s[i..=j + n]))))
    });
    // celsius: \d+℃
    let t = scan(&t, |s, i| {
        let d = digits(s, i);
        if d == 0 || s.get(i + d) != Some(&'℃') {
            return None;
        }
        let conv = an2cn_low(&text(&s[i..i + d])).map(|x| format!("{x}摄氏度"));
        Some((d + 1, conv.unwrap_or_else(|| text(&s[i..=i + d]))))
    });
    // number: -?(\d+\.)?\d+
    scan(&t, |s, i| {
        let j = if s[i] == '-' { i + 1 } else { i };
        let n = number_len(s, j);
        if n == 0 {
            return None;
        }
        Some((j + n - i, an2cn_low(&text(&s[i..j + n])).unwrap_or_else(|| text(&s[i..j + n]))))
    })
}

/// misaki's map_punctuation, then strip.
fn map_punctuation(t: &str) -> String {
    let mut o = String::with_capacity(t.len() + 8);
    for c in t.chars() {
        match c {
            '、' | '，' => o.push_str(", "),
            '。' | '．' => o.push_str(". "),
            '！' => o.push_str("! "),
            '：' => o.push_str(": "),
            '；' => o.push_str("; "),
            '？' => o.push_str("? "),
            '«' | '《' | '「' | '【' => o.push_str(" “"),
            '»' | '》' | '」' | '】' => o.push_str("” "),
            '（' => o.push_str(" ("),
            '）' => o.push_str(") "),
            c => o.push(c),
        }
    }
    o.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_cn2an() {
        assert_eq!(an2cn_transform("1299"), "一千二百九十九");
        assert_eq!(an2cn_transform("10"), "十");
        assert_eq!(an2cn_transform("100010"), "十万零一十");
        assert_eq!(an2cn_transform("3.5%"), "百分之三点五");
        assert_eq!(an2cn_transform("2026年12月21日"), "二零二六年十二月二十一日");
        assert_eq!(an2cn_transform("3-5个"), "三到五个");
        assert_eq!(an2cn_transform("1/3"), "三分之一");
    }

    #[test]
    fn clean_up_before_numbers() {
        assert_eq!(prenorm("¥1,299"), "1299元");
        assert_eq!(prenorm("14:30"), "14点30分");
        assert_eq!(prenorm("7:05"), "7点零5分");
        assert_eq!(prenorm("-3℃到5℃"), "零下3摄氏度到5摄氏度");
    }

    #[test]
    fn punctuation_maps_like_misaki() {
        assert_eq!(map_punctuation("好的，走吧。"), "好的, 走吧.");
    }

    /// Needs the data files; set MANDARIN_DATA to their folder, otherwise skipped.
    #[test]
    fn whole_sentence() {
        let Ok(dir) = std::env::var("MANDARIN_DATA") else { return };
        let m = Mandarin::load(Path::new(&dir)).unwrap();
        assert_eq!(m.phonemes("长大了，你好吗？"), "ꭧa↓ŋta↘ lɤ, ni↓xau↓ ma?");
        assert_eq!(m.phonemes("我们一起去银行吧！"), "wo↓mən i↘ʨʰi↓ ʨʰy↘ i↗nxa↗ŋ pa!");
    }
}

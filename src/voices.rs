//! Pano's voices: the four Kokoro voices the owner picked, the voice model's files (downloaded
//! once), and turning a sentence into sound with the places it may stop (ends of syllables and
//! words, for interrupting, interrupt.rs).

use crate::neural::kokoro::{Kokoro, Trace, Weights, FRAME, MAX_IDS};
use crate::pronounce::other::Other;
use crate::pronounce::{Language, Pronouncer};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// The voice Pano uses until you pick another (chosen by the owner, Dec 20, 2026).
pub const DEFAULT_VOICE: &str = "af_heart";

#[derive(Debug, PartialEq)]
pub struct VoiceInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// How it's described when listing them.
    pub who: &'static str,
    pub british: bool,
    pub man: bool,
    /// Its language (lang/*.rs `code`).
    pub lang: &'static str,
}

pub const VOICES: &[VoiceInfo] = &[
    VoiceInfo { id: "af_heart", name: "Heart", who: "an American woman", british: false, man: false, lang: "en" },
    VoiceInfo { id: "am_fenrir", name: "Fenrir", who: "an American man", british: false, man: true, lang: "en" },
    VoiceInfo { id: "bf_isabella", name: "Isabella", who: "a British woman", british: true, man: false, lang: "en" },
    VoiceInfo { id: "bm_fable", name: "Fable", who: "a British man", british: true, man: true, lang: "en" },
];

/// The voices in Pano's other languages (plan part I), a woman and a man where Kokoro has both;
/// each language's are downloaded only when it's picked ([`PACKS`]). Kokoro's own grades for
/// these are lower than for the English voices (C and D against Heart's A).
pub const OTHER_VOICES: &[VoiceInfo] = &[
    VoiceInfo { id: "ef_dora", name: "Dora", who: "a woman", british: false, man: false, lang: "es" },
    VoiceInfo { id: "em_alex", name: "Alex", who: "a man", british: false, man: true, lang: "es" },
    VoiceInfo { id: "ff_siwis", name: "Siwis", who: "a woman", british: false, man: false, lang: "fr" },
    VoiceInfo { id: "if_sara", name: "Sara", who: "a woman", british: false, man: false, lang: "it" },
    VoiceInfo { id: "im_nicola", name: "Nicola", who: "a man", british: false, man: true, lang: "it" },
    VoiceInfo { id: "pf_dora", name: "Dora", who: "a woman", british: false, man: false, lang: "pt-BR" },
    VoiceInfo { id: "pm_alex", name: "Alex", who: "a man", british: false, man: true, lang: "pt-BR" },
    VoiceInfo { id: "hf_alpha", name: "Alpha", who: "a woman", british: false, man: false, lang: "hi" },
    VoiceInfo { id: "hm_omega", name: "Omega", who: "a man", british: false, man: true, lang: "hi" },
    VoiceInfo { id: "jf_alpha", name: "Alpha", who: "a woman", british: false, man: false, lang: "ja" },
    VoiceInfo { id: "jm_kumo", name: "Kumo", who: "a man", british: false, man: true, lang: "ja" },
    VoiceInfo { id: "zf_xiaoxiao", name: "Xiaoxiao", who: "a woman", british: false, man: false, lang: "zh" },
    VoiceInfo { id: "zm_yunxi", name: "Yunxi", who: "a man", british: false, man: true, lang: "zh" },
];

/// Whether `id` is one of Pano's voices ([`info`] falls back to the default voice for any other).
pub fn known(id: &str) -> bool {
    VOICES.iter().chain(OTHER_VOICES).any(|v| v.id == id)
}

/// A mix of Pano's voices written `id*weight+id*weight` (weights above zero, scaled to sum to one),
/// or None when `spec` isn't one: a voice id isn't, nor is a mix naming a voice Pano doesn't have.
pub fn mix_of(spec: &str) -> Option<Vec<(&str, f32)>> {
    if !spec.contains('*') {
        return None;
    }
    let mut out = Vec::new();
    for part in spec.split('+') {
        let (id, w) = part.split_once('*')?;
        let w: f32 = w.trim().parse().ok().filter(|w: &f32| w.is_finite() && *w > 0.0)?;
        let id = id.trim();
        if !known(id) {
            return None;
        }
        out.push((id, w));
    }
    let sum: f32 = out.iter().map(|(_, w)| w).sum();
    out.iter_mut().for_each(|(_, w)| *w /= sum);
    Some(out)
}

pub fn info(id: &str) -> &'static VoiceInfo {
    VOICES.iter().chain(OTHER_VOICES).find(|v| v.id == id).unwrap_or(&VOICES[0])
}

/// The voices in the language Pano speaks now.
pub fn here() -> impl Iterator<Item = &'static VoiceInfo> {
    let code = crate::lang::current().code;
    VOICES.iter().chain(OTHER_VOICES).filter(move |v| v.lang == code)
}

/// The voice to speak in: the chosen one when it's in the current language, else the language's
/// first voice (a man's when the chosen one was a man's and the language has one).
pub fn for_language(chosen: &str) -> &'static str {
    let c = info(chosen);
    let l = crate::lang::current();
    if c.lang == l.code {
        return c.id;
    }
    here().find(|v| v.man == c.man).or_else(|| here().next()).map(|v| v.id).unwrap_or(DEFAULT_VOICE)
}

/// Each other language's download: its voices, and for Japanese and Mandarin the files their
/// pronunciation reads (gzipped; read as they are, pronounce/data.rs `read_in`). On Projord's
/// download server under [`REPO`]/<code>; checked by SHA-256.
pub const PACKS: &[(&str, &[(&str, &str)])] = &[
    ("es", &[("voices.safetensors", "0fd955418820adfbb53f61223b7875fa559c9729e8c81d96fee0396329a44731")]),
    ("fr", &[("voices.safetensors", "40955aca9ebb5efbbd845ede43b90ef4e8c0b5967672c423b8a553cd5d47e3e3")]),
    ("it", &[("voices.safetensors", "1607416d38d8d9160becf28094a1e35fa098f47dfa113c670c8c6bb455755a3f")]),
    ("pt-BR", &[("voices.safetensors", "b1f21963ea5ed531c49d2d69462bea2bd16bd6c3eecdacf1dcddcaf057131324")]),
    ("hi", &[("voices.safetensors", "5c805a9d4942f93ac181027a78814cfcceed86fd3b14932be55e261c1a995a31")]),
    (
        "ja",
        &[
            ("voices.safetensors", "26567a9547535a913ed9bf21b17f31e26d1d9bd02cf5bd5016e61e9748cbd92a"),
            ("ja.dic.gz", "603b3df0e26e6b66b5b2710ca784d64cb38b5387f41a896e95d6b924a54b2a94"),
        ],
    ),
    (
        "zh",
        &[
            ("voices.safetensors", "128c1a2599a5ea2ad82e38f2825330db660e2098b61a926ddd77674fc969b98e"),
            ("chars.txt.gz", "23da2ee4fb328b7de860c4272f42c5de295b79433599b1c7ac4bd663d02b42b9"),
            ("hmm.txt.gz", "5cc64aa5d626d90bcf9c4ef075befb6c8fd761c22095b785f6821ee875a92f05"),
            ("phrases.txt.gz", "cdbfe245e0fad766790ea2c66b8f56ece21aa07ba1d754ceb54ca9e0519cfe90"),
            ("words.txt.gz", "acc49022fa3b1708617608fa0a107af323ba96d76bbc5f7ffb1ad060eb62f3a8"),
        ],
    ),
];

/// A language's folder inside the voice's.
pub fn pack_dir(code: &str) -> PathBuf {
    dir().join(code)
}

/// Downloads a language's voices and pronunciation files, when missing or changed. When the
/// download fails but the files an earlier version downloaded are here ([`REPLACED`]), the
/// language speaks with those and the new ones come at a later try.
pub fn ensure_pack(code: &str) -> Result<()> {
    let Some((_, list)) = PACKS.iter().find(|(c, _)| *c == code) else { return Ok(()) };
    let to = pack_dir(code);
    std::fs::create_dir_all(&to)?;
    let files: Vec<crate::fetch::File> = list.iter().map(|(f, sha)| crate::fetch::File::new(f, to.join(f), sha)).collect();
    let source = format!("{REPO}/{code}"); // gate: fetch::get checks each source
    let stop = std::sync::atomic::AtomicBool::new(false);
    let got = crate::fetch::get("Pano's voice", &[source.as_str()], &files, &stop, &|_| {});
    usable_anyway(got, &to, list)
}

/// Files earlier versions downloaded, by the file that replaces each: (new, old). The old one is
/// read while the new one isn't here, and removed once it is (items.rs `leftovers_in`).
pub const REPLACED: &[(&str, &str)] = &[
    ("us_gold.json.gz", "us_gold.json"),
    ("gb_gold.json.gz", "gb_gold.json"),
    ("tagger-f16.bin", "tagger.bin"),
    ("guess_us-q8.bin", "guess_us.bin"),
    ("guess_gb-q8.bin", "guess_gb.bin"),
    ("ja.dic.gz", "ja.dic"),
    ("chars.txt.gz", "chars.txt"),
    ("hmm.txt.gz", "hmm.txt"),
    ("phrases.txt.gz", "phrases.txt"),
    ("words.txt.gz", "words.txt"),
];

/// Whether each of `list` is in `dir`, or the file it replaced is.
fn usable(dir: &Path, list: &[(&str, &str)]) -> bool {
    list.iter().all(|(f, _)| dir.join(f).is_file() || REPLACED.iter().any(|(new, old)| new == f && dir.join(old).is_file()))
}

/// A failed download is no failure while the files earlier versions downloaded are all here.
fn usable_anyway(got: Result<()>, dir: &Path, list: &[(&str, &str)]) -> Result<()> {
    match got {
        Err(e) if usable(dir, list) => {
            crate::logs::append("voice", &format!("speaking with the files already here; the new ones download later: {e:#}"));
            Ok(())
        }
        other => other,
    }
}

/// The model's phoneme symbols and their ids (Kokoro v1.0's config.json).
const VOCAB: &[(char, usize)] = &[('\u{3b}', 1), ('\u{3a}', 2), ('\u{2c}', 3), ('\u{2e}', 4), ('\u{21}', 5), ('\u{3f}', 6), ('\u{2014}', 9), ('\u{2026}', 10), ('\u{22}', 11), ('\u{28}', 12), ('\u{29}', 13), ('\u{201c}', 14), ('\u{201d}', 15), ('\u{20}', 16), ('\u{303}', 17), ('\u{2a3}', 18), ('\u{2a5}', 19), ('\u{2a6}', 20), ('\u{2a8}', 21), ('\u{1d5d}', 22), ('\u{ab67}', 23), ('\u{41}', 24), ('\u{49}', 25), ('\u{4f}', 31), ('\u{51}', 33), ('\u{53}', 35), ('\u{54}', 36), ('\u{57}', 39), ('\u{59}', 41), ('\u{1d4a}', 42), ('\u{61}', 43), ('\u{62}', 44), ('\u{63}', 45), ('\u{64}', 46), ('\u{65}', 47), ('\u{66}', 48), ('\u{68}', 50), ('\u{69}', 51), ('\u{6a}', 52), ('\u{6b}', 53), ('\u{6c}', 54), ('\u{6d}', 55), ('\u{6e}', 56), ('\u{6f}', 57), ('\u{70}', 58), ('\u{71}', 59), ('\u{72}', 60), ('\u{73}', 61), ('\u{74}', 62), ('\u{75}', 63), ('\u{76}', 64), ('\u{77}', 65), ('\u{78}', 66), ('\u{79}', 67), ('\u{7a}', 68), ('\u{251}', 69), ('\u{250}', 70), ('\u{252}', 71), ('\u{e6}', 72), ('\u{3b2}', 75), ('\u{254}', 76), ('\u{255}', 77), ('\u{e7}', 78), ('\u{256}', 80), ('\u{f0}', 81), ('\u{2a4}', 82), ('\u{259}', 83), ('\u{25a}', 85), ('\u{25b}', 86), ('\u{25c}', 87), ('\u{25f}', 90), ('\u{261}', 92), ('\u{265}', 99), ('\u{268}', 101), ('\u{26a}', 102), ('\u{29d}', 103), ('\u{26f}', 110), ('\u{270}', 111), ('\u{14b}', 112), ('\u{273}', 113), ('\u{272}', 114), ('\u{274}', 115), ('\u{f8}', 116), ('\u{278}', 118), ('\u{3b8}', 119), ('\u{153}', 120), ('\u{279}', 123), ('\u{27e}', 125), ('\u{27b}', 126), ('\u{281}', 128), ('\u{27d}', 129), ('\u{282}', 130), ('\u{283}', 131), ('\u{288}', 132), ('\u{2a7}', 133), ('\u{28a}', 135), ('\u{28b}', 136), ('\u{28c}', 138), ('\u{263}', 139), ('\u{264}', 140), ('\u{3c7}', 142), ('\u{28e}', 143), ('\u{292}', 147), ('\u{294}', 148), ('\u{2c8}', 156), ('\u{2cc}', 157), ('\u{2d0}', 158), ('\u{2b0}', 162), ('\u{2b2}', 164), ('\u{2193}', 169), ('\u{2192}', 171), ('\u{2197}', 172), ('\u{2198}', 173), ('\u{1d7b}', 177)];

fn id_of(c: char) -> Option<usize> {
    VOCAB.iter().find(|(v, _)| *v == c).map(|(_, i)| *i)
}

/// Whether the voice has a symbol for this sound.
pub(crate) fn has_symbol(c: char) -> bool {
    id_of(c).is_some()
}

/// Vowel symbols: each is the centre of one syllable (diphthongs are one symbol in misaki).
pub(crate) fn is_vowel(c: char) -> bool {
    "AIOQWYaeiouæɑɐɒɔəɚɛɜɝɪʊʌᵊɨɯøœɤ".contains(c)
}

fn is_mark(c: char) -> bool {
    matches!(c, 'ˈ' | 'ˌ' | 'ː')
}

fn is_letter(c: char) -> bool {
    !(c == ' ' || ";:,.!?—…\"()“”".contains(c))
}

/// Where it may stop, as sample offsets: the end of every word, and inside a word where its
/// next syllable would begin. `chars` are the phoneme symbols spoken, each with its length in
/// samples.
pub fn stop_marks(chars: &[(char, usize)]) -> Vec<usize> {
    let mut ends = vec![0usize; chars.len()];
    let mut t = 0;
    for (i, (_, n)) in chars.iter().enumerate() {
        t += n;
        ends[i] = t;
    }
    let mut marks = vec![];
    let mut i = 0;
    while i < chars.len() {
        if !is_letter(chars[i].0) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_letter(chars[i].0) {
            i += 1;
        }
        let word = start..i;
        let nuclei: Vec<usize> = word.clone().filter(|&j| is_vowel(chars[j].0)).collect();
        for w in nuclei.windows(2) {
            let (a, b) = (w[0], w[1]);
            let cons: Vec<usize> = (a + 1..b).filter(|&j| !is_mark(chars[j].0) && !is_vowel(chars[j].0)).collect();
            // One consonant between two vowels starts the next syllable; of two or more, the
            // first closes this one ("is" ends with its "z"; "pick-er", "sent-ence").
            let last = if cons.len() <= 1 {
                // Keep a length mark with its vowel.
                let mut k = a;
                while k + 1 < b && chars[k + 1].0 == 'ː' {
                    k += 1;
                }
                k
            } else {
                cons[0]
            };
            marks.push(ends[last]);
        }
        marks.push(ends[i - 1]);
    }
    marks
}

/// The model and the voices, loaded once.
pub struct Model {
    kokoro: Kokoro,
    styles: RwLock<HashMap<String, Arc<Vec<f32>>>>,
    us: OnceLock<Result<Pronouncer, String>>,
    gb: OnceLock<Result<Pronouncer, String>>,
    /// The other languages' pronunciation, each loaded the first time it's needed.
    others: Mutex<HashMap<&'static str, Arc<Other>>>,
    /// The voice's folder.
    dir: PathBuf,
    /// When British pronunciation was last asked for while missing, and whether its download is
    /// running ([`GB_FILES`]).
    /// When the British pronunciation's download last started and whether it's running; the
    /// condvar wakes a line waiting for it when it ends.
    gb_fetch: Arc<(Mutex<(Option<std::time::Instant>, bool)>, std::sync::Condvar)>,
}

/// A sentence turned into sound.
pub struct Spoken {
    pub samples: Vec<f32>,
    /// Sample offsets it may stop at (see [`stop_marks`]).
    pub marks: Vec<usize>,
    /// The quiet the model puts before the first sound and after the last, in samples.
    pub lead: usize,
    pub trail: usize,
}

/// The fade at a join between two pieces of one sentence: 4 ms, too short to hear, long enough
/// not to click.
const JOIN_FADE: usize = 96;
/// Quiet kept before the first sound of a reply, and at a join: 50 ms, so a sound that starts
/// softly (a breath, an "h") isn't cut.
pub const KEEP_LEAD: usize = 1_200;

impl Spoken {
    /// Ends where the last sound does: the piece that follows carries on the same sentence.
    pub fn trim_end(&mut self) {
        let keep = self.samples.len().saturating_sub(self.trail);
        self.samples.truncate(keep);
        let n = JOIN_FADE.min(keep);
        for (i, v) in self.samples[keep - n..].iter_mut().enumerate() {
            *v *= 1.0 - (i + 1) as f32 / n as f32;
        }
        self.marks.retain(|&m| m <= keep);
        self.trail = 0;
    }

    /// Starts just before the first sound (`keep` samples of the quiet left): the model puts a
    /// third of a second or more of quiet before every sentence, which is only right between
    /// sentences.
    pub fn trim_start(&mut self, keep: usize) {
        let cut = self.lead.saturating_sub(keep).min(self.samples.len());
        self.samples.drain(..cut);
        let n = JOIN_FADE.min(self.samples.len());
        for (i, v) in self.samples[..n].iter_mut().enumerate() {
            *v *= i as f32 / n as f32;
        }
        self.marks = self.marks.iter().filter(|&&m| m > cut).map(|&m| m - cut).collect();
        self.lead -= cut;
    }
}

/// Words that start a new part of a sentence, where a short pause sounds natural ("I opened it,
/// but it's empty").
const TURNS: &[&str] = &["but", "so", "because", "although", "though", "since", "unless", "which", "while", "whereas"];

/// The first few words of a long sentence, to say on their own so Pano starts talking sooner,
/// and the rest, made while they play. Breaks only where the sentence already pauses: a comma,
/// colon, semicolon or dash among its first eight words ("Jordan," on its own is fine), or before "but", "so", "because" and
/// the like (given a comma there). A question breaks only at its own punctuation, so its
/// rise stays with its last words. None when the sentence is short enough to start at once.
pub fn first_piece(sentence: &str) -> Option<(String, String)> {
    let words: Vec<&str> = sentence.split_whitespace().collect();
    if words.len() < 5 {
        return None;
    }
    let question = sentence.trim_end().ends_with('?');
    let room = |head: usize| head >= 1 && words.len() - head >= 3;
    let join = |a: &[&str]| a.join(" ");
    for i in 0..words.len().min(8) {
        let w = words[i];
        let head = i + 1;
        if w.ends_with([',', ';', ':', '\u{2014}']) && room(head) {
            return Some((join(&words[..head]), join(&words[head..])));
        }
        // A dash standing between words: "Done \u{2014} it's open".
        if matches!(w, "\u{2014}" | "-" | "\u{2013}") && room(i) {
            return Some((format!("{} \u{2014}", join(&words[..i])), join(&words[head..])));
        }
    }
    if question {
        return None;
    }
    (3..words.len().min(9))
        .find(|&i| {
            let w = words[i].to_lowercase();
            let prev = words[i - 1];
            TURNS.contains(&w.as_str()) && !prev.ends_with([',', ';', ':', '.']) && words.len() - i >= 3
        })
        .map(|i| (format!("{},", join(&words[..i])), join(&words[i..])))
}

/// The voice's folder under Panoram's models folder.
pub const DIR: &str = "voice";

pub fn dir() -> PathBuf {
    crate::config::models_dir().join(DIR)
}

/// Where the files come from: Projord's download server (Kokoro-82M's weights with weight norm
/// folded in, stored at half precision, the four voices, and the pronunciation files: the
/// dictionary gzipped, the tagger at half precision and the unknown-word model at 8 bits), with
/// the same files on Hugging Face when it can't be reached. The full build carries them
/// (bundle.rs). Each file is checked against its SHA-256 wherever it came from (fetch.rs).
pub const REPO: &str = "https://builds.projord.com/models/kokoro-82m-panoram-f16";
pub const BACKUP: &str = "https://huggingface.co/projord/kokoro-82m-panoram-f16/resolve/main";
pub const SOURCES: [&str; 2] = [REPO, BACKUP];

/// Each file and its SHA-256. The weights are stored at half precision (164 MB, half the 32-bit
/// file; the arithmetic stays 32-bit): the owner heard no difference, and the sound measured
/// 0.3 to 0.75 dB apart in the audible range, the same length to the sample (Dec 22, 2026,
/// `half_precision_ab`). Earlier releases keep reading the 32-bit folder (kokoro-82m-panoram);
/// everyone already set up downloads the new file once, as its SHA-256 changed.
pub const FILES: &[(&str, &str)] = &[
    ("kokoro.safetensors", "82e2cbef05da2a5038be3d8d9c939bdfd17729c7364d9554e31e756a771b3e9e"),
    ("voices.safetensors", "59f431c8ea0e78a8d6c8807d482860d4098e5c80803f27dd1c828431d55441cf"),
    ("us_gold.json.gz", "7798de4f852303b694e8bcd7b77ef809c8ec10b10a1deb4f3c7a648b40810415"),
    ("tagger-f16.bin", "35cbc1fc517926bcf2e6b71f428a549a737bba8c46c5f5cedbae04f21da40a91"),
    ("tagger_labels.txt", "b79457e307ea2d9264fb6dd79c83f75af636cb51bf05b513541536bcd16acea8"),
    ("guess_us-q8.bin", "ebf803cba8c8fc2a580fba4fb23ae125016dcbed05d976f6bf5e0536fb68027e"),
];

/// British English pronunciation (6.6 MB), from the same place as [`FILES`]. Only the British
/// voices use it, so it isn't in the download: it comes the first time one of them speaks (owner,
/// Dec 23, 2026). Until it's on this computer, those voices' lines are said in the default voice,
/// so setup and everything else work offline.
pub const GB_FILES: &[(&str, &str)] = &[
    ("gb_gold.json.gz", "41ccecd80b92cf069e8e5f067f760a97aa91bf459312be2a7e26c7b42b637c33"),
    ("guess_gb-q8.bin", "d148f5622e45fa545ceda12cec967ce8b067a2783bbf1df20f1cd127e5d4a489"),
];

/// Whether British pronunciation can be read from `dir`: these files, or the ones they replaced
/// (a download lands under its own name only once its SHA-256 checks out, fetch.rs).
pub fn gb_ready(dir: &Path) -> bool {
    usable(dir, GB_FILES)
}

/// How long after a failed British download (offline, say) the next British line tries again.
const GB_RETRY: std::time::Duration = std::time::Duration::from_secs(60);
/// How long a British line waits for that download before it's said in the default voice.
const GB_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// The files, in `dir`.
pub fn files(dir: &Path) -> Vec<crate::fetch::File> {
    FILES.iter().map(|(f, sha)| crate::fetch::File::new(f, dir.join(f), sha)).collect()
}

/// Copies or downloads whatever's missing or changed (the progress widget shows the download).
/// Offline with an earlier version's files, Pano speaks with those ([`REPLACED`]).
pub fn ensure(dir: &Path) -> Result<()> {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let got = crate::fetch::get("Pano's voice", &SOURCES, &files(dir), &stop, &|_| {});
    usable_anyway(got, dir, FILES)
}

impl Model {
    pub fn load(dir: &Path) -> Result<Model> {
        Model::load_with(dir, &dir.join("kokoro.safetensors"))
    }

    /// The voice with another weights file, such as the 8-bit copy in the listening test
    /// (`eight_bit_ab`); the voices and pronunciation still come from `dir`.
    pub fn load_with(dir: &Path, weights: &Path) -> Result<Model> {
        crate::pronounce::data::set_dir(dir);
        let kokoro = Kokoro::load(Weights::read(weights)?)?;
        let v = Weights::read(&dir.join("voices.safetensors"))?;
        let mut styles = HashMap::new();
        for info in VOICES {
            let (shape, s) = v.get(info.id).with_context(|| format!("voice {}", info.id))?;
            if shape.iter().product::<usize>() != 510 * 256 {
                bail!("voice {} has the wrong size", info.id);
            }
            styles.insert(info.id.to_string(), Arc::new(s.clone()));
        }
        Ok(Model {
            kokoro,
            styles: RwLock::new(styles),
            us: OnceLock::new(),
            gb: OnceLock::new(),
            others: Mutex::new(HashMap::new()),
            dir: dir.to_path_buf(),
            gb_fetch: Arc::new((Mutex::new((None, false)), std::sync::Condvar::new())),
        })
    }

    /// The voice to speak in: `voice`, or the default voice while a British voice's pronunciation
    /// isn't here. Then it starts that download (once a minute at most while it fails) and waits
    /// for it up to [`GB_WAIT`] after it started: online, the 14 MB usually arrive in that time
    /// and the British voice speaks; offline, the line goes on at once in the default voice.
    fn voice_now<'a>(&self, voice: &'a str) -> &'a str {
        if !info(voice).british || GB_FILES.iter().all(|(f, _)| self.dir.join(f).is_file()) {
            return voice;
        }
        if let Ok(mut f) = self.gb_fetch.0.lock() {
            let (last, running) = *f;
            if !running && last.is_none_or(|t| t.elapsed() > GB_RETRY) {
                *f = (Some(std::time::Instant::now()), true);
                let (dir, state) = (self.dir.clone(), self.gb_fetch.clone());
                let _ = std::thread::Builder::new().name("british pronunciation".into()).spawn(move || {
                    let files: Vec<crate::fetch::File> = GB_FILES.iter().map(|(f, sha)| crate::fetch::File::new(f, dir.join(f), sha)).collect();
                    let stop = std::sync::atomic::AtomicBool::new(false);
                    let r = crate::fetch::get("Pano's British voice", &SOURCES, &files, &stop, &|_| {});
                    crate::logs::append("voice", &match r {
                        Ok(()) => "British pronunciation downloaded".to_string(),
                        Err(e) => format!("British pronunciation not downloaded yet: {e:#}"),
                    });
                    if let Ok(mut f) = state.0.lock() {
                        f.1 = false;
                    }
                    state.1.notify_all();
                });
            }
        }
        // An earlier version's British files speak while the new ones download.
        if gb_ready(&self.dir) {
            return voice;
        }
        // Until the download ends, or GB_WAIT after it started.
        if let Ok(f) = self.gb_fetch.0.lock() {
            if let (Some(t), true) = *f {
                let left = GB_WAIT.saturating_sub(t.elapsed());
                let _ = self.gb_fetch.1.wait_timeout_while(f, left, |f| f.1);
            }
        }
        if gb_ready(&self.dir) {
            voice
        } else {
            DEFAULT_VOICE
        }
    }

    /// Loads another language's voices and pronunciation from its folder (after [`ensure_pack`]).
    pub fn add_language(&self, code: &str) -> Result<Arc<Other>> {
        let lang = crate::lang::by_code(code).ok_or_else(|| anyhow!("no language {code}"))?;
        if let Some(o) = self.others.lock().map_err(|_| anyhow!("pronunciation lock"))?.get(lang.code) {
            return Ok(o.clone());
        }
        let dir = pack_dir(lang.code);
        let t = std::time::Instant::now();
        let v = Weights::read(&dir.join("voices.safetensors"))?;
        let mut styles = self.styles.write().map_err(|_| anyhow!("voices lock"))?;
        for info in OTHER_VOICES.iter().filter(|v| v.lang == lang.code) {
            let (shape, s) = v.get(info.id).with_context(|| format!("voice {}", info.id))?;
            if shape.iter().product::<usize>() != 510 * 256 {
                bail!("voice {} has the wrong size", info.id);
            }
            styles.insert(info.id.to_string(), Arc::new(s.clone()));
        }
        drop(styles);
        let other = Arc::new(Other::load(lang.code, &dir).map_err(|e| anyhow!("pronunciation: {e}"))?);
        self.others.lock().map_err(|_| anyhow!("pronunciation lock"))?.insert(lang.code, other.clone());
        crate::logs::append("voice", &format!("{} voices and pronunciation loaded in {:.0} ms", lang.english_name, t.elapsed().as_secs_f32() * 1000.0));
        Ok(other)
    }

    fn pronouncer(&self, british: bool) -> Result<&Pronouncer> {
        let cell = if british { &self.gb } else { &self.us };
        cell.get_or_init(|| Pronouncer::load(if british { Language::EnglishGB } else { Language::EnglishUS }))
            .as_ref()
            .map_err(|e| anyhow!("pronunciation: {e}"))
    }

    /// Loads the pronunciation for this voice now, so the first sentence doesn't wait for it.
    pub fn warm(&self, voice: &str) {
        let v = info(self.voice_now(voice));
        if v.lang != "en" {
            let _ = self.add_language(v.lang);
        }
        let _ = self.pronouncer(v.british);
    }

    /// The American English guide's phonemes alone, without the user's own words (projord-ai's
    /// pronunciation card compares native speakers with the guide itself).
    pub fn guide_phonemes(&self, text: &str) -> Result<String> {
        Ok(self.pronouncer(false)?.phonemes(text))
    }

    /// Whether the American English guide has to guess `word` (pronounce/mod.rs `guesses`).
    pub fn guide_guesses(&self, word: &str) -> Result<bool> {
        Ok(self.pronouncer(false)?.guesses(word))
    }

    /// Every line Pano says comes through here: words the user says their own way (their name,
    /// own_words.rs) are said with the sounds learned from them, before the guide.
    pub fn phonemes(&self, voice: &str, text: &str) -> Result<String> {
        let v = info(self.voice_now(voice));
        // Maths signs as words in the voice's language ("12 × 4" is "12 times 4"; pronounce/maths.rs).
        let text = &crate::pronounce::maths::say(text, v.lang);
        if v.lang == "en" {
            let p = self.pronouncer(v.british)?;
            return Ok(match crate::own_words::marked(text) {
                Some(marked) => p.phonemes(&marked),
                None => p.phonemes(text),
            });
        }
        let other = self.add_language(v.lang)?;
        let english = self.pronouncer(false)?;
        // Other languages' guides have no markers: the learned sounds go between the parts.
        let mut out = String::new();
        for piece in crate::own_words::split(text) {
            let ps = match piece {
                crate::own_words::Piece::Text(t) if t.trim().is_empty() => continue,
                crate::own_words::Piece::Text(t) => other.phonemes(&t, &|t| english.phonemes(t)),
                crate::own_words::Piece::Sounds { sounds, .. } => sounds,
            };
            if !out.is_empty() && !ps.starts_with(|c: char| ",.!?;:".contains(c)) {
                out.push(' ');
            }
            out.push_str(ps.trim());
        }
        Ok(out)
    }

    /// One sentence in a voice, with the pitch its words call for at the end (a yes/no question
    /// rises, intonation.rs). Longer than the model takes in one pass, it's split at spaces.
    pub fn say(&self, voice: &str, text: &str, speed: f32) -> Result<Spoken> {
        self.say_with(voice, text, speed, crate::intonation::contour(crate::intonation::lang_of_voice(voice), text))
    }

    /// A sentence, or a piece of one, with the end's pitch given: a sentence said in pieces takes
    /// the whole sentence's contour on its last piece.
    pub fn say_with(&self, voice: &str, text: &str, speed: f32, contour: crate::intonation::Contour) -> Result<Spoken> {
        self.say_shaped(voice, text, speed, &contour.into())
    }

    /// A sentence, or a piece of one, said in `shape` (intonation.rs: its end, tone, emphasis
    /// and list rises, counted in `text`). The tone's pace multiplies `speed`.
    pub fn say_shaped(&self, voice: &str, text: &str, speed: f32, shape: &crate::intonation::Shape) -> Result<Spoken> {
        let voice = self.voice_now(voice);
        let ps = self.phonemes(voice, text)?;
        self.make(voice, &ps, speed * shape.tone.pace(), shape.clone(), None)
    }

    #[cfg(test)]
    pub fn say_phonemes(&self, voice: &str, ps: &str, speed: f32) -> Result<Spoken> {
        self.make(voice, ps, speed, crate::intonation::Contour::Level, None)
    }

    /// A sentence in a mix of voices (`mix_of`), for training clips with many speakers: said with
    /// the first voice's pronunciation, in the weighted average of the voices' styles.
    pub fn say_mix(&self, spec: &str, text: &str, speed: f32) -> Result<Spoken> {
        let mix = mix_of(spec).ok_or_else(|| anyhow!("not a mix of voices: {spec}"))?;
        for (id, _) in &mix {
            let v = info(id);
            if v.lang != "en" {
                self.add_language(v.lang)?;
            }
        }
        let styles = self.styles.read().map_err(|_| anyhow!("voices lock"))?;
        let mut pack = vec![0.0f32; 510 * 256];
        for (id, w) in &mix {
            let s = styles.get(*id).ok_or_else(|| anyhow!("no voice {id}"))?;
            for (p, x) in pack.iter_mut().zip(s.iter()) {
                *p += w * x;
            }
        }
        drop(styles);
        let ps = self.phonemes(mix[0].0, text)?;
        let shape = crate::intonation::shape(crate::intonation::lang_of_voice(mix[0].0), text, crate::intonation::Tone::Plain);
        self.make_from(&pack, &ps, speed, shape, None)
    }

    /// `seed` fixes the model's random numbers, so two runs can be compared by ear.
    fn make(&self, voice: &str, ps: &str, speed: f32, shape: impl Into<crate::intonation::Shape>, seed: Option<u64>) -> Result<Spoken> {
        let style_pack = self.styles.read().ok().and_then(|s| s.get(info(voice).id).cloned()).ok_or_else(|| anyhow!("no voice {voice}"))?;
        self.make_from(&style_pack, ps, speed, shape, seed)
    }

    fn make_from(&self, style_pack: &[f32], ps: &str, speed: f32, shape: impl Into<crate::intonation::Shape>, seed: Option<u64>) -> Result<Spoken> {
        let shape: crate::intonation::Shape = shape.into();
        let chars: Vec<char> = ps.chars().filter(|&c| id_of(c).is_some()).collect();
        let mut out = Spoken { samples: vec![], marks: vec![], lead: 0, trail: 0 };
        let pieces = split_ids(&chars, MAX_IDS - 2);
        let last = pieces.len().saturating_sub(1);
        // Emphasis and list rises are placed by counting words and commas: in the phonemes when
        // they have as many as the text, else left out.
        let ps_words = |p: &[char]| p.split(|&c| c == ' ').filter(|w| w.iter().any(|c| c.is_alphabetic())).count();
        let ps_commas = |p: &[char]| p.iter().filter(|&&c| c == ',').count();
        let mut shape = shape;
        if ps_words(&chars) != shape.words {
            shape.emphasis.clear();
        }
        if ps_commas(&chars) != shape.commas {
            shape.list.clear();
        }
        let (mut words_before, mut commas_before) = (0, 0);
        for (n, piece) in pieces.into_iter().enumerate() {
            let (w, c) = (ps_words(piece), ps_commas(piece));
            let here = shape.slice(words_before..words_before + w, commas_before..commas_before + c, n == last);
            (words_before, commas_before) = (words_before + w, commas_before + c);
            let ids: Vec<usize> = piece.iter().filter_map(|&c| id_of(c)).collect();
            if ids.is_empty() {
                continue;
            }
            let row = (ids.len() - 1).min(509);
            let style = &style_pack[row * 256..(row + 1) * 256];
            let mut trace = Trace { seed, ..Default::default() };
            // The piece's part of the shape; the end's pitch goes on the last piece, the one the
            // sentence ends in.
            if !here.plain() {
                let (spoken, shaped) = (piece.to_vec(), here.clone());
                trace.lengths = Some(Box::new(move |durs: &mut [usize]| crate::intonation::shape_lengths(&shaped, &spoken, durs)));
                let spoken = piece.to_vec();
                trace.pitch = Some(Box::new(move |f0: &mut [f32], loud: &mut [f32], durs: &[usize]| crate::intonation::shape_curve(&here, &spoken, f0, loud, durs)));
            }
            let (samples, durs) = self.kokoro.speak(&ids, style, speed, &mut trace)?;
            // durs has the two ends; the phonemes are in between.
            let timed: Vec<(char, usize)> = piece.iter().zip(&durs[1..]).map(|(&c, &d)| (c, d * FRAME)).collect();
            let base = out.samples.len() + durs[0] * FRAME;
            out.marks.extend(stop_marks(&timed).into_iter().map(|m| m + base));
            if n == 0 {
                out.lead = durs[0] * FRAME;
            }
            if n == last {
                out.trail = durs.last().map_or(0, |d| d * FRAME).min(samples.len());
            }
            out.samples.extend(samples);
        }
        Ok(out)
    }
}

/// Splits phonemes into pieces the model takes in one pass, at spaces.
fn split_ids(chars: &[char], max: usize) -> Vec<&[char]> {
    let mut out = vec![];
    let mut rest = chars;
    while rest.len() > max {
        let cut = rest[..max].iter().rposition(|&c| c == ' ').filter(|&p| p > 0).unwrap_or(max);
        out.push(&rest[..cut]);
        rest = &rest[cut..];
        while rest.first() == Some(&' ') {
            rest = &rest[1..];
        }
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// A reply split into sentences, each spoken as it's ready: bullet points and lines are their own
/// sentences.
pub fn sentences(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['•', '-', '*']).trim();
        if line.is_empty() {
            continue;
        }
        let mut cur = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            cur.push(c);
            let end = matches!(c, '.' | '!' | '?' | '…') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
            // "e.g." and "Dr." aren't ends: a lower-case letter follows.
            let next_lower = chars.get(i + 2).is_some_and(|n| n.is_lowercase());
            if end && !next_lower && cur.trim().chars().filter(|c| c.is_alphanumeric()).count() > 1 {
                out.push(cur.trim().to_string());
                cur.clear();
            }
        }
        if !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
        }
    }
    out
}

/// "What voices are there?"
pub fn asks_list(text: &str) -> bool {
    let t = norm(text);
    const ASKS: &[&str] = &[
        "what voices are there", "what voices do you have", "which voices are there", "which voices do you have",
        "list voices", "list the voices", "list your voices", "what voices can you use", "what voices can i pick",
        "what voices can i choose", "show me the voices", "what are the voices", "what are your voices", "voices",
        "what other voices are there", "what other voices do you have", "change your voice", "change voice",
        "what voices can i hear", "let me hear the voices", "let me hear your voices", "can i hear the voices",
    ];
    ASKS.iter().any(|a| norm(a) == t)
}

/// What Pano says for "what voices are there?": each voice introduces itself in its own voice,
/// between a line before and after in the current one. Draft lines, for the owner to refine.
pub fn list_lines(current: &str) -> Vec<(&'static str, String)> {
    let me = info(current).id;
    let mut out = vec![(me, "Here they are.".to_string())];
    out.extend(here().map(|v| (v.id, format!("Hi, I'm {}.", v.name))));
    out.push((me, "Which one would you like?".to_string()));
    out
}

/// What a voice says when you ask to hear it, without switching to it. A draft line.
pub fn sample_line(v: &VoiceInfo) -> String {
    format!("Hi, I'm {}. This is how I'd sound reading your replies.", v.name)
}

/// The voice described by these (normalised) words: a name, or "British", "American", "man",
/// "woman" in any mix.
fn described(words: &[&str]) -> Option<&'static VoiceInfo> {
    if let Some(v) = here().find(|v| words.contains(&v.name.to_lowercase().as_str())) {
        return Some(v);
    }
    // "Change back to your default voice": the voice Pano starts with in this language.
    if ["default", "original", "standard"].iter().any(|w| words.contains(w)) {
        return here().find(|v| v.id == DEFAULT_VOICE).or_else(|| here().next());
    }
    let british = ["british", "english", "uk"].iter().any(|w| words.contains(w));
    let american = ["american", "us", "usa"].iter().any(|w| words.contains(w));
    let man = ["man", "man's", "mans", "male", "guy", "guy's", "men"].iter().any(|w| words.contains(w));
    let woman = ["woman", "woman's", "womans", "female", "lady", "lady's", "women", "girl"].iter().any(|w| words.contains(w));
    if !(british || american || man || woman) {
        return None;
    }
    here().find(|v| (!british || v.british) && (!american || !v.british) && (!man || v.man) && (!woman || !v.man))
}

/// "Switch to the British man's voice", "use Fenrir", "talk like an American woman", "change
/// back to your default voice": the voice asked for, to switch to.
pub fn asks_switch(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let words: Vec<&str> = t.split_whitespace().collect();
    const VERBS: &[&str] = &["switch", "change", "use", "pick", "choose", "set", "give", "talk", "speak", "sound", "go"];
    if asks_try(text).is_some() || (!words.first().is_some_and(|w| VERBS.contains(w)) && !t.contains("voice")) {
        return None;
    }
    let by_name = here().any(|v| words.contains(&v.name.to_lowercase().as_str()));
    if !by_name && !t.contains("voice") && !t.contains("accent") && !matches!(words.first(), Some(&"talk") | Some(&"speak") | Some(&"sound")) {
        return None;
    }
    described(&words)
}

/// "Let me hear Fenrir", "try Isabella", "what does the British man sound like?": the voice to
/// play a sample in, without switching to it.
pub fn asks_try(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let words: Vec<&str> = t.split_whitespace().collect();
    let asks = t.starts_with("let hear")
        || t.starts_with("let try")
        || t.starts_with("try")
        || t.starts_with("hear")
        || t.starts_with("play")
        || t.starts_with("sample")
        || t.starts_with("i want hear")
        || t.starts_with("i'd like hear")
        || (t.starts_with("what does") && t.ends_with("sound like"))
        || (t.starts_with("how does") && t.ends_with("sound"));
    if !asks {
        return None;
    }
    let by_name = here().any(|v| words.contains(&v.name.to_lowercase().as_str()));
    if !by_name && !t.contains("voice") && !t.contains("accent") && !t.contains("sound") {
        return None;
    }
    described(&words)
}

/// Just a voice's name ("Fenrir", "Fenrir please"), as an answer right after the list.
pub fn named(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let t = t.trim_end_matches(" voice").trim_end_matches(" one");
    here().find(|v| t == v.name.to_lowercase())
}

fn norm(text: &str) -> String {
    let t: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &["hey", "pano", "panoram", "please", "can", "could", "you", "now", "ok", "okay", "the", "a", "to", "your", "me", "of", "instead"];
    t.split_whitespace().map(|w| w.trim_end_matches("'s").trim_matches('\'')).filter(|w| !w.is_empty() && !FILLER.contains(w)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_of_voices() {
        let m = mix_of("af_heart*3+ef_dora*1").unwrap();
        assert_eq!(m, vec![("af_heart", 0.75), ("ef_dora", 0.25)]);
        assert!(mix_of("af_heart").is_none(), "a voice alone isn't a mix");
        assert!(mix_of("af_heart*1+xx_nobody*1").is_none(), "a voice Pano doesn't have");
        assert!(mix_of("af_heart*0").is_none() && mix_of("af_heart*x").is_none());
        assert!(known("jm_kumo") && !known("af_bella"));
    }

    /// British pronunciation isn't in the download: the full set and the British set don't
    /// overlap, a folder without the British files isn't ready, and one with them is.
    #[test]
    fn british_pronunciation_comes_on_first_use() {
        assert!(GB_FILES.iter().all(|(g, _)| FILES.iter().all(|(f, _)| f != g)));
        assert!(VOICES.iter().any(|v| v.british) && !info(DEFAULT_VOICE).british);
        let dir = std::env::temp_dir().join(format!("panoram-gb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!gb_ready(&dir));
        for (f, _) in GB_FILES {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert!(gb_ready(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pano's voice with the weights at half precision against the 32-bit ones: the same lines,
    /// the same random numbers, the difference measured and both written as WAVs to listen to.
    /// PANORAM_VOICE_HALF=<folder with the 16-bit kokoro.safetensors and the other voice files>
    /// PANORAM_VOICE_AB=<out folder> cargo test --profile quick half_precision_ab -- --ignored --nocapture
    #[test]
    #[ignore]
    fn half_precision_ab() {
        let (Ok(half), Ok(out)) = (std::env::var("PANORAM_VOICE_HALF"), std::env::var("PANORAM_VOICE_AB")) else { return };
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let full = Model::load(&dir()).unwrap();
        let half = Model::load(std::path::Path::new(&half)).unwrap();
        let lines = [
            "Hi! I'm Pano. What can I do for you?",
            "Your Gmail inbox shows three unread emails.",
            "Chrome is open and showing its profile picker. Which profile should I use?",
            "Done. I renamed the file and moved it to your Documents folder.",
            "Is it okay if I close this tab?",
        ];
        let snr = |a: &[f32], b: &[f32]| -> f32 {
            let sig: f64 = a.iter().map(|&x| (x as f64).powi(2)).sum();
            let err: f64 = a.iter().zip(b).map(|(&x, &y)| (x as f64 - y as f64).powi(2)).sum();
            (10.0 * (sig / err.max(1e-30)).log10()) as f32
        };
        for (i, line) in lines.iter().enumerate() {
            let ps = full.phonemes(DEFAULT_VOICE, line).unwrap();
            let seed = Some(100 + i as u64);
            let a = full.make(DEFAULT_VOICE, &ps, 1.0, crate::intonation::Contour::Level, seed).unwrap().samples;
            let b = half.make(DEFAULT_VOICE, &ps, 1.0, crate::intonation::Contour::Level, seed).unwrap().samples;
            crate::neural::kokoro::write_wav(&out.join(format!("line{}-32bit.wav", i + 1)), &a).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("line{}-16bit.wav", i + 1)), &b).unwrap();
            let same_len = a.len() == b.len();
            let peak = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
            println!(
                "AB line {}: {:.2} s vs {:.2} s, {} ; {:.1} dB from 32-bit, largest sample difference {:.4}",
                i + 1,
                a.len() as f32 / 24000.0,
                b.len() as f32 / 24000.0,
                if same_len { "same length" } else { "length differs" },
                if same_len { snr(&a, &b) } else { f32::NAN },
                peak
            );
        }
    }

    /// Writes the 8-bit copy of the voice's weights (q8_0 in blocks of 32, neural/quant.rs) from
    /// the half-precision kokoro.safetensors in the models folder. It's only for the listening
    /// test below; what ships stays `FILES`.
    /// PANORAM_VOICE_8BIT=<file to write> cargo test --profile quick write_voice_8bit -- --ignored --nocapture
    #[test]
    #[ignore]
    fn write_voice_8bit() {
        let Ok(to) = std::env::var("PANORAM_VOICE_8BIT") else { return };
        let to = PathBuf::from(to);
        let from = dir().join("kokoro.safetensors");
        crate::neural::kokoro::write_quant(&from, &to, "q8_0").unwrap();
        let (a, b) = (std::fs::metadata(&from).unwrap().len(), std::fs::metadata(&to).unwrap().len());
        println!("{}: {a} bytes; {}: {b} bytes ({:.1}% of it)", from.display(), to.display(), b as f64 * 100.0 / a as f64);
    }

    /// The owner's listening test for tone (plan part R): each line as the model says it and in
    /// its tone (intonation.rs), with the same random numbers, written as NN-X.wav and NN-Y.wav in
    /// an order picked from a fixed seed; which is which goes in key.tsv. With
    /// PANORAM_TONE_BLEND=<voice id>, a third file NN-Z.wav says the toned line in a blend of 90%
    /// the default voice and 10% that one, for hearing whether a blend sounds warmer.
    /// PANORAM_TONE_AB=<out folder> cargo test --profile quick tone_ab -- --ignored --nocapture
    #[test]
    #[ignore]
    fn tone_ab() {
        use crate::intonation::{shape, Tone};
        use std::fmt::Write as _;
        let Ok(out) = std::env::var("PANORAM_TONE_AB") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let m = Model::load(&dir()).unwrap();
        let blend = std::env::var("PANORAM_TONE_BLEND").ok();
        if let Some(b) = &blend {
            m.warm(b);
        }
        let lines = [
            (Tone::Good, "Done. Your file is saved and backed up."),
            (Tone::Good, "You're signed in to Projord."),
            (Tone::Sorry, "Sorry, I couldn't open that page."),
            (Tone::Sorry, "That didn't work. The download stopped halfway."),
            (Tone::Warning, "Your battery is at five percent."),
            (Tone::Careful, "I can't undo this one. Should I delete these 3 files?"),
            (Tone::Plain, "It's *not* the blue one, it's the red one."),
            (Tone::Plain, "You have eggs, milk, and bread on the list."),
            (Tone::Plain, "Where should I save it?"),
        ];
        let mut state: u64 = 20_270_101;
        let mut coin = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) & 1 == 1
        };
        let mut key = String::from("line\ttone\tX\tY\ttext\n");
        let voice = DEFAULT_VOICE;
        let styles = |id: &str| m.styles.read().unwrap().get(info(id).id).cloned().expect("that voice isn't on this computer");
        for (i, (tone, text)) in lines.iter().enumerate() {
            let n = i + 1;
            let (said, stressed) = crate::intonation::emphasis(text);
            let ps = m.phonemes(voice, &said).unwrap();
            let seed = Some(900 + n as u64);
            let plain = m.make(voice, &ps, 1.0, crate::intonation::Contour::Level, seed).unwrap().samples;
            let mut sh = shape("en", &said, *tone);
            sh.emphasis = stressed;
            let toned = m.make(voice, &ps, tone.pace(), sh.clone(), seed).unwrap().samples;
            let toned_first = coin();
            let (x, y) = if toned_first { (&toned, &plain) } else { (&plain, &toned) };
            crate::neural::kokoro::write_wav(&out.join(format!("{n:02}-X.wav")), x).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("{n:02}-Y.wav")), y).unwrap();
            let (lx, ly) = if toned_first { ("toned", "plain") } else { ("plain", "toned") };
            writeln!(key, "{n:02}\t{tone:?}\t{lx}\t{ly}\t{text}").unwrap();
            if let Some(b) = &blend {
                let (a, c) = (styles(voice), styles(b));
                let pack: Vec<f32> = a.iter().zip(c.iter()).map(|(x, y)| 0.9 * x + 0.1 * y).collect();
                let z = m.make_from(&pack, &ps, tone.pace(), sh, seed).unwrap().samples;
                crate::neural::kokoro::write_wav(&out.join(format!("{n:02}-Z.wav")), &z).unwrap();
            }
            println!("line {n:02}: {:.2} s plain, {:.2} s toned", plain.len() as f32 / 24000.0, toned.len() as f32 / 24000.0);
        }
        std::fs::write(out.join("key.tsv"), key).unwrap();
    }

    /// The blind listening test for the 8-bit weights against the half-precision ones that ship:
    /// 20 lines across the voices on this computer, each made by both with the same random
    /// numbers, written as NN-X.wav and NN-Y.wav in an order picked from a fixed seed. Which is
    /// which, with what was measured (each band's level difference, length, what Whisper heard in
    /// both, load and first-sound times), goes in key/ in the same folder.
    /// The lines are ones already in the repo (lang/check.rs `LINES` and `half_precision_ab`).
    /// PANORAM_VOICE_8BIT=<8-bit file from write_voice_8bit>
    /// PANORAM_VOICE_AB=<out folder> cargo test --profile quick eight_bit_ab -- --ignored --nocapture
    #[test]
    #[ignore]
    fn eight_bit_ab() {
        use std::fmt::Write as _;
        let (Ok(eight), Ok(out)) = (std::env::var("PANORAM_VOICE_8BIT"), std::env::var("PANORAM_VOICE_AB")) else { return };
        let (eight, out) = (PathBuf::from(eight), PathBuf::from(out));
        std::fs::create_dir_all(out.join("key")).unwrap();
        let half_file = dir().join("kokoro.safetensors");
        // Load times: the quicker of three each, taken in turns.
        let (mut load16, mut load8) = (f32::MAX, f32::MAX);
        for _ in 0..3 {
            let t = std::time::Instant::now();
            drop(Model::load(&dir()).unwrap());
            load16 = load16.min(t.elapsed().as_secs_f32() * 1000.0);
            let t = std::time::Instant::now();
            drop(Model::load_with(&dir(), &eight).unwrap());
            load8 = load8.min(t.elapsed().as_secs_f32() * 1000.0);
        }
        let m16 = Model::load(&dir()).unwrap();
        let m8 = Model::load_with(&dir(), &eight).unwrap();

        let en = crate::lang::check::LINES.iter().find(|(c, _)| *c == "en").unwrap().1;
        let ab16 = ["Chrome is open and showing its profile picker. Which profile should I use?", "Done. I renamed the file and moved it to your Documents folder."];
        let mut lines: Vec<(&str, String, String)> = vec![
            ("af_heart", en[0].into(), "lang/check.rs LINES en 1".into()),
            ("af_heart", ab16[0].into(), "voices.rs half_precision_ab line 3".into()),
            ("am_fenrir", en[1].into(), "lang/check.rs LINES en 2".into()),
            ("am_fenrir", ab16[1].into(), "voices.rs half_precision_ab line 4".into()),
            ("bf_isabella", en[2].into(), "lang/check.rs LINES en 3".into()),
            ("bf_isabella", en[4].into(), "lang/check.rs LINES en 5".into()),
            ("bm_fable", en[3].into(), "lang/check.rs LINES en 4".into()),
        ];
        // Each other language's voices on this computer: the first says its second line, the
        // second its fourth.
        for v in OTHER_VOICES {
            if !pack_dir(v.lang).join("voices.safetensors").exists() {
                continue;
            }
            let ls = crate::lang::check::LINES.iter().find(|(c, _)| *c == v.lang).unwrap().1;
            let nth = OTHER_VOICES.iter().filter(|o| o.lang == v.lang).position(|o| o.id == v.id).unwrap();
            let i = 1 + 2 * nth;
            lines.push((v.id, ls[i].into(), format!("lang/check.rs LINES {} {}", v.lang, i + 1)));
        }

        // Each band's level, frame by frame (Hann window of 1,024, a quarter apart), for the mean
        // difference in dB where the half-precision sound is within 60 dB of its loudest frame.
        const BANDS: [(f32, f32); 7] = [(0.0, 250.0), (250.0, 500.0), (500.0, 1000.0), (1000.0, 2000.0), (2000.0, 4000.0), (4000.0, 8000.0), (8000.0, 12000.0)];
        fn fft(re: &mut [f32], im: &mut [f32]) {
            let n = re.len();
            let mut j = 0;
            for i in 1..n {
                let mut bit = n >> 1;
                while j & bit != 0 {
                    j ^= bit;
                    bit >>= 1;
                }
                j |= bit;
                if i < j {
                    re.swap(i, j);
                    im.swap(i, j);
                }
            }
            let mut len = 2;
            while len <= n {
                let ang = -2.0 * std::f32::consts::PI / len as f32;
                for s in (0..n).step_by(len) {
                    for k in 0..len / 2 {
                        let (c, sn) = ((ang * k as f32).cos(), (ang * k as f32).sin());
                        let (a, b) = (s + k, s + k + len / 2);
                        let (tr, ti) = (re[b] * c - im[b] * sn, re[b] * sn + im[b] * c);
                        re[b] = re[a] - tr;
                        im[b] = im[a] - ti;
                        re[a] += tr;
                        im[a] += ti;
                    }
                }
                len <<= 1;
            }
        }
        let bands = |x: &[f32]| -> Vec<[f32; 7]> {
            const N: usize = 1024;
            let win: Vec<f32> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos()).collect();
            let mut frames = vec![];
            let mut at = 0;
            while at + N <= x.len() {
                let mut re: Vec<f32> = x[at..at + N].iter().zip(&win).map(|(a, w)| a * w).collect();
                let mut im = vec![0f32; N];
                fft(&mut re, &mut im);
                let mut e = [0f32; 7];
                for k in 1..N / 2 {
                    let hz = k as f32 * 24000.0 / N as f32;
                    if let Some(b) = BANDS.iter().position(|&(lo, hi)| hz >= lo && hz < hi) {
                        e[b] += re[k] * re[k] + im[k] * im[k];
                    }
                }
                frames.push(e);
                at += N / 4;
            }
            frames
        };
        let band_diff = |a: &[f32], b: &[f32]| -> [f32; 7] {
            let (fa, fb) = (bands(a), bands(b));
            let mut out = [0f32; 7];
            for k in 0..7 {
                let loudest = fa.iter().map(|f| f[k]).fold(0f32, f32::max);
                let (mut sum, mut n) = (0f32, 0);
                for (x, y) in fa.iter().zip(&fb) {
                    if x[k] > loudest * 1e-6 && x[k] > 0.0 {
                        sum += (10.0 * (y[k].max(1e-20) / x[k]).log10()).abs();
                        n += 1;
                    }
                }
                out[k] = if n > 0 { sum / n as f32 } else { f32::NAN };
            }
            out
        };
        // Each band's level over the whole line, which doesn't need the two to line up (a line
        // one frame longer shifts every frame after the change).
        let band_level = |a: &[f32], b: &[f32]| -> [f32; 7] {
            let (fa, fb) = (bands(a), bands(b));
            let mut out = [0f32; 7];
            for (k, o) in out.iter_mut().enumerate() {
                let (ea, eb): (f32, f32) = (fa.iter().map(|f| f[k]).sum(), fb.iter().map(|f| f[k]).sum());
                *o = 10.0 * (eb.max(1e-20) / ea.max(1e-20)).log10();
            }
            out
        };
        let snr = |a: &[f32], b: &[f32]| -> f32 {
            let sig: f64 = a.iter().map(|&x| (x as f64).powi(2)).sum();
            let err: f64 = a.iter().zip(b).map(|(&x, &y)| (x as f64 - y as f64).powi(2)).sum();
            (10.0 * (sig / err.max(1e-30)).log10()) as f32
        };
        let words = |s: &str| -> String { s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") };

        let mut stt = crate::whisper::Stt::load(&crate::whisper::hearing_dir()).ok();
        // The order: a fixed seed through splitmix64, one coin per line.
        let mut state: u64 = 20_261_223;
        let mut coin = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) & 1 == 1
        };
        let mut key = String::from("line\tX\tY\n");
        let mut listing = String::from("Each line twice, as NN-X.wav and NN-Y.wav. One of each pair is the voice that ships, the other the 8-bit copy. Say for each line which you think is which, or that you can't tell.\n\n");
        let mut measures = String::from("line\tvoice\tseconds 16-bit\tseconds 8-bit\tsame length\twaveform SNR dB\tband dB difference frame by frame (0-250, 250-500, 500-1k, 1-2k, 2-4k, 4-8k, 8-12k Hz)\tband level over the line, 8-bit minus 16-bit dB (same bands)\twhisper 16-bit\twhisper 8-bit\tsame words\tsource\ttext\n");
        for (i, (voice, text, source)) in lines.iter().enumerate() {
            let n = i + 1;
            m16.warm(voice);
            m8.warm(voice);
            let ps = m16.phonemes(voice, text).unwrap();
            let contour = crate::intonation::contour(crate::intonation::lang_of_voice(voice), text);
            let seed = Some(800 + n as u64);
            let a = m16.make(voice, &ps, 1.0, contour, seed).unwrap().samples;
            let b = m8.make(voice, &ps, 1.0, contour, seed).unwrap().samples;
            assert!(a.iter().chain(&b).all(|v| v.is_finite()), "line {n}: a sample isn't a number");
            let eight_is_x = coin();
            let (x, y) = if eight_is_x { (&b, &a) } else { (&a, &b) };
            crate::neural::kokoro::write_wav(&out.join(format!("{n:02}-X.wav")), x).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("{n:02}-Y.wav")), y).unwrap();
            let (lx, ly) = if eight_is_x { ("8-bit", "16-bit (ships)") } else { ("16-bit (ships)", "8-bit") };
            writeln!(key, "{n:02}\t{lx}\t{ly}").unwrap();
            writeln!(listing, "{n:02}  {} ({})  {text}", info(voice).name, info(voice).lang).unwrap();
            let len = a.len().min(b.len());
            let bd = band_diff(&a[..len], &b[..len]);
            let bl = band_level(&a, &b);
            let (h16, h8) = match stt.as_mut() {
                Some(s) => {
                    let lang = crate::lang::by_code(info(voice).lang).unwrap();
                    s.set_language(lang).unwrap();
                    let hear = |s: &mut crate::whisper::Stt, x: &[f32]| s.transcribe(&crate::ears::resample_to_16k(x, crate::neural::kokoro::RATE as usize)).unwrap_or_default();
                    (hear(s, &a), hear(s, &b))
                }
                None => (String::new(), String::new()),
            };
            let line = format!(
                "{n:02}\t{voice}\t{:.3}\t{:.3}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{source}\t{text}",
                a.len() as f32 / 24000.0,
                b.len() as f32 / 24000.0,
                if a.len() == b.len() { "yes" } else { "no" },
                if a.len() == b.len() { snr(&a, &b) } else { f32::NAN },
                bd.iter().map(|d| format!("{d:.2}")).collect::<Vec<_>>().join(" "),
                bl.iter().map(|d| format!("{d:+.2}")).collect::<Vec<_>>().join(" "),
                h16.trim(),
                h8.trim(),
                if words(&h16) == words(&h8) { "yes" } else { "no" },
            );
            println!("{line}");
            writeln!(measures, "{line}").unwrap();
        }

        // How soon the first sound is ready: the first piece of each of first_sound_timing's
        // lines, the quickest of five, with each weights file.
        let firsts: Vec<String> = ["Jordan, want me to get better at Chrome and your other apps?", "I'd learn from recordings of how you use them.", "Before we start, please read the terms and privacy notice on screen.", "Sure, I opened Spotify."]
            .iter()
            .map(|l| {
                let s = sentences(l).remove(0);
                first_piece(&s).map_or(s, |(h, _)| h)
            })
            .collect();
        let mut first_ms = [0f32; 2];
        for (k, m) in [&m16, &m8].into_iter().enumerate() {
            m.warm("af_heart");
            let _ = m.say("af_heart", "Warming up.", 1.0);
            for f in &firsts {
                let mut best = f32::MAX;
                for _ in 0..5 {
                    let t = std::time::Instant::now();
                    m.say("af_heart", f, 1.0).unwrap();
                    best = best.min(t.elapsed().as_secs_f32() * 1000.0);
                }
                first_ms[k] += best / firsts.len() as f32;
            }
        }
        let (s16, s8) = (std::fs::metadata(&half_file).unwrap().len(), std::fs::metadata(&eight).unwrap().len());
        let summary = format!(
            "\nsize: 16-bit {s16} bytes, 8-bit {s8} bytes ({:.1}%)\nload (voice model, quickest of 3): 16-bit {load16:.0} ms, 8-bit {load8:.0} ms\nfirst piece made (af_heart, mean of {} lines, quickest of 5 each): 16-bit {:.0} ms, 8-bit {:.0} ms\n",
            s8 as f64 * 100.0 / s16 as f64,
            firsts.len(),
            first_ms[0],
            first_ms[1]
        );
        print!("{summary}");
        measures.push_str(&summary);
        std::fs::write(out.join("lines.txt"), listing).unwrap();
        std::fs::write(out.join("key").join("key.txt"), key).unwrap();
        std::fs::write(out.join("key").join("measures.tsv"), measures).unwrap();
    }

    #[test]
    fn hears_the_default_voice() {
        for ask in ["Can you change back to your default voice?", "Go back to your original voice", "Use the default voice"] {
            assert_eq!(asks_switch(ask).map(|v| v.id), Some(DEFAULT_VOICE), "{ask}");
        }
    }

    /// The whole path on this computer (the files in the models folder): text → phonemes → sound,
    /// in every voice, timed; plus the song, the old computer voice and the ways of stopping, as
    /// WAVs in PANORAM_VOICE_OUT for listening.
    /// cargo test --profile quick voice_end_to_end -- --ignored --nocapture
    #[test]
    #[ignore]
    fn voice_end_to_end() {
        let Ok(out) = std::env::var("PANORAM_VOICE_OUT") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let t = std::time::Instant::now();
        let m = Model::load(&dir()).unwrap();
        println!("load {:?}", t.elapsed());
        let t = std::time::Instant::now();
        m.warm("af_heart");
        m.warm("bf_isabella");
        println!("pronunciation load {:?}", t.elapsed());
        for v in ["af_heart", "bm_fable"] {
            for s in ["Sure, I opened Spotify.", "Done.", "Which profile should I use?"] {
                let t = std::time::Instant::now();
                let ps = m.phonemes(v, s).unwrap();
                let tp = t.elapsed();
                let sp = m.say_phonemes(v, &ps, 1.0).unwrap();
                println!("{v} {s:?}: phonemes {tp:?}, sound {:?} for {:.2} s", t.elapsed() - tp, sp.samples.len() as f32 / 24000.0);
            }
        }
        let reply = "Sure, I opened Spotify. It's playing your Discover Weekly playlist now, and the volume is at half.";
        for v in VOICES {
            let mut first = None;
            let mut all = vec![];
            let t = std::time::Instant::now();
            for s in sentences(reply) {
                let sp = m.say(v.id, &s, 1.0).unwrap();
                first.get_or_insert(t.elapsed());
                all.extend(sp.samples);
            }
            println!("{}: first sound after {:?}; {:.2} s of speech in {:?}", v.id, first.unwrap(), all.len() as f32 / 24000.0, t.elapsed());
            crate::neural::kokoro::write_wav(&out.join(format!("voice-{}.wav", v.id)), &all).unwrap();
        }
        let mut listed = vec![];
        for (v, line) in list_lines(DEFAULT_VOICE) {
            listed.extend(m.say(v, &line, 1.0).unwrap().samples);
            listed.extend(std::iter::repeat_n(0.0, 9_600));
        }
        crate::neural::kokoro::write_wav(&out.join("voices-list.wav"), &listed).unwrap();
        let (song, _) = crate::daisy::sing();
        crate::neural::kokoro::write_wav(&out.join("daisy-bell.wav"), &song).unwrap();
        let ps = m.phonemes("af_heart", "Hello. I am talking like an old computer until we are done.").unwrap();
        crate::neural::kokoro::write_wav(&out.join("old-computer-voice.wav"), &crate::daisy::speak(&ps, crate::intonation::Contour::Level)).unwrap();
        // Stopping: the same reply cut 1.3 s in, plain stop, fade then stop, fade then finish the
        // syllable.
        let sp = m.say("af_heart", "Chrome is open and showing its profile picker. Which profile should I use?", 1.0).unwrap();
        let at = (1.3 * 24000.0) as usize;
        let fade = |x: &mut [f32], from: usize, len: usize, to: f32| {
            for (i, v) in x[from..].iter_mut().enumerate() {
                let g = if i < len { 1.0 + (to - 1.0) * i as f32 / len as f32 } else { to };
                *v *= g;
            }
        };
        let cut = |x: &mut Vec<f32>, stop: usize| {
            let f = 288.min(x.len() - stop);
            for i in 0..f {
                x[stop + i] *= 1.0 - i as f32 / f as f32;
            }
            x.truncate(stop + f);
            x.extend(std::iter::repeat_n(0.0, 12000));
        };
        // Detection: 60 ms to fade down, ~120 ms more to be sure it's a voice.
        let duck = at + 1440;
        let sure = at + 1440 + 2880;
        let mut plain = sp.samples.clone();
        cut(&mut plain, duck);
        let mut faded = sp.samples.clone();
        fade(&mut faded, duck, 1440, 0.18);
        cut(&mut faded, sure);
        let mut syl = sp.samples.clone();
        fade(&mut syl, duck, 1440, 0.18);
        let mark = sp.marks.iter().copied().find(|&m| m >= sure + 288).unwrap_or(syl.len());
        cut(&mut syl, mark);
        println!("stop after the first sound: plain {} ms, fade {} ms, syllable {} ms", (duck + 288 - at) / 24, (sure + 288 - at) / 24, (mark.max(sure) + 288 - at) / 24);
        for (name, x) in [("stop-plain", plain), ("stop-fade", faded), ("stop-syllable", syl)] {
            crate::neural::kokoro::write_wav(&out.join(format!("{name}.wav")), &x).unwrap();
        }
    }

    /// How soon the first sound is ready: each line made whole, then as a short first piece
    /// and the rest, with the pause at the join; both as WAVs in PANORAM_VOICE_OUT to compare by
    /// ear. Also the pitch at the end of a statement, a question and an exclamation.
    /// PANORAM_VOICE_OUT=dir cargo test --profile quick first_sound_timing -- --ignored --nocapture
    #[test]
    #[ignore]
    fn first_sound_timing() {
        let Ok(out) = std::env::var("PANORAM_VOICE_OUT") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let m = Model::load(&dir()).unwrap();
        m.warm("af_heart");
        let _ = m.say("af_heart", "Warming up.", 1.0);
        let lines = [
            "Jordan, want me to get better at Chrome and your other apps?",
            "I'd learn from recordings of how you use them.",
            "Thanks, Jordan. If you ever want to stop, just let me know.",
            "Done! I've moved the Claude Code window to the top-right corner out of the way of Visual Studio Code.",
            "I tried to undo a fill, but there is no fill to undo.",
            "Before we start, please read the terms and privacy notice on screen.",
            "It's going well, thanks for asking. What can I help you with?",
            "Sure, I opened Spotify.",
        ];
        // The quickest of five tries: other programs on the computer slow single runs down.
        let timed = |text: &str| -> (Spoken, f32) {
            let mut best = f32::MAX;
            let mut out = None;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                let s = m.say("af_heart", text, 1.0).unwrap();
                best = best.min(t.elapsed().as_secs_f32() * 1000.0);
                out = Some(s);
            }
            (out.unwrap(), best)
        };
        for (n, line) in lines.iter().enumerate() {
            let first = sentences(line).remove(0);
            let (whole, whole_ms) = timed(&first);
            let (joined, summary) = match first_piece(&first) {
                Some((head, tail)) => {
                    let (mut h, head_ms) = timed(&head);
                    let (mut r, tail_ms) = timed(&tail);
                    let (trail, lead) = (h.trail, r.lead);
                    h.trim_start(KEEP_LEAD);
                    h.trim_end();
                    r.trim_start(KEEP_LEAD);
                    let plays = h.samples.len() as f32 / 24.0;
                    let mut joined = h.samples.clone();
                    joined.extend(&r.samples);
                    let summary = format!(
                        "pieced: heard after {:.0} ms ({:?} made in {head_ms:.0} ms, plays {plays:.0} ms), rest made in {tail_ms:.0} ms{}; trimmed {} + {} ms at the join",
                        head_ms + 50.0,
                        head,
                        if tail_ms > plays { " (late)" } else { "" },
                        trail / 24,
                        lead / 24
                    );
                    (joined, summary)
                }
                None => {
                    let (mut w, _) = (m.say("af_heart", &first, 1.0).unwrap(), 0);
                    w.trim_start(KEEP_LEAD);
                    (w.samples, format!("not split: heard after {:.0} ms with the quiet before it trimmed", whole_ms + 50.0))
                }
            };
            let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
            // Where the sound really starts: the first 10 ms loud enough to hear.
            let heard = whole.samples.chunks(240).position(|c| rms(c) > 0.01).unwrap_or(0) * 10;
            println!(
                "{first:?}\n  before: heard after {:.0} ms (made in {whole_ms:.0} ms, {:.2} s of speech; quiet {} ms before, {} ms after; sound from {heard} ms, quiet part rms {:.4})\n  now: {summary}",
                whole_ms + heard as f32,
                whole.samples.len() as f32 / 24000.0,
                whole.lead / 24,
                whole.trail / 24,
                rms(&whole.samples[..whole.lead.min(whole.samples.len())])
            );
            crate::neural::kokoro::write_wav(&out.join(format!("line{n}-whole.wav")), &whole.samples).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("line{n}-pieced.wav")), &joined).unwrap();
        }
        let style = m.styles.read().unwrap()["af_heart"].clone();
        // Inflection: the model's pitch over the last word, for the same words ending three ways.
        for text in ["It's on.", "It's on?", "It's on!", "Is it on?", "You want the British voice.", "You want the British voice?", "Do you want the British voice?", "That's amazing.", "That's amazing!"] {
            let ps = m.phonemes("af_heart", text).unwrap();
            let ids: Vec<usize> = ps.chars().filter_map(id_of).collect();
            let row = (ids.len() - 1).min(509);
            let mut tr = Trace { keep: true, ..Default::default() };
            let (_, durs) = m.kokoro.speak(&ids, &style[row * 256..(row + 1) * 256], 1.0, &mut tr).unwrap();
            let f0 = &tr.stages.iter().find(|(n, _)| n == "f0").unwrap().1;
            // f0 is at twice the frame rate; the end token is left out.
            let end = 2 * (durs.iter().sum::<usize>() - durs.last().unwrap());
            let voiced: Vec<f32> = f0[..end].iter().copied().filter(|&v| v > 50.0).collect();
            let k = voiced.len() / 5;
            let avg = |s: &[f32]| s.iter().sum::<f32>() / s.len().max(1) as f32;
            let tail: Vec<String> = voiced[voiced.len().saturating_sub(12)..].iter().map(|v| format!("{v:.0}")).collect();
            println!("{text:?} {ps:?}: pitch mid {:.0} Hz, last fifth {:.0} Hz; last 12: {}", avg(&voiced[k * 2..k * 3]), avg(&voiced[voiced.len() - k..]), tail.join(" "));
        }
    }

    /// Questions in the real voice (skipped without the voice files): each said level and with
    /// its contour, from the same random numbers. The rise is measured in the sound with a pitch
    /// tracker; the length, stop marks and quiet at each end must not change, and the bend must
    /// add no jump bigger than the voice's own. With PANORAM_INTONATION_OUT set, both versions are
    /// written there as WAVs to compare by ear.
    /// cargo test --profile quick question_rises_in_the_real_voice -- --nocapture
    #[test]
    fn question_rises_in_the_real_voice() {
        use crate::intonation::{apply, contour, stretch, Contour};
        let track = |x: &[f32], rate: f32, hop: usize| crate::pitch::track(x, rate, hop, 65.0, 500.0);
        if !dir().join("kokoro.safetensors").exists() {
            return;
        }
        let out = std::env::var("PANORAM_INTONATION_OUT").ok().map(PathBuf::from);
        if let Some(o) = &out {
            std::fs::create_dir_all(o).unwrap();
        }
        let m = Model::load(&dir()).unwrap();
        let semis = |a: f32, b: f32| 12.0 * (b / a).log2();
        let median = |mut v: Vec<f32>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v.get(v.len() / 2).copied().unwrap_or(0.0)
        };
        let lines = [
            ("af_heart", "Is it on?"),
            ("af_heart", "Do you want the British voice?"),
            ("af_heart", "Jordan, want me to get better at Chrome and your other apps?"),
            ("af_heart", "So, should I open Spotify for you?"),
            ("af_heart", "That's the one, right?"),
            ("bm_fable", "Can you hear me now?"),
            ("bm_fable", "Did that work?"),
        ];
        let mut measured = 0;
        for (n, (v, text)) in lines.iter().enumerate() {
            let c = contour("en", text);
            assert_ne!(c, Contour::Level, "{text}");
            let ps = m.phonemes(v, text).unwrap();
            let chars: Vec<char> = ps.chars().filter(|&ch| id_of(ch).is_some()).collect();
            let ids: Vec<usize> = chars.iter().filter_map(|&ch| id_of(ch)).collect();
            let row = (ids.len() - 1).min(509);
            let pack = m.styles.read().unwrap()[info(v).id].clone();
            let style = &pack[row * 256..(row + 1) * 256];
            let run = |bent: bool| {
                let mut tr = Trace { keep: true, seed: Some(7), ..Default::default() };
                if bent {
                    let spoken = chars.clone();
                    tr.pitch = Some(Box::new(move |f0: &mut [f32], loud: &mut [f32], d: &[usize]| apply(c, &spoken, f0, loud, d)));
                }
                let t = std::time::Instant::now();
                let (audio, durs) = m.kokoro.speak(&ids, style, 1.0, &mut tr).unwrap();
                let took = t.elapsed();
                let f0 = tr.stages.iter().find(|(name, _)| name == "f0").unwrap().1.clone();
                let loud = tr.stages.iter().find(|(name, _)| name == "n").unwrap().1.clone();
                (audio, durs, f0, took, loud)
            };
            let (flat, fd, ff0, flat_took, loud) = run(false);
            let (bent, bd, bf0, bent_took, _) = run(true);
            assert_eq!(flat.len(), bent.len(), "{text}: length changed");
            assert_eq!(fd, bd, "{text}: timing changed");
            // The cost of the bend alone.
            let mut f0 = ff0.clone();
            let t = std::time::Instant::now();
            apply(c, &chars, &mut f0, &loud, &fd);
            let cost = t.elapsed();
            assert!(cost.as_micros() < 1_000, "{text}: bend took {cost:?}");
            // The stretch that rises, in samples (300 a pitch point).
            let (from, peak, _) = stretch(&chars, &ff0, &loud, &fd).unwrap();
            let (from, to) = (from * 300, peak * 300);
            let hop = 120;
            // The pitch in the sound, every 5 ms, over the stretch (the tracker's window is 30 ms:
            // started 15 ms early so each point is centred where it says).
            let tracked = |x: &[f32]| -> Vec<f32> { track(&x[from.saturating_sub(360)..(to + 1200).min(x.len())], 24_000.0, hop).into_iter().take((to - from) / hop).collect() };
            let (lt, bt) = (tracked(&flat), tracked(&bent));
            // Octave slips (a breathy voice read an octave low) put right against the pitch the
            // model asked for at that moment, as a tracker would by following the curve.
            let fix = |p: Vec<f32>, curve: &[f32]| -> Vec<f32> {
                p.iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        let want = curve[((from + i * hop) / 300).min(curve.len() - 1)];
                        if v <= 0.0 || want <= 30.0 {
                            0.0
                        } else if semis(want, v) < -8.0 {
                            v * 2.0
                        } else if semis(want, v) > 8.0 {
                            v / 2.0
                        } else {
                            v
                        }
                    })
                    .collect()
            };
            let (lt, bt) = (fix(lt, &ff0), fix(bt, &bf0));
            // Where the rise starts: the model's pitch there (unchanged by the bend). Where it
            // ends: the top of the heard rise (each point the median of three, so one stray
            // reading doesn't count), bent and level at the same moment.
            let start = ff0[from / 300];
            let voiced: Vec<usize> = (0..bt.len()).filter(|&i| bt[i] > 0.0 && lt[i] > 0.0).collect();
            let smooth = |p: &[f32], k: usize| median(voiced[k.saturating_sub(1)..(k + 2).min(voiced.len())].iter().map(|&i| p[i]).collect());
            let top = (voiced.len() / 2..voiced.len()).max_by(|&a, &b| smooth(&bt, a).partial_cmp(&smooth(&bt, b)).unwrap()).unwrap_or(0);
            let (fs, bs) = (start, start);
            let (fe, be) = if voiced.is_empty() { (0.0, 0.0) } else { (smooth(&lt, top), smooth(&bt, top)) };
            let (rise_flat, rise_bent) = (semis(fs, fe), semis(bs, be));
            // The sound follows the bent curve.
            let asked = voiced.get(top).map_or(0.0, |&i| bf0[((from + i * hop) / 300).min(bf0.len() - 1)]);
            let jump = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            println!(
                "{v} {text:?} {ps:?}: {:?}; tail {:.0} ms; level {fs:.0}\u{2192}{fe:.0} Hz ({rise_flat:+.1} st), bent {bs:.0}\u{2192}{be:.0} Hz ({rise_bent:+.1} st, {asked:.0} Hz asked); bend {cost:?}; made in {flat_took:?} / {bent_took:?}; biggest step {:.3} / {:.3}",
                c,
                (to - from) / 24,
                jump(&flat),
                jump(&bent)
            );
            // Heard for long enough (30 ms of voice) to say.
            if voiced.len() >= 6 {
                measured += 1;
                assert!((2.5..=6.5).contains(&rise_bent), "{text}: heard a rise of {rise_bent:.1} semitones");
                assert!(semis(asked, be).abs() < 1.5, "{text}: asked for {asked:.0} Hz, heard {be:.0}");
            }
            assert!(jump(&bent) <= jump(&flat) * 1.5 + 0.02, "{text}: a jump");
            // The same through the path Pano uses: marks and quiet unchanged.
            let (a, b) = (m.make(v, &ps, 1.0, Contour::Level, Some(7)).unwrap(), m.make(v, &ps, 1.0, c, Some(7)).unwrap());
            assert_eq!((a.samples.len(), &a.marks, a.lead, a.trail), (b.samples.len(), &b.marks, b.lead, b.trail));
            if let Some(o) = &out {
                crate::neural::kokoro::write_wav(&o.join(format!("{n}-{v}-before.wav")), &flat).unwrap();
                crate::neural::kokoro::write_wav(&o.join(format!("{n}-{v}-after.wav")), &bent).unwrap();
            }
        }
        assert!(measured >= lines.len() - 2, "only {measured} rises could be measured");
    }

    #[test]
    fn hears_voice_requests() {
        assert!(asks_list("What voices are there?"));
        assert!(asks_list("Pano, what voices do you have?"));
        assert!(!asks_list("Open the voices folder"));
        let id = |t: &str| asks_switch(t).map(|v| v.id);
        assert_eq!(id("Switch to the British man's voice."), Some("bm_fable"));
        assert_eq!(id("Use the American woman's voice"), Some("af_heart"));
        assert_eq!(id("Change your voice to a British woman"), Some("bf_isabella"));
        assert_eq!(id("Use Fenrir's voice"), Some("am_fenrir"));
        assert_eq!(id("Use Fenrir"), Some("am_fenrir"));
        assert_eq!(id("Switch to a man's voice"), Some("am_fenrir"));
        assert_eq!(id("Talk with a British accent"), Some("bf_isabella"));
        assert_eq!(id("Open the British Museum website"), None);
        assert_eq!(id("Use Chrome"), None);
        // Trying a voice isn't switching to it.
        assert_eq!(id("Let me hear Fenrir"), None);
        assert_eq!(id("Try Isabella"), None);
        assert!(asks_list("Change your voice"));
        let tried = |t: &str| asks_try(t).map(|v| v.id);
        assert_eq!(tried("Let me hear Fenrir"), Some("am_fenrir"));
        assert_eq!(tried("Try Isabella."), Some("bf_isabella"));
        assert_eq!(tried("What does the British man sound like?"), Some("bm_fable"));
        assert_eq!(tried("Let me hear the American woman's voice"), Some("af_heart"));
        assert_eq!(tried("Use Fenrir"), None);
        assert_eq!(tried("Try again"), None);
        assert_eq!(tried("Play some music"), None);
        assert_eq!(named("Fable."), Some(info("bm_fable")));
        assert_eq!(named("Fenrir please"), Some(info("am_fenrir")));
        assert_eq!(named("Fable the British man"), None);
    }

    #[test]
    fn lists_each_voice_in_its_own_voice() {
        let lines = list_lines("bm_fable");
        assert_eq!(lines.first().map(|l| l.0), Some("bm_fable"));
        assert_eq!(lines.last().map(|l| l.0), Some("bm_fable"));
        for v in VOICES {
            assert!(lines.iter().any(|(id, line)| *id == v.id && line.contains(v.name)), "{} doesn't introduce itself", v.name);
        }
        assert!(sample_line(info("am_fenrir")).contains("Fenrir"));
    }

    #[test]
    fn starts_long_sentences_with_a_short_piece() {
        let piece = |s: &str| first_piece(s).map(|(a, b)| (a, b));
        let p = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        // Short: said whole.
        assert_eq!(piece("Sure, I opened Spotify."), None);
        assert_eq!(piece("It's going well, thanks for asking."), p("It's going well,", "thanks for asking."));
        // At the sentence's own pause.
        assert_eq!(piece("Thanks for asking, it's going well and I'm ready to help."), p("Thanks for asking,", "it's going well and I'm ready to help."));
        assert_eq!(piece("I tried to undo a fill, but there is no fill to undo."), p("I tried to undo a fill,", "but there is no fill to undo."));
        // Before "but", "so", "because": given the comma it would have there.
        assert_eq!(piece("The file is open now so you can start editing it."), p("The file is open now,", "so you can start editing it."));
        // A question keeps its rise: split only at its own punctuation.
        assert_eq!(piece("Do you want me to open it now so you can read the whole thing?"), None);
        assert_eq!(piece("Jordan, want me to get better at Chrome and your other apps?").map(|(a, _)| a), Some("Jordan,".to_string()));
        // Nowhere natural to break: said whole.
        assert_eq!(piece("I moved the Claude Code window to the top right corner of the screen."), None);
    }

    #[test]
    fn splits_sentences() {
        assert_eq!(sentences("Hi. I opened it, e.g. the file. Done!"), vec!["Hi.", "I opened it, e.g. the file.", "Done!"]);
        assert_eq!(sentences("I have four voices:\n\u{2022} Heart\n\u{2022} Fable"), vec!["I have four voices:", "Heart", "Fable"]);
    }

    #[test]
    fn stops_where_syllables_end() {
        // "ɪz" (is): one syllable, finished whole, z included.
        let t = |s: &str| -> Vec<(char, usize)> { s.chars().map(|c| (c, 1)).collect() };
        assert_eq!(stop_marks(&t("ɪz")), vec![2]);
        // "pˈɪkəɹ" (picker): pi | kəɹ — the k starts the second syllable.
        assert_eq!(stop_marks(&t("pˈɪkəɹ")), vec![3, 6]);
        // "sˈɛntəns": sen | təns (the stress mark counts as a sound here).
        assert_eq!(stop_marks(&t("sˈɛntəns")), vec![4, 8]);
        // Two words: each end counts.
        assert_eq!(stop_marks(&t("hˈI ðˈɛɹ.")), vec![3, 8]);
    }
}

#[cfg(test)]
#[path = "voices_bench.rs"]
mod bench;

//! Clips: sound and video that a connector's service hands Panoram, played in the bar (plan part
//! O). The player shows the video's picture above the title, turns the clip down while the
//! person or Pano talks, and makes the orb ripple with its sound (Pano's own voice takes over the
//! ripples while it speaks).

pub mod decode;
mod free;
mod player;
#[cfg(all(unix, not(target_os = "macos")))]
mod os_linux;
#[cfg(target_os = "macos")]
mod os_macos;
#[cfg(windows)]
mod os_windows;

pub use player::{active, duck, frame, level, pause, play, seek, state, stop, Clip, Data, State, MAX_BYTES};
#[cfg(test)]
pub(crate) use player::set_for_test;

/// A language tag's main language as two letters, for the languages Pano speaks: "en", "eng" and
/// "en-US" are all "en", "por" and "pt-BR" are "pt". "" when it's untagged ("und") or another.
pub(crate) fn primary_language(tag: &str) -> &'static str {
    let main = tag.split(['-', '_']).next().unwrap_or("").trim().to_ascii_lowercase();
    // Files mostly carry ISO 639-2 three-letter codes (both forms where there are two), Pano
    // two-letter ones.
    const THREE: [(&str, &str); 13] = [
        ("eng", "en"),
        ("spa", "es"),
        ("fra", "fr"),
        ("fre", "fr"),
        ("ita", "it"),
        ("por", "pt"),
        ("hin", "hi"),
        ("jpn", "ja"),
        ("zho", "zh"),
        ("chi", "zh"),
        ("cmn", "zh"),
        ("deu", "de"),
        ("ger", "de"),
    ];
    const TWO: [&str; 9] = ["en", "es", "fr", "it", "pt", "hi", "ja", "zh", "de"];
    THREE.iter().find(|(t, _)| *t == main).map(|(_, c)| *c).or_else(|| TWO.iter().find(|c| **c == main).copied()).unwrap_or("")
}

/// Whether a track's language tag is the same language as Pano's code ("en", "pt-BR").
pub(crate) fn same_language(tag: &str, pano: &str) -> bool {
    let tag = primary_language(tag);
    !tag.is_empty() && tag == primary_language(pano)
}

/// Which of several sound tracks a player would pick: the one the file marks (`marked[i]`) when
/// it marks exactly one; otherwise, of the marked ones (or of all when none is marked), the first
/// in Pano's language (`speaks(i)`), else the first. None when there are no tracks. Each
/// platform reads the marks and languages its own way.
pub(crate) fn choose_track(marked: &[bool], speaks: impl Fn(usize) -> bool) -> Option<usize> {
    let defaults: Vec<usize> = (0..marked.len()).filter(|&i| marked[i]).collect();
    if defaults.len() == 1 {
        return Some(defaults[0]);
    }
    let pool: Vec<usize> = if defaults.is_empty() { (0..marked.len()).collect() } else { defaults };
    pool.iter().copied().find(|&i| speaks(i)).or(pool.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_match_across_tag_forms() {
        assert!(same_language("en", "en"));
        assert!(same_language("eng", "en"));
        assert!(same_language("en-US", "en"));
        assert!(same_language("por", "pt-BR"));
        assert!(same_language("pt-BR", "pt-BR"));
        assert!(same_language("zh-Hans", "zh"));
        assert!(same_language("cmn", "zh"));
        assert!(same_language("ger", "de"));
        assert!(same_language("deu", "de"));
        assert!(!same_language("fra", "en"));
        assert!(!same_language("und", "en"));
        assert!(!same_language("", "en"));
        assert!(!same_language("", ""));
    }

    #[test]
    fn chooses_tracks_like_a_player() {
        let langs = ["eng", "fra"];
        let speaks = |want: &'static str| move |i: usize| same_language(langs[i], want);
        assert_eq!(choose_track(&[false, true], speaks("en")), Some(1));
        assert_eq!(choose_track(&[false, false], speaks("fr")), Some(1));
        assert_eq!(choose_track(&[true, true], speaks("fr")), Some(1));
        assert_eq!(choose_track(&[false, false], speaks("ja")), Some(0));
        assert_eq!(choose_track(&[], |_| true), None);
    }
}

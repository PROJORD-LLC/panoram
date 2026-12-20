//! Pano knows itself (plan part B): the fact sheet about this copy of Panoram, and instant answers
//! to questions about it. SPINE STUB: part B fills this in.

/// An answer given on this computer, with no network call ("what version are you?"), or None to
/// carry on as usual.
pub fn instant(_heard: &str) -> Option<String> {
    None
}

/// The fact sheet the answer model gets for questions about Panoram itself.
#[allow(dead_code)]
pub fn facts() -> String {
    String::new()
}

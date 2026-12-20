//! Answering questions (plan part A1): one call to the fast model, with the service's own web
//! search when the question needs live facts. SPINE STUB: part A1 fills this in.

use crate::config::RunSettings;

/// A question the router found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The question, with mishearings fixed.
    pub text: String,
    /// Needs live or recent facts: use the service's web search.
    pub web: bool,
    /// About Panoram itself: answer from about::facts().
    pub about_pano: bool,
}

/// The answer to show and say, or an error to show.
pub fn answer(_s: &RunSettings, _q: &Question) -> anyhow::Result<String> {
    anyhow::bail!("answering questions isn't built yet")
}

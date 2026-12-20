use thiserror::Error;

#[derive(Error, Debug)]
pub enum FallbackError {
    #[error("no phonemes matched for '{word}'")]
    NoPhonemes { word: String },
}

/// What says a word that is in no dictionary. Panoram's is its own small model (`guess.rs`).
pub trait Fallback: Send + Sync {
    fn phonemize(&self, word: &str) -> Result<String, FallbackError>;
}

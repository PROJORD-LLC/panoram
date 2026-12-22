use crate::pronounce::lexicon::Lexicon;

pub trait LanguageRules: Send + Sync {
    fn apply_rules(&self, word: &str, tag: &str, lexicon: &Lexicon) -> Option<String>;
}

pub mod english;

// Pano's other languages (plan part I): each a standalone step, measured against misaki in
// projord-ai/training/pronounce/<code>.
pub mod french;
pub mod hindi;
pub mod italian;
pub mod japanese;
pub mod mandarin;
pub mod portuguese;
pub mod spanish;

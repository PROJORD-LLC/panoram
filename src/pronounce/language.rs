#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    EnglishUS,
    EnglishGB,
}

impl Language {
    pub fn is_english(&self) -> bool {
        true
    }

    pub fn is_british(self) -> bool {
        matches!(self, Language::EnglishGB)
    }
}

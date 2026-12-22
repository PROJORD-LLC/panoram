//! The system's own decoder for clips on windows (see decode.rs). Placeholder until it's written.

use super::decode::Decoder;
use anyhow::Result;
use std::path::Path;

pub fn open(_path: &Path, _max_w: u32) -> Result<Box<dyn Decoder>> {
    anyhow::bail!("this system's decoder isn't built yet")
}

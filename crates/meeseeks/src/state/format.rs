//! The offline maintenance binary and Core must accept exactly the same upgrade sources.

// Older workers cannot recover an interrupted computer run or enforce its grant.
pub const PROFILE_FORMAT: u32 = 12;

pub fn supported(marker: &[u8]) -> Option<u32> {
    (7..=PROFILE_FORMAT).find(|n| marker == format!("{n}\n").as_bytes())
}

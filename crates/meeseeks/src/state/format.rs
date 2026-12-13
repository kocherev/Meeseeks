//! The offline maintenance binary and Core must accept exactly the same upgrade sources.

// Older workers cannot enforce the capability grant attached to an offline message.
pub const PROFILE_FORMAT: u32 = 11;

pub fn supported(marker: &[u8]) -> Option<u32> {
    (7..=PROFILE_FORMAT).find(|n| marker == format!("{n}\n").as_bytes())
}

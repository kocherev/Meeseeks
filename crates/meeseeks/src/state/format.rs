//! The offline maintenance binary and Core must accept exactly the same upgrade sources.

// Earlier workers can run a queued handoff as an ordinary private message.
pub const PROFILE_FORMAT: u32 = 10;

pub fn supported(marker: &[u8]) -> Option<u32> {
    (7..=PROFILE_FORMAT).find(|n| marker == format!("{n}\n").as_bytes())
}

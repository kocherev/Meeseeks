//! Fixed explanations for an explicit note search. Keep service diagnostics private.
pub const INVALID: &str = "Use /recall with one short question and no attachments.";
pub const EMPTY: &str = "No approved note matched. Try the exact topic.";
pub const UNAVAILABLE: &str = "Search is unavailable. Try a local topic or check Hindsight.";

/// Keep line breaks, even around a filename from an otherwise empty text attachment.
pub fn question(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix("/recall")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim_matches(' '))
}

pub fn valid_question(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
}

//! Only an explicit request from an updated client can set a reminder.
pub const DELIVERY: &str = "reminder:";
pub const LEGACY: &str = "Update Meeseeks and send this reminder again.";
pub const INVALID: &str = "Use /remind in 10m followed by a short message. Leave out attachments.";
pub const PAST: &str = "That time has passed. Choose a future time.";
pub const MISSING: &str = "Use /remind list to see reminders in this chat.";
pub const LIMIT: &str = "Cancel a reminder in this chat before adding another.";

pub fn body(prompt: &str) -> Option<&str> {
    let rest = prompt.trim_start().strip_prefix("/remind")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim_matches(' '))
}

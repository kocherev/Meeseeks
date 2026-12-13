//! Only an explicit request from an updated client can set a reminder.
pub const DELIVERY: &str = "reminder:";
/// A result belongs to the agent. The app must not draw a second owner message.
pub const TASK: &str = "reminder:task:";

// Stored in the existing outbox column. Zero and one predate scheduled work.
pub(crate) const MESSAGES: i64 = 1;
pub(crate) const SCHEDULES: i64 = 2;
pub(crate) const PROGRAMS: i64 = 3;
pub const LEGACY: &str = "Update Meeseeks and send this reminder again.";
pub const INVALID: &str = "Use /remind in 10m followed by a short message. Leave out attachments.";
pub const PAST: &str = "That time has passed. Choose a future time.";
pub const MISSING: &str = "Use /remind list to see reminders in this chat.";
pub const LIMIT: &str = "Cancel a reminder in this chat before adding another.";

pub fn chat(prompt: &str) -> bool {
    let text = prompt.trim_start();
    if text.is_empty() || text.starts_with('/') {
        return false;
    }
    // The Apple editor inlines a filename and a newline before a text import.
    // This boundary survives saving and restoring the draft.
    !text.split_inclusive('\n').any(|line| {
        line.strip_suffix('\n')
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(_, ext)| {
                ["txt", "md", "csv", "json"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            })
    })
}

pub fn body(prompt: &str) -> Option<&str> {
    let rest = prompt.trim_start().strip_prefix("/remind")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim_matches(' '))
}

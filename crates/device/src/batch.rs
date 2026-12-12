//! The explicit chat command and safe status text shared by the service and clients.
pub const SALES_REQUEST: &str = "sales:";
pub const INVALID: &str = "Send /qualify demo to Chad, or include 1–25 leads as JSON.";
pub const IMAGE: &str = "Remove the image. I can check a JSON list or the demo.";
pub const WRONG_AGENT: &str = "Open Chad and paste your list there. He’ll ask Sales to check it.";
pub const SIZE: &str = "Split the list into batches of up to 32 KiB each.";
pub const CRITERION: &str = "Give me one rule to check. Use up to 500 bytes.";
pub const ID: &str =
    "Give each lead a unique ID of up to 64 letters, digits, dots, underscores or hyphens.";
pub const NAME: &str = "Give each lead a business key and name of up to 160 bytes each.";
pub const EVIDENCE: &str = "Use up to 1,000 bytes of evidence per lead.";
pub const MISSING: &str = "Include evidence for at least one original lead.";

/// Only approved explanations can appear on a device. Never echo a parser error.
pub fn correction(message: &str) -> Option<&'static str> {
    [
        INVALID,
        IMAGE,
        WRONG_AGENT,
        SIZE,
        CRITERION,
        ID,
        NAME,
        EVIDENCE,
        MISSING,
    ]
    .into_iter()
    .find(|&reason| reason == message)
}
pub const UNCERTAIN: &str =
    "The lead review is incomplete. Check the saved batch before starting another run.";

pub fn body(prompt: &str) -> Option<&str> {
    let rest = prompt.trim().strip_prefix("/qualify")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let body = rest.trim();
    // The Apple file picker puts the name on a separate line above the JSON.
    if let Some((name, text)) = body.split_once('\n')
        && !body.starts_with('{')
        && name.trim_end().to_ascii_lowercase().ends_with(".json")
        && text.trim_start().starts_with('{')
    {
        return Some(text.trim());
    }
    Some(body)
}

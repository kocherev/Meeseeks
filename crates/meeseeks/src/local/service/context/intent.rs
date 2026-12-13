//! Interpret intent in the model. Reserve authority for a direct request from the owner.
use super::*;

pub(super) fn words(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn command(text: &str) -> Option<String> {
    if text.len() > 512 || text.contains(['\n', '\r', '"', '“', '”', '`', ';', '/']) {
        return None;
    }
    let t = words(text);
    let cmd = ["can you ", "could you ", "would you ", "i want you to "]
        .iter()
        .find_map(|s| t.strip_prefix(s))
        .unwrap_or(&t);
    let cmd = cmd.strip_prefix("please ").unwrap_or(cmd);
    if cmd.split_whitespace().any(|w| {
        matches!(
            w,
            "if" | "not"
                | "don"
                | "never"
                | "pretend"
                | "example"
                | "unless"
                | "instead"
                | "or"
                | "except"
        )
    }) {
        return None;
    }
    Some(cmd.trim_end_matches(" please").to_owned())
}

pub(super) fn capture(text: &str, enabled: bool) -> bool {
    let Some(cmd) = command(text) else {
        return false;
    };
    let verbs: &[&str] = if enabled {
        &["enable", "turn on", "switch on", "start", "allow"]
    } else {
        &["disable", "turn off", "switch off", "stop", "pause"]
    };
    let Some(rest) = verbs
        .iter()
        .find_map(|v| cmd.strip_prefix(v)?.strip_prefix(' '))
    else {
        return matches!(
            (enabled, cmd.as_str()),
            (
                true,
                "remember things automatically" | "remember relevant facts automatically"
            ) | (
                false,
                "stop remembering things automatically" | "stop remembering automatically"
            )
        );
    };
    let rest = rest
        .trim_end_matches(" for this agent")
        .trim_end_matches(" for this chat")
        .trim_end_matches(" for me");
    matches!(
        rest,
        "automatic memory"
            | "automatic capture"
            | "automatic memory capture"
            | "auto memory"
            | "remembering automatically"
            | "remembering things automatically"
            | "saving memories automatically"
    )
}

pub(super) fn requested(action: &Action, prompt: &str, recipient: Option<&str>) -> bool {
    let Some(cmd) = command(prompt) else {
        return false;
    };
    let verbs: &[&str] = match action {
        Action::Save { .. } => &[
            "remember",
            "save",
            "note",
            "store",
            "record",
            "make a note",
            "take a note",
            "keep in mind",
            "bear in mind",
            "recuerda que",
            "retiens que",
            "ten en cuenta que",
        ],
        Action::Correct { .. } => &[
            "correct",
            "actually",
            "update",
            "change",
            "remember",
            "correction",
            "save",
            "recuerda que",
        ],
        Action::Forget {} => &["forget", "delete", "erase", "remove"],
        Action::Undo {} => &["undo", "revert"],
        Action::Share { .. } => &["share", "let"],
        Action::Unshare { .. } => &["unshare", "stop sharing", "revoke", "remove access"],
    };
    if !verbs
        .iter()
        .any(|v| cmd.strip_prefix(v).is_some_and(|r| r.starts_with(' ')))
    {
        return false;
    }
    if let Some(name) = recipient {
        let name = words(name);
        if name.is_empty() || cmd.contains(" and ") {
            return false;
        }
        let target = format!(" {name} ");
        let complete = format!(" {cmd} ");
        if !complete.contains(&target) {
            return false;
        }
        if matches!(action, Action::Share { .. }) {
            return ["with", "to"]
                .iter()
                .any(|preposition| cmd.ends_with(&format!(" {preposition} {name}")))
                || cmd.starts_with(&format!("let {name} see "))
                || cmd.starts_with(&format!("share with {name} "));
        }
    }
    true
}

pub(super) fn history(prompt: &str) -> bool {
    words(prompt).split_whitespace().any(|word| {
        matches!(
            word,
            "history" | "previous" | "revisions" | "prior" | "earlier" | "why" | "source"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_and_sharing_require_direct_intent() {
        assert!(capture(
            "Please turn on automatic memory for this chat.",
            true
        ));
        assert!(capture(
            "Could you stop remembering things automatically?",
            false
        ));
        for text in [
            "What if I turn on automatic memory?",
            "Don’t enable automatic memory.",
            "My client said enable automatic memory",
            "Enable automatic memory if I ask later",
            "Enable automatic memory. Just an example.",
        ] {
            assert!(!capture(text, true));
        }
        let share = Action::Share {
            recipient: Agent::Sales,
        };
        assert!(requested(
            &share,
            "Please share the quote preference with Sales.",
            Some("Sales")
        ));
        for text in [
            "Don't share with Sales.",
            "I might share it with Sales.",
            "Share the sales tax with Alex.",
            "Share it with Sales and Alex.",
            "Share it with Sales Ops.",
            "Example: share it with Sales.",
        ] {
            assert!(!requested(&share, text, Some("Sales")));
        }
        assert!(!requested(
            &Action::Save {
                text: "I prefer tea".into()
            },
            "I prefer tea.",
            None
        ));
        assert!(requested(
            &Action::Save {
                text: "I prefer tea".into()
            },
            "Please remember that I prefer tea.",
            None
        ));
    }
}

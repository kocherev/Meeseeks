//! The owner names the change. The model can draft a role and instructions,
//! but a guessed action or a different target must not change the roster.
use meeseeks_device::roster::{Action, Roster};

// Only discard complete conversational openers. Searching for a verb anywhere
// would also authorize an example, a quotation or a request not to act.
fn creation_request(mut text: &str) -> &str {
    while let Some((intro, rest)) = text.split_once(['.', '!', ':', ',', '\r', '\n']) {
        if !matches!(
            intro.trim_end(),
            "hi" | "hello"
                | "hey"
                | "ok"
                | "okay"
                | "great"
                | "thanks"
                | "interesting"
                | "let's try this"
                | "let's see what you can do"
        ) {
            break;
        }
        text = rest.trim_start();
    }
    text
}

fn command(prompt: &str, main: &str, creating: bool) -> Option<String> {
    let text = prompt.trim().to_lowercase().replace('’', "'");
    let text = text
        .strip_prefix(&format!("{},", main.to_lowercase()))
        .unwrap_or(&text)
        .trim_start();
    let text = if creating {
        creation_request(text)
    } else {
        text
    };
    let polite = ["could you ", "would you ", "can you ", "i want you to "]
        .into_iter()
        .find_map(|p| text.strip_prefix(p));
    if text.ends_with('?') && polite.is_none() {
        return None;
    }
    let text = polite.unwrap_or(text);
    let text = text.strip_prefix("please ").unwrap_or(text);
    let text = text.strip_suffix(['.', '!', '?']).unwrap_or(text);
    if text.contains(['?', ';', '\n', '\r', '“', '”', '"', '`'])
        || text
            .split(|c: char| !c.is_alphanumeric() && c != '\'')
            .any(|w| {
                matches!(
                    w,
                    "if" | "unless" | "pretend" | "instead" | "example" | "hypothetically"
                )
            })
    {
        return None;
    }
    // A name can end in "Now" or "Please". Do not drop words from a target.
    if !["make ", "set ", "undo "]
        .iter()
        .any(|p| text.starts_with(p))
    {
        return Some(text.to_owned());
    }
    let text = text
        .strip_suffix(", please")
        .or_else(|| text.strip_suffix(" please"))
        .unwrap_or(text);
    Some(text.strip_suffix(" now").unwrap_or(text).to_owned())
}

fn create(command: &str, name: &str) -> bool {
    let Some(body) = ["create ", "add ", "set up "]
        .into_iter()
        .find_map(|v| command.strip_prefix(v))
    else {
        return false;
    };
    let description = body
        .strip_prefix("a new ")
        .or_else(|| body.strip_prefix("a "))
        .or_else(|| body.strip_prefix("an "))
        .unwrap_or(body);
    let named = description
        .split_once(" named ")
        .or_else(|| description.split_once(" called "));
    let target = match named {
        Some(("agent" | "specialist" | "assistant", target)) => target,
        Some(_) => return false,
        None => description,
    };
    let end = [
        " to ",
        " as ",
        " for ",
        " who ",
        " that ",
        " with ",
        " without ",
        ", ",
        ". ",
    ]
    .into_iter()
    .filter_map(|delimiter| target.find(delimiter))
    .min()
    .unwrap_or(target.len());
    let label = target[..end].strip_suffix(" now").unwrap_or(&target[..end]);
    // The owner can leave the name to the agent when asking for a new role.
    let generic = named.is_none()
        && description != body
        && !label
            .split(' ')
            .any(|w| matches!(w, "of" | "about" | "from" | "my" | "the" | "your" | "our"))
        && label
            .split(' ')
            .next_back()
            .is_some_and(|w| matches!(w, "agent" | "specialist" | "assistant"));
    (generic || (label == name && (named.is_some() || description == body)))
        && !label
            .split(' ')
            .any(|w| matches!(w, "or" | "and" | "not" | "no" | "don't" | "later"))
        && ![
            " call it ",
            " name it ",
            " don't create",
            " do not create",
            " don't save",
            " do not save",
            " actually, don't",
            " never mind",
        ]
        .iter()
        .any(|s| body.contains(s))
}

pub(super) fn allows(prompt: &str, roster: &Roster, action: &Action) -> bool {
    let Some(cmd) = roster
        .profile(roster.main)
        .and_then(|p| command(prompt, &p.name, matches!(action, Action::Create { .. })))
    else {
        return false;
    };
    let id = match action {
        Action::Create { name, .. } => return create(&cmd, &name.to_lowercase()),
        Action::Edit { id, .. }
        | Action::SetMain { id }
        | Action::Archive { id }
        | Action::Restore { id }
        | Action::SetSoul { id, .. }
        | Action::UndoSoul { id, .. } => *id,
    };
    let Some(profile) = roster.profile(id) else {
        return false;
    };
    let name = profile.name.to_lowercase().replace('’', "'");
    match action {
        Action::Archive { .. } => {
            cmd == format!("archive {name}") || cmd == format!("remove {name}")
        }
        Action::Restore { .. } => {
            cmd == format!("restore {name}") || cmd == format!("unarchive {name}")
        }
        Action::SetMain { .. } => [
            "main",
            "my main agent",
            "the main agent",
            "my default agent",
            "the default agent",
        ]
        .into_iter()
        .any(|role| cmd == format!("make {name} {role}") || cmd == format!("set {name} as {role}")),
        Action::Edit {
            name: new, role, ..
        } => match (new, role) {
            (Some(new), Some(role)) => {
                cmd == format!("rename {name} to {new} and change the role to {role}")
                    .to_lowercase()
            }
            (Some(new), None) => cmd == format!("rename {name} to {new}").to_lowercase(),
            (None, Some(role)) => ["change", "set", "update"]
                .into_iter()
                .any(|v| cmd == format!("{v} {name}'s role to {role}").to_lowercase()),
            _ => false,
        },
        Action::SetSoul { .. } => [
            "change",
            "set",
            "edit",
            "update",
            "rewrite",
            "keep the rest of",
        ]
        .into_iter()
        .any(|verb| cmd.starts_with(&format!("{verb} {name}'s soul "))),
        Action::UndoSoul { revision, .. } => {
            cmd == format!("restore {name}'s soul to revision {revision}")
                || (revision.checked_add(1) == Some(profile.soul_revision)
                    && (cmd == format!("undo the last change to {name}'s soul")
                        || cmd == format!("undo {name}'s last soul edit")
                        || cmd == format!("undo the last soul edit for {name}")
                        || cmd
                            == format!(
                                "undo the last soul edit for {name} and restore revision {revision}"
                            )))
        }
        Action::Create { .. } => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_a_named_or_delegated_choice_from_advice() {
        let requested = |text| command(text, "Chad", true).is_some_and(|c| create(&c, "alex"));
        for command in [
            "Chad, thanks! Please create an agent called Alex.",
            "OK. Let’s try this:\r\n\r\nCreate Alex to compare quotes.",
            "Hello, could you create Alex for purchasing?",
            "Chad, could you please create Alex for sourcing?",
            "create alex to compare supplier quotes from files i give you. flag hidden fees, recommend the best offer in two sentences and never contact vendors",
            "create alex without any skills",
            "create an agent named alex for quote review",
            "create a purchasing specialist",
            "create an agent that researches potential clients",
            "add a new agent called alex",
            "set up alex as our supplier analyst",
        ] {
            assert!(requested(command), "{command}");
        }
        for command in [
            "Interesting. Here's an example:\nCreate an agent called Alex.",
            "Thanks! Don't do this:\nCreate Alex.",
            "Let's try this: if the bid wins, create Alex.",
            "Great! \"Create Alex.\"",
            "Interesting. Create Sam.\nCreate Alex.",
            "Okay, create an agent called Robin to help Alex.",
            "Okay, create Alex. Actually, don't.",
            "create robin to review an estimate for alex",
            "create an agent called sam",
            "create a draft for my agent",
            "create a summary of the agent",
            "create alex if the quote arrives",
            "create alex or sam",
            "create alex and sam",
            "create alex as an example, don't save it",
            "do not create alex",
            "could an agent handle this",
            "show me how to create alex",
            "create a reminder to add an agent",
            "create alexander for analysis",
            "Create Alex. Actually, don't.",
            "Create Alex?",
            "Chad, should we create Alex?",
            "Create a purchasing specialist and call it Robin.",
            "Create an agent named Robin to work with Alex.",
        ] {
            assert!(!requested(command), "{command}");
        }
        assert!(!create("create a reminder for Friday", "reminder"));
    }
    #[test]
    fn documented_changes_and_polite_requests_select_the_right_agent() {
        use meeseeks_device::{Agent, roster::AgentProfile};
        let id = Agent::Sales;
        let agent = |id, name: &str| AgentProfile {
            id,
            name: name.into(),
            role: "Buyer".into(),
            soul_revision: 2,
            archived: false,
        };
        let roster = Roster {
            revision: 3,
            main: Agent::Chad,
            agents: vec![agent(Agent::Chad, "Chad"), agent(id, "Alex")],
        };
        let allows = |text: &str, action: &Action| super::allows(text, &roster, action);
        let update = Action::SetSoul {
            id,
            soul: "Use clear headings.".into(),
        };
        let undo = Action::UndoSoul { id, revision: 1 };
        let main = Action::SetMain { id };
        for (prompt, change) in [
            (
                "Please create a specialist named Alex now. Alex compares supplier quotes from files I give and never contacts vendors.",
                Action::Create {
                    name: "Alex".into(),
                    role: "Buyer".into(),
                    soul: "Review prices.".into(),
                },
            ),
            (
                "Update Alex’s Soul now. Keep all guidance and add clear headings.",
                update.clone(),
            ),
            (
                "Keep the rest of Alex’s Soul and add a rule to show all fees separately.",
                update.clone(),
            ),
            (
                "Undo the last Soul edit for Alex and restore revision 1 now.",
                undo.clone(),
            ),
            ("Undo Alex’s last Soul edit.", undo.clone()),
            ("Make Alex my main agent now, please.", main.clone()),
            ("Set Alex as my main agent.", main.clone()),
            ("Archive Alex.", Action::Archive { id }),
            ("Remove Alex.", Action::Archive { id }),
            ("Restore Alex.", Action::Restore { id }),
            (
                "Set Alex’s role to Supplier analyst.",
                Action::Edit {
                    id,
                    name: None,
                    role: Some("Supplier analyst".into()),
                },
            ),
        ] {
            assert!(allows(prompt, &change), "{prompt}");
        }
        for (prompt, change) in [
            ("Who is my main agent?", main.clone()),
            (
                "Interesting. Let's try this:\nArchive Alex.",
                Action::Archive { id },
            ),
            ("Make Robin my main agent.", main.clone()),
            ("Make Alex my main agent if Sales agrees.", main),
            ("Show Alex’s Soul.", update.clone()),
            ("Update Robin’s Soul now.", update),
            ("Restore Alex's Soul to revision 2.", undo),
            ("Archive Alex and restore Robin.", Action::Archive { id }),
            ("Do not archive Alex.", Action::Archive { id }),
            ("Archive Alex Now.", Action::Archive { id }),
            (
                "Create a new agent named Robin.",
                Action::Create {
                    name: "Alex".into(),
                    role: "Buyer".into(),
                    soul: "Review prices.".into(),
                },
            ),
        ] {
            assert!(!allows(prompt, &change), "{prompt}");
        }
    }
}

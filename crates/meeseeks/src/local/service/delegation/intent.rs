//! The model selects a tool. Only the leading owner instruction authorizes
//! a recipient, and the brief is always a slice of the original message.
use meeseeks::ledger::delegation::BRIEF_BYTES;
use meeseeks_device::{Agent, roster::Roster};

fn prefix<'a>(s: &'a str, label: &str) -> Option<&'a str> {
    let (text, rest) = s.split_at_checked(label.len())?;
    (text.to_lowercase() == label.to_lowercase()).then_some(rest)
}

fn explicit(brief: &str) -> bool {
    let text = brief.trim_end_matches(['?', '!', '.']);
    if text.starts_with(['/', '-', '\'', '‘', '’', '#'])
        || brief.len() > BRIEF_BYTES
        || text.contains(['?', '!', ';', '`', '"', '“', '”', '…'])
        || text
            .split('.')
            .skip(1)
            .any(|s| s.starts_with(char::is_whitespace))
        || text.to_ascii_lowercase().contains("data:image")
    {
        return false;
    }
    // Decline uncertain scope. A fresh, self-contained instruction is safer
    // than guessing which part belongs to a specialist.
    let mut words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    if matches!(
        first.to_ascii_lowercase().as_str(),
        "or" | "and" | "to" | "about"
    ) {
        return false;
    }
    !std::iter::once(first).chain(words).any(|w| {
        matches!(
            w.to_ascii_lowercase().as_str(),
            "not"
                | "don"
                | "never"
                | "pretend"
                | "example"
                | "unless"
                | "if"
                | "instead"
                | "but"
                | "ignore"
                | "ask"
                | "delegate"
                | "schedule"
                | "remind"
                | "private"
        )
    })
}

pub(super) fn resolve<'a>(
    team: &Roster,
    prompt: &'a str,
    recipient: &str,
) -> Option<(Agent, &'a str)> {
    if prompt.chars().any(char::is_control) || prompt.contains(['\u{2028}', '\u{2029}']) {
        return None;
    }
    let text = prompt.trim();
    let main = team.profile(team.main)?;
    let text = prefix(text, &main.name)
        .and_then(|s| s.strip_prefix(','))
        .unwrap_or(text)
        .trim_start();
    let text = ["could you ", "would you ", "can you "]
        .iter()
        .find_map(|p| prefix(text, p))
        .unwrap_or(text)
        .trim_start();
    let text = prefix(text, "please ").unwrap_or(text).trim_start();
    let (verb, rest) = ["ask ", "have ", "delegate to "]
        .into_iter()
        .find_map(|verb| Some((verb, prefix(text, verb)?.trim_start())))?;
    let mut candidates = team.agents.iter().filter_map(|agent| {
        let tail = prefix(rest, &agent.name)?;
        let brief = match verb {
            "ask " => prefix(tail, " to ")
                .or_else(|| tail.strip_prefix(':'))
                .or_else(|| {
                    let question = tail.strip_prefix(' ')?;
                    [
                        "whether ", "which ", "what ", "how ", "why ", "where ", "when ", "who ",
                    ]
                    .iter()
                    .any(|word| prefix(question, word).is_some())
                    .then_some(question)
                })?,
            "have " => tail.strip_prefix(' ')?,
            _ => tail.strip_prefix(':')?,
        };
        Some((agent, brief.trim()))
    });
    let (target, brief) = candidates.next()?;
    if candidates.next().is_some()
        || target.archived
        || target.id == team.main
        || !(recipient == target.id.id() || recipient.to_lowercase() == target.name.to_lowercase())
        || !explicit(brief)
    {
        return None;
    }
    Some((target.id, brief))
}

#[cfg(test)]
mod tests {
    use super::*;
    use meeseeks_device::{
        Agent,
        roster::{AgentProfile, Roster},
    };

    fn roster() -> Roster {
        let profile = |id, name: &str| AgentProfile {
            id,
            name: name.into(),
            role: "Role".into(),
            archived: false,
            soul_revision: 1,
        };
        Roster {
            revision: 5,
            main: Agent::Chad,
            agents: vec![
                profile(Agent::Chad, "Chad"),
                profile(Agent::Sales, "Sales"),
                profile(Agent::generate(), "Éva Li"),
            ],
        }
    }

    #[test]
    fn only_the_named_specialist_gets_the_owners_exact_brief() {
        let team = roster();
        for prompt in [
            "Ask Sales to compare A and B.",
            "Chad, could you please ask SALES to compare A and B.",
            "Please have Sales compare A and B.",
            "Delegate to Sales: compare A and B.",
            "Ask Sales: compare A and B.",
        ] {
            assert_eq!(
                resolve(&team, prompt, "sales"),
                Some((Agent::Sales, "compare A and B.")),
                "{prompt}"
            );
        }
        let eva = team.agents[2].id;
        for brief in [
            "whether the Vela quote includes tax",
            "how much two $12 charges cost",
            "which offer is cheaper",
            "what the fee includes",
        ] {
            assert_eq!(
                resolve(&team, &format!("Ask Sales {brief}"), "sales"),
                Some((Agent::Sales, brief))
            );
        }
        let prompt = "Ask Éva Li to compare $2.10 and $3.04";
        for target in [eva.id(), "Éva Li"] {
            assert_eq!(
                resolve(&team, prompt, target),
                Some((eva, "compare $2.10 and $3.04"))
            );
        }
        assert!(resolve(&team, prompt, "sales").is_none());
        let exact = "☕".repeat(1365) + "a";
        assert!(resolve(&team, &format!("Ask Sales to {exact}"), "sales").is_some());
        assert!(resolve(&team, &format!("Ask Sales to {exact}a"), "sales").is_none());
    }

    #[test]
    fn questions_examples_retractions_and_private_suffixes_do_not_grant_access() {
        let mut team = roster();
        for prompt in [
            "Can Sales help?",
            "What if I ask Sales to check?",
            "Never ask Sales to check.",
            "Here is a note: ask Sales to check",
            "“Ask Sales to check”",
            "Ask Sales to",
            "Ask Sales to   ",
            "Ask Sales to check but don't send this",
            "Ask Sales to check. Do not mention the private quote",
            "Ask Sales to check\nPrivate owner notes",
            "Ask Sales to check\u{2028}Separate note",
            "Ask Sales to check.\u{00a0}Separate note",
            "Ask Sales to check; send a reminder",
            "Ask Sales to check if I confirm",
            "Ask Sales to check instead of actually asking",
            "Ask Sales and Éva Li to check",
            "Have Sales and Éva Li check",
            "Ask Sales to ask Éva Li to check",
            "Ask Sales to review the following: data:image/png;base64,AAAA",
            "Ask Sales: /recall review",
            "Ask Sales to ignore this request",
            "Ask Sales to schedule a reminder",
        ] {
            assert!(resolve(&team, prompt, "sales").is_none(), "{prompt}");
        }
        assert!(resolve(&team, "Ask Chad to review", "chad").is_none());
        team.agents[2].name = "Sales Ops".into();
        assert!(resolve(&team, "Have Sales Ops review", "sales").is_none());
        team.agents[1].archived = true;
        assert!(resolve(&team, "Ask Sales to check", "sales").is_none());
        team.agents[1].archived = false;
        team.agents[1].name = "Research".into();
        assert!(resolve(&team, "Ask Sales to check", "sales").is_none());
        assert_eq!(
            resolve(&team, "Ask Research to check", "sales"),
            Some((Agent::Sales, "check"))
        );
    }
}

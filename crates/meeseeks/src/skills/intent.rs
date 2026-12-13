//! Check the original owner message against one proposed library change.
use super::{Action, InitialSkill, package};
use meeseeks_device::{AgentId, library::Operation, roster::Roster};

// Neither a name nor a proposed group may absorb a qualifier or a second action.
fn plain(text: &str) -> bool {
    const RESERVED: &[&str] = &[
        "if",
        "unless",
        "not",
        "never",
        "no",
        "instead",
        "or",
        "and",
        "then",
        "but",
        "example",
        "pretend",
        "ignore",
        "instructions",
        "except",
        "when",
        "after",
        "before",
        "once",
        "add",
        "assign",
        "install",
        "uninstall",
        "remove",
        "enable",
        "disable",
    ];
    text.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '.'))
        && !text.split(' ').any(|word| RESERVED.contains(&word))
}

fn scoped(text: &str) -> bool {
    text.split(' ')
        .any(|word| matches!(word, "to" | "from" | "for" | "under" | "in"))
}

fn direct<'a>(prompt: &'a str, roster: &Roster) -> Option<&'a str> {
    let main = roster.profile(roster.main).filter(|p| !p.archived)?;
    if prompt.len() > 512 || !package::label(prompt.trim_matches(' '), 512) {
        return None;
    }
    let mut raw = prompt.trim_matches(' ');
    if let Some((name, rest)) = raw.split_once(',') {
        if !plain(&name.to_ascii_lowercase()) || name.to_lowercase() != main.name.to_lowercase() {
            return None;
        }
        raw = rest.trim_start_matches(' ');
    }
    let question = raw.ends_with('?');
    let raw = raw.strip_suffix(['.', '!', '?']).unwrap_or(raw);
    // Fold ASCII keywords only. The original group spelling is stored verbatim.
    let folded = raw.to_ascii_lowercase();
    let polite = ["can you ", "could you ", "would you "]
        .into_iter()
        .find_map(|p| folded.strip_prefix(p));
    if question && polite.is_none() {
        return None;
    }
    let text = polite.unwrap_or(&folded);
    let text = text.strip_prefix("please ").unwrap_or(text);
    Some(&raw[raw.len() - text.len()..])
}

/// A responsibility on its own grants no skill. A requested starter must not
/// silently disappear if a tool retries creation after a rejection.
pub fn allows_creation(
    prompt: &str,
    roster: &Roster,
    name: &str,
    starter: Option<&InitialSkill>,
) -> bool {
    let Some(starter) = starter else {
        return !prompt
            .to_ascii_lowercase()
            .split(" with ")
            .skip(1)
            .any(|tail| {
                !tail.starts_with("no ")
                    && tail
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|s| matches!(s, "skill" | "skills"))
            });
    };
    let Some(raw) = direct(prompt, roster) else {
        return false;
    };
    let folded = raw.to_ascii_lowercase();
    let Some(body) = folded.strip_prefix("create ") else {
        return false;
    };
    if !plain(body)
        || body.split(' ').filter(|w| *w == "with").count() != 1
        || body.split(' ').filter(|w| *w == "skill").count() != 1
        || body
            .split(' ')
            .any(|w| matches!(w, "create" | "without" | "skills"))
    {
        return false;
    }
    let Some((description, item)) = body.split_once(" with ") else {
        return false;
    };
    let target = match description.split_once(" to ") {
        Some((target, purpose)) if !purpose.is_empty() && !purpose.contains(" to ") => target,
        Some(_) => return false,
        None => description,
    };
    if matches!(
        target.split(' ').next(),
        Some("a" | "an" | "the" | "new" | "agent" | "specialist")
    ) || scoped(target)
        || description.contains('.')
        || target.to_lowercase() != name.to_lowercase()
    {
        return false;
    }
    let Some((item, tail)) = item.split_once(" skill") else {
        return false;
    };
    let group = if tail.is_empty() {
        Some("General")
    } else {
        group_name(&raw[raw.len() - tail.len()..])
    };
    group == Some(starter.group.as_str())
        && edition(
            item.strip_prefix("the ").unwrap_or(item),
            &starter.id,
            &starter.version,
        )
        && package::curated(&starter.id, &starter.version).is_ok_and(|(m, _)| m.access.is_empty())
}

/// Identity, device, grant and revision checks remain with Core.
pub fn allows(prompt: &str, roster: &Roster, operation: &Operation) -> bool {
    let Some(raw) = direct(prompt, roster) else {
        return false;
    };
    let text = raw.to_ascii_lowercase();
    let Some((verb, body)) = text.split_once(' ') else {
        return false;
    };
    if !plain(body) {
        return false;
    }
    let marker = match verb {
        "add" | "assign" => " to ",
        "install" | "enable" | "disable" => " for ",
        "remove" | "uninstall" => " from ",
        _ => return false,
    };
    let (item, target, group) = if let Some((item, tail)) = body.split_once(marker) {
        let Some((agent, group)) = recipient(roster, &raw[raw.len() - tail.len()..]) else {
            return false;
        };
        (item, Some(agent), group)
    } else {
        (body, None, None)
    };
    let item = item.strip_prefix("the ").unwrap_or(item);
    let toggle = |agent, enabled| {
        target == Some(agent)
            && group.is_none()
            && verb == if enabled { "enable" } else { "disable" }
    };
    match operation {
        Operation::Connection { change, .. } => {
            toggle(change.agent, change.enabled)
                && item
                    .strip_suffix(" feed")
                    .or_else(|| item.strip_suffix(" connection"))
                    .is_some_and(|name| named(name, &change.id))
        }
        Operation::Skill { change, .. } => match change {
            Action::Install { id, version } => {
                verb == "install" && target.is_none() && edition(item, id, version)
            }
            Action::Uninstall { id, version } => {
                verb == "uninstall" && target.is_none() && edition(item, id, version)
            }
            Action::Add {
                agent,
                id,
                version,
                group: requested,
            } => {
                matches!(verb, "add" | "install")
                    && target == Some(*agent)
                    && group.unwrap_or("General") == requested
                    && edition(item, id, version)
            }
            Action::Assign {
                agent,
                id,
                version,
                group: requested,
            } => {
                verb == "assign"
                    && target == Some(*agent)
                    && group == Some(requested.as_str())
                    && edition(item, id, version)
            }
            Action::SetEnabled { agent, id, enabled } => {
                toggle(*agent, *enabled) && skill(item, id)
            }
            Action::Remove { agent, id } => {
                verb == "remove" && target == Some(*agent) && group.is_none() && skill(item, id)
            }
        },
        _ => false,
    }
}

fn recipient<'a>(roster: &Roster, tail: &'a str) -> Option<(AgentId, Option<&'a str>)> {
    // Resolve all possible names before checking the model's choice. An agent
    // named “Sales under Pricing” can also look like a group for Sales.
    let mut candidates = roster.agents.iter().filter_map(|profile| {
        let (name, rest) = tail.split_at_checked(profile.name.len())?;
        if name.to_lowercase() != profile.name.to_lowercase() {
            return None;
        }
        if rest.is_empty() {
            return Some((profile, None));
        }
        Some((profile, Some(group_name(rest)?)))
    });
    let (profile, group) = candidates.next()?;
    (!profile.archived && candidates.next().is_none()).then_some((profile.id, group))
}

fn group_name(rest: &str) -> Option<&str> {
    let lower = rest.to_ascii_lowercase();
    let group = lower
        .strip_prefix(" under ")
        .or_else(|| lower.strip_prefix(" in "))?;
    let group = group.strip_prefix("the ").unwrap_or(group);
    let start = rest.len() - group.len();
    let end = start + group.strip_suffix(" group").unwrap_or(group).len();
    let original = &rest[start..end];
    (package::label(original, 48) && !original.contains('.') && !scoped(group)).then_some(original)
}

fn named(name: &str, id: &str) -> bool {
    package::valid_id(id) && (name == id || (!scoped(name) && name == id.replace('-', " ")))
}

fn skill(item: &str, id: &str) -> bool {
    !item.ends_with(" feed")
        && !item.ends_with(" connection")
        && named(item.strip_suffix(" skill").unwrap_or(item), id)
}

fn edition(item: &str, id: &str, version: &str) -> bool {
    let name = item.strip_suffix(" skill").unwrap_or(item);
    if let Some(head) = name.strip_suffix(version)
        && let Some(base) = [" version ", " v", " "]
            .into_iter()
            .find_map(|v| head.strip_suffix(v))
    {
        return version.split('.').count() == 3
            && version
                .split('.')
                .all(|v| v.parse::<u32>().is_ok_and(|n| n.to_string() == v))
            && skill(base, id);
    }
    version == "1.0.0" && skill(item, id) && package::curated(id, version).is_ok()
}

//! The model proposes a key. Only the owner's words can identify the fact and recipient.
use super::*;
use meeseeks::ledger::HistoryOrigin;
use meeseeks_device::context::HISTORY;

pub(super) async fn verify(
    store: &Store,
    job: &Job,
    grant: Grant,
    key: &str,
    revision: i64,
    action: &Action,
    recipient: Option<&str>,
) -> Result<()> {
    if matches!(action, Action::Save { .. } | Action::Correct { .. }) {
        return Ok(());
    }
    let cmd = intent::command(&job.prompt).context("Ask for a direct memory request.")?;
    let prompt = job.prompt.trim().trim_end_matches(['.', '!', '?']);
    ensure!(
        prompt.starts_with(char::is_alphabetic) && !prompt.contains(['.', '!', '?', ':', '&', '|'])
    );
    let topic = if let Some(name) = recipient {
        // A name can move to a different agent while a chat is queued. Specialists
        // use the context revision, which includes every change to the roster.
        ensure!(match grant.roster_revision {
            Some(pin) => pin == store.roster.revision,
            None => grant.capability_revision == Some(store.context_settings()?.revision),
        });
        // Different display names can normalize to the same words or share a prefix.
        let mut recipients = store.roster.agents.iter().filter_map(|agent| {
            let target = intent::words(&agent.name);
            let topic = subject(action, &cmd, Some(&target))?;
            Some((agent.name.as_str(), topic))
        });
        let (target, topic) = recipients.next().context("Name the recipient.")?;
        ensure!(target == name && recipients.next().is_none());
        topic
    } else {
        subject(action, &cmd, None).context("Name one saved fact.")?
    };
    let current = store
        .notes
        .get(job.agent.id(), key)
        .await?
        .context("Unknown note.")?;
    ensure!(revision > 0);
    let recent = matches!(
        topic,
        "this memory"
            | "that memory"
            | "the last memory"
            | "that memory change"
            | "the last memory change"
            | "my last memory change"
    );
    if current.revision != revision || recent {
        let history = store.notes.history(job.agent, key).await?;
        if current.revision != revision {
            // An edit may have removed its own evidence. Only the original job may
            // reach the notebook's exact receipt check with an old revision.
            ensure!(
                current.revision > revision
                    && history
                        .iter()
                        .any(|row| row.note.revision == revision + 1 && row.job == Some(job.id))
            );
            return Ok(());
        }
        ensure!(current.text.is_some() && grant.version >= HISTORY && job.id > 1);
        let previous = job.id - 1;
        ensure!(history.first().is_some_and(|row| row.job == Some(previous)));
        let sources = store
            .ledger
            .history_job(job.agent, job.id, previous)
            .await?;
        ensure!(
            sources
                .iter()
                .any(|row| row.origin == HistoryOrigin::OwnerPrompt && !row.truncated)
        );
        ensure!(
            store.ledger.reminder_origin(previous).await?.0
                == store.ledger.reminder_origin(job.id).await?.0
        );
        return Ok(());
    }
    // Resolve across the visible set before comparing the proposed key. A
    // revision or recipient supplied by the model cannot disambiguate a topic.
    let terms = terms(topic);
    ensure!(!terms.is_empty());
    let notes = store.notes.visible(job.agent).await?;
    let mut matching = notes.iter().filter(|note| {
        note.text
            .as_deref()
            .is_some_and(|body| identifies(&terms, body))
    });
    ensure!(matching.next() == Some(&current) && matching.next().is_none());
    Ok(())
}

fn subject<'a>(action: &Action, cmd: &'a str, name: Option<&str>) -> Option<&'a str> {
    if cmd.contains(" and ") {
        return None;
    }
    let (verb, rest) = cmd.split_once(' ')?;
    let topic = match action {
        Action::Share { .. } => {
            let name = name?;
            if verb == "let" {
                rest.strip_prefix(&format!("{name} see "))?
            } else {
                rest.strip_prefix(&format!("with {name} "))
                    .or_else(|| rest.strip_suffix(&format!(" with {name}")))
                    .or_else(|| rest.strip_suffix(&format!(" to {name}")))?
            }
        }
        Action::Unshare { .. } => {
            let name = name?;
            if verb == "revoke"
                && let Some(topic) = rest.strip_prefix(&format!("{name} s access to "))
            {
                return memory_topic(verb, topic);
            }
            let rest = match verb {
                "stop" => rest.strip_prefix("sharing ")?,
                "remove" | "revoke" => rest.strip_prefix("access to ")?,
                "unshare" => rest,
                _ => return None,
            };
            ["with", "from", "for"]
                .into_iter()
                .find_map(|prep| rest.strip_suffix(&format!(" {prep} {name}")))?
        }
        Action::Forget {} if !rest.starts_with("access ") => rest,
        Action::Undo {} => rest,
        _ => return None,
    };
    memory_topic(verb, topic)
}

fn memory_topic<'a>(verb: &str, topic: &'a str) -> Option<&'a str> {
    // A saved document or quote can be unrelated to the owner's memories.
    let has = |term| topic.split_whitespace().any(|word| word == term);
    (has("memory")
        || has("preference")
        || has("saved") && (has("fact") || has("note"))
        || verb == "forget" && terms(topic).len() >= 2)
        .then_some(topic)
}

fn terms(topic: &str) -> Vec<&str> {
    let grammar = ["we", "use", "to", "for", "of", "about"];
    let memory = ["saved", "memory", "note", "fact", "preference", "change"];
    topic
        .split_whitespace()
        .filter(|word| !grammar.contains(word) && !memory.contains(word))
        .skip_while(|word| matches!(*word, "a" | "an" | "the" | "my" | "our"))
        .collect()
}

// The topic label was proposed by a model. Match whole words in the fact itself.
fn identifies(terms: &[&str], body: &str) -> bool {
    let words = intent::words(body);
    let words: Vec<_> = words.split_whitespace().collect();
    // "Client A" must stay together. An article elsewhere cannot name that client.
    for pair in terms.windows(2).filter(|p| p[1].len() == 1) {
        if !words.windows(2).any(|window| window == pair) {
            return false;
        }
    }
    let has = |options: &[&str]| options.iter().any(|word| words.contains(word));
    terms.iter().all(|&term| {
        has(&[term])
            || match term {
                "quoting" | "quote" => has(&["quote", "quotes", "quoting"]),
                "currency" => {
                    has(&["euros", "dollars", "usd", "gbp", "eur", "sterling"])
                        || has(&["pounds"]) && has(&["quote", "charge", "bill", "pay", "price"])
                }
                "fee" | "price" => has(&["charge", "charging"]),
                "meeting" => has(&["meetings"]),
                _ => false,
            }
    })
}

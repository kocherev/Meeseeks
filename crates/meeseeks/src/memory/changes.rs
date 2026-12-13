use super::{Agent, Note, Notebook, history, valid_scope};
use anyhow::{Context, Result, ensure};
use meeseeks_device::fingerprint;
use serde::{Deserialize, Serialize};
use turso::Connection;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    pub enabled: bool,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Legacy,
    Manual,
    Requested,
    Preference,
    Decision,
    BusinessRule,
    Commitment,
}

/// Created by the service after it verifies the caller and the source message.
/// An automatic proposal carries the permission version recorded at intake.
pub struct Origin {
    pub agent: Agent,
    pub job: Option<i64>,
    pub at_ms: i64,
    pub excerpt: Option<String>,
    pub capture_revision: Option<i64>,
    pub reason: Reason,
}

impl Origin {
    fn validate(&self, action: &Action) -> Result<()> {
        ensure!(
            self.at_ms > 0
                && jiff::Timestamp::from_millisecond(self.at_ms).is_ok()
                && self.job.is_none_or(|job| job > 0),
            "Invalid memory source."
        );
        if let Some(excerpt) = &self.excerpt {
            ensure!(
                self.job.is_some()
                    && !excerpt.trim().is_empty()
                    && excerpt.len() <= 160
                    && !excerpt.chars().any(char::is_control),
                "Use a verified source excerpt of up to 160 bytes."
            );
        }
        if self.capture_revision.is_some() {
            ensure!(
                self.job.is_some()
                    && matches!(
                        self.reason,
                        Reason::Preference
                            | Reason::Decision
                            | Reason::BusinessRule
                            | Reason::Commitment
                    )
                    && matches!(action, Action::Save { .. } | Action::Correct { .. }),
                "Automatic memory requires a durable fact from a verified message."
            );
        } else {
            ensure!(
                self.reason == Reason::Requested,
                "This change requires an explicit request."
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Save { text: String },
    Correct { text: String },
    Undo {},
    Share { recipient: Agent },
    Unshare { recipient: Agent },
    Forget {},
}

/// Receipts remain safe to replay after a correction or retirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub scope: String,
    pub key: String,
    pub revision: i64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub note: Note,
    pub action: String,
    pub reason: Reason,
    pub job: Option<i64>,
    pub at_ms: Option<i64>,
    pub excerpt: Option<String>,
    pub audience: Vec<Agent>,
}

async fn capture(db: &Connection, agent: Agent) -> Result<Capture> {
    let Some(row) = db
        .query(
            "SELECT enabled,revision FROM note_capture WHERE agent=?1",
            [agent.id()],
        )
        .await?
        .next()
        .await?
    else {
        return Ok(Capture::default());
    };
    Ok(Capture {
        enabled: row.get::<i64>(0)? == 1,
        revision: row.get(1)?,
    })
}

impl Notebook {
    pub async fn capture(&self, agent: Agent) -> Result<Capture> {
        capture(&self.db, agent).await
    }

    /// Read all decisions for an update page without a query per specialist.
    pub async fn policies(&self) -> Result<std::collections::HashMap<Agent, Capture>> {
        let mut values = std::collections::HashMap::new();
        let mut rows = self
            .db
            .query("SELECT agent,enabled,revision FROM note_capture", ())
            .await?;
        while let Some(row) = rows.next().await? {
            values.insert(
                row.get::<String>(0)?.parse()?,
                Capture {
                    enabled: row.get::<i64>(1)? == 1,
                    revision: row.get(2)?,
                },
            );
        }
        Ok(values)
    }

    pub async fn set_capture(
        &mut self,
        agent: Agent,
        expected: i64,
        enabled: bool,
    ) -> Result<Capture> {
        history::write(&mut self.db, async |tx| {
            let current = capture(tx, agent).await?;
            if current.enabled == enabled
                && expected >= 0
                && (expected == current.revision || expected == current.revision - 1)
            {
                return Ok(current);
            }
            ensure!(
                current.revision == expected,
                "The memory setting changed. Check its version."
            );
            let revision = expected
                .checked_add(1)
                .context("Memory setting version limit reached.")?;
            tx.execute(
                "INSERT INTO note_capture(agent,revision,enabled) VALUES(?1,?2,?3)
             ON CONFLICT(agent) DO UPDATE SET revision=excluded.revision,enabled=excluded.enabled",
                (agent.id(), revision, i64::from(enabled)),
            )
            .await?;
            Ok(Capture { enabled, revision })
        })
        .await
    }

    /// Compatibility path for owner-only local commands, including company notes.
    pub async fn set(
        &mut self,
        scope: &str,
        key: &str,
        expected: i64,
        text: Option<&str>,
    ) -> Result<Note> {
        valid_scope(scope)?;
        validate_key(key)?;
        let text = text.map(str::trim);
        history::write(&mut self.db, async |tx| {
            let before = history::revisions(tx, scope, key, 1).await?;
            let current = before.first();
            if let Some(previous) = current
                && previous.note.text.as_deref() == text
                && (expected == previous.note.revision || expected == previous.note.revision - 1)
            {
                return Ok(previous.note.clone());
            }
            let action = match text {
                None => Action::Forget {},
                Some(text) if current.is_some_and(|r| r.note.text.is_some()) => {
                    Action::Correct { text: text.into() }
                }
                Some(text) => Action::Save { text: text.into() },
            };
            let change = prepare(scope, key, expected, &before, &action, None)?;
            history::store(tx, &change, current, None).await?;
            Ok(change.note)
        })
        .await
    }

    pub async fn apply(
        &mut self,
        origin: &Origin,
        operation: &str,
        key: &str,
        expected: i64,
        action: &Action,
    ) -> Result<Receipt> {
        validate_key(key)?;
        ensure!(
            !operation.trim().is_empty()
                && operation.len() <= 128
                && !operation.chars().any(char::is_control),
            "Use a stable memory request ID of up to 128 bytes."
        );
        origin.validate(action)?;
        let scope = origin.agent.id();
        let operation = fingerprint(operation);
        let digest = fingerprint(&serde_json::to_string(&(
            scope,
            origin.job,
            origin.capture_revision,
            origin.reason,
            key,
            expected,
            action,
        ))?);
        history::write(&mut self.db, async |tx| {
            if let Some(receipt) = history::replay(tx, &operation, &digest).await? {
                return Ok(receipt);
            }
            let limit = if matches!(action, Action::Undo {}) {
                2
            } else {
                1
            };
            let before = history::revisions(tx, scope, key, limit).await?;
            if let Some(version) = origin.capture_revision {
                let grant = capture(tx, origin.agent).await?;
                ensure!(
                    grant.enabled && grant.revision == version,
                    "Automatic memory permission changed."
                );
                ensure!(
                    before.first().is_none_or(|r| r.note.text.is_some()),
                    "A forgotten topic needs an explicit request."
                );
            }
            let change = prepare(scope, key, expected, &before, action, Some(origin))?;
            history::store(tx, &change, before.first(), Some((&operation, &digest))).await?;
            let note = change.note;
            Ok(Receipt {
                scope: note.scope,
                key: note.key,
                revision: note.revision,
                id: note.id,
            })
        })
        .await
    }
}

fn validate_key(key: &str) -> Result<()> {
    ensure!(
        (2..=48).contains(&key.len())
            && key
                .split('-')
                .all(|part| !part.is_empty() && part.chars().all(char::is_alphanumeric))
            && key.to_lowercase() == key,
        "Use a lowercase topic of 2–48 bytes. Join words with hyphens."
    );
    Ok(())
}

fn prepare(
    scope: &str,
    key: &str,
    expected: i64,
    before: &[Revision],
    action: &Action,
    origin: Option<&Origin>,
) -> Result<Revision> {
    let current = before.first();
    ensure!(
        expected == current.map_or(0, |r| r.note.revision),
        "This note changed. Check its version with meeseeks memory list {scope}."
    );
    let previous = current.and_then(|r| r.note.text.as_deref());
    ensure!(
        previous.is_some() || matches!(action, Action::Save { .. }),
        "This topic has no active note."
    );
    // New text is always private to its scope. An old grant never authorizes a new fact.
    let mut audience = Vec::new();
    let (label, text) = match action {
        Action::Save { text } => {
            ensure!(
                previous.is_none(),
                "Correct the existing note with its current version."
            );
            ("save", Some(text.trim()))
        }
        Action::Correct { text } => {
            ensure!(previous != Some(text.trim()), "The fact is unchanged.");
            ("correct", Some(text.trim()))
        }
        Action::Forget {} => ("forget", None),
        Action::Share { recipient } | Action::Unshare { recipient } => {
            ensure!(recipient.id() != scope, "Choose another agent.");
            audience = current.context("Missing note.")?.audience.clone();
            if matches!(action, Action::Share { .. }) {
                ensure!(
                    !audience.contains(recipient),
                    "This agent already has access."
                );
                audience.push(*recipient);
                ("share", previous)
            } else {
                ensure!(audience.contains(recipient), "This agent has no access.");
                audience.retain(|a| a != recipient);
                ("unshare", previous)
            }
        }
        Action::Undo {} => {
            let text = match current.context("Missing note.")?.action.as_str() {
                "save" => None,
                "correct" => Some(
                    before
                        .get(1)
                        .and_then(|r| r.note.text.as_deref())
                        .context("Missing earlier fact.")?,
                ),
                "share" => {
                    audience = before
                        .get(1)
                        .context("Missing earlier audience.")?
                        .audience
                        .clone();
                    previous
                }
                _ => anyhow::bail!("No reversible change. Make an explicit correction or share."),
            };
            ("undo", text)
        }
    };
    if let Some(value) = text {
        ensure!(
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control),
            "Keep a note to one line of up to 512 bytes."
        );
    }
    Ok(Revision {
        note: Note {
            scope: scope.to_owned(),
            key: key.to_owned(),
            revision: expected
                .checked_add(1)
                .context("Note version limit reached.")?,
            text: text.map(str::to_owned),
            id: Uuid::new_v4().to_string(),
        },
        audience,
        action: label.into(),
        reason: origin.map_or(Reason::Manual, |o| o.reason),
        job: origin.and_then(|o| o.job),
        at_ms: Some(origin.map_or_else(|| jiff::Timestamp::now().as_millisecond(), |o| o.at_ms)),
        excerpt: origin
            .filter(|_| text.is_some())
            .and_then(|o| o.excerpt.clone()),
    })
}

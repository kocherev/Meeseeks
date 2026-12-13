//! Changes to the owner's agent profiles, their instructions and their routines.
mod proposal;
mod store;

use crate::skills;
use anyhow::{Context, Result, ensure};
use meeseeks_device::{
    AgentId, fingerprint,
    roster::{
        Action, AgentProfile, MAX_NAME_CHARS, MAX_PROFILES, MAX_ROLE_CHARS, MAX_SOUL_BYTES,
        Receipt, Roster,
    },
};
use turso::{Connection, transaction::TransactionBehavior};

pub struct Registry {
    db: Connection,
}

/// Bound by Core to the active main agent. Expired grants can only recover a receipt.
#[derive(Clone, Copy)]
pub struct Starter<'a> {
    pub main: AgentId,
    pub skill: &'a skills::InitialSkill,
    pub replay_only: bool,
}

/// Choose the initial roster before creating files for the first time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileSeed {
    New,
    Legacy,
}

impl Registry {
    /// Replaying the same request returns the original receipt, even after later edits.
    pub async fn apply(
        &mut self,
        request: &str,
        expected_revision: i64,
        action: &Action,
    ) -> Result<Receipt> {
        self.apply_prepared(request, expected_revision, action, |_| Ok(()))
            .await
            .map(|(receipt, _)| receipt)
    }

    /// A new or restored profile can be advertised only when its workspace is ready.
    pub async fn apply_prepared(
        &mut self,
        request: &str,
        expected_revision: i64,
        action: &Action,
        prepare: impl FnOnce(AgentId) -> Result<()>,
    ) -> Result<(Receipt, Roster)> {
        let (receipt, roster, _) = self
            .apply_with_starter(request, expected_revision, action, None, prepare)
            .await?;
        Ok((receipt, roster))
    }

    /// A starter targets only the newly generated ID. Both stores share this transaction.
    pub async fn apply_with_starter(
        &mut self,
        request: &str,
        expected_revision: i64,
        action: &Action,
        starter: Option<Starter<'_>>,
        prepare: impl FnOnce(AgentId) -> Result<()>,
    ) -> Result<(Receipt, Roster, Option<skills::Receipt>)> {
        ensure!(
            request.len() <= 128
                && !request.trim().is_empty()
                && !request.chars().any(char::is_control),
            "Use a request ID of 1–128 bytes."
        );
        validate(action)?;
        let digest = fingerprint(&if let Some(start) = starter {
            ensure!(
                matches!(action, Action::Create { .. }),
                "Only a new agent can receive a starter skill."
            );
            serde_json::to_string(&(expected_revision, action, start.main, start.skill))?
        } else {
            // Keep receipts from older clients byte compatible.
            serde_json::to_string(&(expected_revision, action))?
        });
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        // A failed read after commit could keep serving the previous main agent.
        let result = async {
            let (receipt, replay) = apply(
                &tx,
                request,
                expected_revision,
                action,
                &digest,
                starter.is_some_and(|s| s.replay_only),
            )
            .await?;
            let skill = if let Some(start) = starter {
                Some(
                    start
                        .skill
                        .add(&tx, start.main, request, receipt.agent, replay)
                        .await?,
                )
            } else {
                None
            };
            let roster = store::snapshot(&tx).await?;
            if !replay && matches!(action, Action::Create { .. } | Action::Restore { .. }) {
                prepare(receipt.agent)?;
            }
            Ok((receipt, roster, skill))
        }
        .await;
        store::finish(tx, result).await
    }
}

fn validate(action: &Action) -> Result<()> {
    fn label(text: &str, limit: usize) -> Result<()> {
        ensure!(
            text.len() <= limit * 4
                && !text.is_empty()
                && text.trim() == text
                && text.chars().count() <= limit
                && !text.chars().any(char::is_control),
            "Use a single line of 1–{limit} characters without leading or trailing space."
        );
        Ok(())
    }
    fn instructions(text: &str) -> Result<()> {
        ensure!(
            text.len() <= MAX_SOUL_BYTES
                && !text.trim().is_empty()
                && !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
            "Use nonempty Soul text of at most {MAX_SOUL_BYTES} bytes."
        );
        Ok(())
    }
    match action {
        Action::Create { name, role, soul } => {
            label(name, MAX_NAME_CHARS)?;
            label(role, MAX_ROLE_CHARS)?;
            instructions(soul)?;
        }
        Action::Edit { name, role, .. } => {
            ensure!(
                name.is_some() || role.is_some(),
                "Supply a name or role to edit."
            );
            if let Some(name) = name {
                label(name, MAX_NAME_CHARS)?;
            }
            if let Some(role) = role {
                label(role, MAX_ROLE_CHARS)?;
            }
        }
        Action::SetSoul { soul, .. } => instructions(soul)?,
        _ => {}
    }
    Ok(())
}

async fn apply(
    db: &Connection,
    request: &str,
    expected: i64,
    action: &Action,
    digest: &str,
    replay_only: bool,
) -> Result<(Receipt, bool)> {
    if let Some(row) = db
        .query(
            "SELECT digest,revision,agent FROM roster_receipts WHERE request=?1",
            [request],
        )
        .await?
        .next()
        .await?
    {
        ensure!(
            row.get::<String>(0)? == digest,
            "This request ID was used for a different change."
        );
        return Ok((
            Receipt {
                revision: row.get(1)?,
                agent: row.get::<String>(2)?.parse()?,
            },
            true,
        ));
    }
    ensure!(
        !replay_only,
        "Library access changed. Send a fresh message."
    );
    if let Some(job) = request
        .strip_prefix("chat.")
        .and_then(|id| id.parse::<i64>().ok())
    {
        ensure!(
            db.query("SELECT 1 FROM soul_proposals WHERE job=?1", [job])
                .await?
                .next()
                .await?
                .is_none(),
            "A change already exists for this message."
        );
    }
    let mut roster = store::snapshot(db).await?;
    ensure!(
        roster.revision == expected,
        "The roster changed. Check the latest revision."
    );
    let revision = expected
        .checked_add(1)
        .context("Roster revision limit reached.")?;
    let agent = change(db, &mut roster, action).await?;
    ensure!(
        db.execute(
            "UPDATE agent_roster SET revision=?1,main=?2 WHERE id=1 AND revision=?3",
            (revision, roster.main.id(), expected)
        )
        .await?
            == 1,
        "The roster changed. Check the latest revision."
    );
    db.execute(
        "INSERT INTO roster_receipts(request,digest,revision,agent) VALUES(?1,?2,?3,?4)",
        (request, digest, revision, agent.id()),
    )
    .await?;
    Ok((Receipt { revision, agent }, false))
}

fn available(roster: &Roster, id: AgentId, name: &str) -> Result<()> {
    let key = name.to_lowercase();
    ensure!(
        roster
            .agents
            .iter()
            .all(|a| a.id == id || a.name.to_lowercase() != key),
        "An agent already has that name."
    );
    Ok(())
}

fn active(roster: &Roster, id: AgentId) -> Result<&AgentProfile> {
    let agent = roster.profile(id).context("Unknown agent.")?;
    ensure!(!agent.archived, "Restore this agent before changing it.");
    Ok(agent)
}

async fn change(db: &Connection, roster: &mut Roster, action: &Action) -> Result<AgentId> {
    let id = match action {
        Action::Create { name, role, soul } => {
            ensure!(
                roster.agents.len() < MAX_PROFILES,
                "This profile has reached the limit of {MAX_PROFILES} agents."
            );
            let id = AgentId::generate();
            available(roster, id, name)?;
            store::insert(db, id, name, role, soul).await?;
            id
        }
        Action::Edit { id, name, role } => {
            let agent = active(roster, *id)?;
            let name = name.as_deref().unwrap_or(&agent.name);
            let role = role.as_deref().unwrap_or(&agent.role);
            available(roster, *id, name)?;
            db.execute(
                "UPDATE agent_profiles SET name=?1,role=?2 WHERE agent=?3",
                (name, role, id.id()),
            )
            .await?;
            *id
        }
        Action::SetMain { id } => {
            active(roster, *id)?;
            roster.main = *id;
            *id
        }
        Action::Archive { id } => {
            active(roster, *id)?;
            ensure!(roster.main != *id, "Choose a different main agent first.");
            archive(db, *id).await?;
            *id
        }
        Action::Restore { id } => {
            let agent = roster.profile(*id).context("Unknown agent.")?;
            ensure!(agent.archived, "This agent is already active.");
            // Restoration does not authorize resuming unattended work.
            db.execute(
                "UPDATE agent_profiles SET archived=0 WHERE agent=?1",
                [id.id()],
            )
            .await?;
            *id
        }
        Action::SetSoul { id, soul } => {
            let current = active(roster, *id)?.soul_revision;
            store::append_soul(db, *id, current, soul).await?;
            *id
        }
        Action::UndoSoul { id, revision } => {
            let current = active(roster, *id)?.soul_revision;
            ensure!(*revision < current, "Select an earlier Soul revision.");
            let old = store::soul(db, *id, Some(*revision)).await?;
            store::append_soul(db, *id, current, &old.text).await?;
            *id
        }
    };
    Ok(id)
}

async fn archive(db: &Connection, id: AgentId) -> Result<()> {
    ensure!(
        db.query(
            "SELECT 1 FROM jobs WHERE agent=?1 AND status IN ('queued','running') LIMIT 1",
            [id.id()]
        )
        .await?
        .next()
        .await?
        .is_none(),
        "Finish or cancel this agent's pending work first."
    );
    db.execute(
        "UPDATE reminders SET paused=1 WHERE paused=0 AND EXISTS
            (SELECT 1 FROM jobs j WHERE j.id=reminders.job AND j.agent=?1)",
        [id.id()],
    )
    .await?;
    db.execute(
        "UPDATE agent_profiles SET archived=1 WHERE agent=?1",
        [id.id()],
    )
    .await?;
    Ok(())
}

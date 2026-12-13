//! An agent can propose a new Soul for itself. Only a separate owner message can apply it.
use super::*;
use meeseeks_device::roster::Soul;

const TTL: i64 = 24 * 60 * 60;

impl Registry {
    pub async fn propose_soul(
        &self,
        job: i64,
        expected: i64,
        action: &Action,
        now: i64,
    ) -> Result<Soul> {
        validate(action)?;
        let current = self.snapshot().await?;
        ensure!(current.revision == expected, "The roster changed.");
        let id = current.main;
        let previous = active(&current, id)?.soul_revision;
        let text = match action {
            Action::SetSoul { id: target, soul } if *target == id => soul.clone(),
            Action::UndoSoul {
                id: target,
                revision,
            } if *target == id && *revision < previous => {
                self.soul(id, Some(*revision)).await?.text
            }
            _ => anyhow::bail!("Expected a change to the current main agent's Soul."),
        };
        let body = serde_json::to_string(action)?;
        let key = format!("chat.{job}");
        let changed=self.db.execute(
            "INSERT INTO soul_proposals(job,agent,roster_revision,created_at,action)
            SELECT ?1,?2,?3,?4,?5 WHERE NOT EXISTS(SELECT 1 FROM roster_receipts WHERE request=?6)
            ON CONFLICT(job) DO UPDATE SET job=excluded.job
            WHERE agent=excluded.agent AND roster_revision=excluded.roster_revision AND action=excluded.action",
            (job,id.id(),expected,now,body.as_str(),key.as_str())).await?;
        ensure!(changed == 1, "A change already exists for this message.");
        Ok(Soul {
            agent: id,
            revision: previous.checked_add(1).context("Revision limit reached.")?,
            text,
        })
    }

    pub async fn proposed(&self, proposal: i64, agent: AgentId, now: i64) -> Result<(i64, Action)> {
        let row = self
            .db
            .query(
                "SELECT roster_revision,action FROM soul_proposals
            WHERE job=?1 AND agent=?2 AND created_at BETWEEN ?3 AND ?4",
                (proposal, agent.id(), now.saturating_sub(TTL), now),
            )
            .await?
            .next()
            .await?
            .context("Missing or expired proposal.")?;
        Ok((row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?))
    }
}

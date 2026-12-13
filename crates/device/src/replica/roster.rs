//! The replica retains only owner-visible metadata and never caches Soul text.
use super::{Agent, Device, Request, Updates};
use crate::roster::{Action, Receipt, Roster, Soul};
use anyhow::{Context, Result, ensure};

impl Device {
    pub async fn roster(&self) -> Result<Option<Roster>> {
        let row = self
            .db
            .query("SELECT roster FROM settings WHERE id=1", ())
            .await?
            .next()
            .await?
            .context("Device settings missing.")?;
        let Some(value) = row.get::<Option<String>>(0)? else {
            return Ok(None);
        };
        let roster: Roster = serde_json::from_str(&value)?;
        roster.validate()?;
        Ok(Some(roster))
    }

    pub async fn main_agent(&self) -> Result<Agent> {
        Ok(self.roster().await?.map_or(Agent::Chad, |r| r.main))
    }

    pub async fn fetch_roster(&self) -> Result<Roster> {
        let roster = self.request(Request::Roster).await?;
        self.remember_roster(&roster).await?;
        Ok(roster)
    }

    pub async fn edit_roster(
        &self,
        request: &str,
        expected_revision: i64,
        action: &Action,
    ) -> Result<Receipt> {
        let change = Request::RosterEdit {
            request: request.to_owned(),
            expected_revision,
            action: action.clone(),
        };
        ensure!(
            serde_json::to_vec(&change)?.len() <= crate::REQUEST_LIMIT,
            "Roster edit too large."
        );
        let receipt: Receipt = self.request(change).await?;
        let matches_agent = match action {
            Action::Create { .. } => matches!(receipt.agent, Agent::Custom(_)),
            Action::Edit { id, .. }
            | Action::Archive { id }
            | Action::Restore { id }
            | Action::SetMain { id }
            | Action::SetSoul { id, .. }
            | Action::UndoSoul { id, .. } => receipt.agent == *id,
        };
        ensure!(
            matches_agent && expected_revision.checked_add(1) == Some(receipt.revision),
            "Unexpected roster receipt."
        );
        Ok(receipt)
    }

    pub async fn soul(&self, agent: Agent, revision: Option<i64>) -> Result<Soul> {
        let soul: Soul = self.request(Request::AgentSoul { agent, revision }).await?;
        ensure!(
            soul.agent == agent
                && soul.revision > 0
                && revision.is_none_or(|r| r == soul.revision)
                && soul.text.len() <= crate::REQUEST_LIMIT,
            "Unexpected Soul revision."
        );
        Ok(soul)
    }

    pub async fn remember_roster(&self, roster: &Roster) -> Result<bool> {
        roster.validate()?;
        if let Some(previous) = self.roster().await? {
            if previous.revision == roster.revision {
                ensure!(previous == *roster, "Conflicting versions of the roster.");
                return Ok(false);
            }
            ensure!(
                previous.revision < roster.revision
                    && previous.agents.iter().all(|a| roster
                        .profile(a.id)
                        .is_some_and(|updated| updated.soul_revision >= a.soul_revision)),
                "The roster lost an agent or an earlier revision."
            );
        }
        let active: Vec<_> = roster.active().collect();
        self.save_membership(&active, Some(roster)).await?;
        Ok(true)
    }

    pub async fn remember_agents(&self, agents: &[Agent]) -> Result<bool> {
        let agents = if agents.is_empty() {
            &[Agent::Chad][..]
        } else {
            agents
        };
        ensure!(
            agents.iter().all(|agent| Agent::ALL.contains(agent)),
            "Custom agents require roster metadata."
        );
        if let Some(current) = self.roster().await? {
            ensure!(
                !current.has_archived_builtin(),
                "Update Core to preserve archived agents."
            );
        } else if self.known_agents().await? == agents {
            return Ok(false);
        }
        self.save_membership(agents, None).await?;
        Ok(true)
    }

    async fn save_membership(&self, active: &[Agent], roster: Option<&Roster>) -> Result<()> {
        let tx = self.db.unchecked_transaction().await?;
        if let Some(roster) = roster {
            let ids: Vec<_> = roster.agents.iter().map(|a| a.id).collect();
            tx.execute(
                "INSERT OR IGNORE INTO agents(agent) SELECT value FROM json_each(?1)",
                [serde_json::to_string(&ids)?],
            )
            .await?;
        }
        // Keep inactive rows so that drafts and unacknowledged sends survive archival.
        tx.execute(
            "UPDATE agents SET known=agent IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(active)?],
        )
        .await?;
        tx.execute(
            "UPDATE settings SET roster=?1 WHERE id=1",
            [roster.map(serde_json::to_string).transpose()?],
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn remember_page(
        &self,
        page: &Updates,
        current: Option<&Roster>,
    ) -> Result<bool> {
        if let Some(roster) = &page.roster {
            ensure!(
                page.changes
                    .iter()
                    .all(|c| roster.profile(c.job.agent).is_some()),
                "Received work for an unknown agent."
            );
            // Live activity can change many times within one roster revision.
            if Some(roster) == current {
                return Ok(false);
            }
            self.remember_roster(roster).await
        } else {
            ensure!(
                page.changes
                    .iter()
                    .all(|c| Agent::ALL.contains(&c.job.agent)),
                "Custom agents require roster metadata."
            );
            self.remember_agents(&page.agents).await
        }
    }
}

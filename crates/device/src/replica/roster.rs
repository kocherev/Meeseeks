//! The replica retains only owner-visible metadata and never caches Soul text.
use super::{Agent, Device, Request, Updates};
use crate::context::Settings;
use crate::roster::{Action, Receipt, Roster, Soul};
use anyhow::{Context, Result, ensure};

impl Device {
    async fn saved_context(&self) -> Result<(Option<Settings>, bool)> {
        let row = self
            .db
            .query(
                "SELECT context_settings,context_active FROM settings WHERE id=1",
                (),
            )
            .await?
            .next()
            .await?
            .context("Device settings missing.")?;
        let saved = row
            .get::<Option<String>>(0)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?;
        Ok((saved, row.get::<i64>(1)? == 1))
    }

    pub async fn context(&self) -> Result<Option<Settings>> {
        self.context_for(self.roster().await?.as_ref()).await
    }

    pub(crate) async fn context_for(&self, roster: Option<&Roster>) -> Result<Option<Settings>> {
        let (settings, active) = self.saved_context().await?;
        if !active {
            return Ok(None);
        }
        let settings = settings.context("Missing memory settings.")?;
        settings.validate(roster.context("Missing roster.")?, None)?;
        Ok(Some(settings))
    }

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
        let current = self.roster().await?;
        if current.as_ref() == Some(roster) {
            return Ok(false);
        }
        self.save_roster(roster, None, current.as_ref()).await
    }

    async fn save_roster(
        &self,
        roster: &Roster,
        context: Option<&Settings>,
        current: Option<&Roster>,
    ) -> Result<bool> {
        roster.validate()?;
        if let Some(previous) = current {
            if previous.revision == roster.revision {
                ensure!(previous == roster, "Conflicting versions of the roster.");
            } else {
                ensure!(
                    previous.revision < roster.revision
                        && previous.agents.iter().all(|a| roster
                            .profile(a.id)
                            .is_some_and(|updated| updated.soul_revision >= a.soul_revision)),
                    "The roster lost an agent or an earlier revision."
                );
            }
        }
        if let Some(settings) = context {
            settings.validate(roster, self.saved_context().await?.0.as_ref())?;
        }
        let active: Vec<_> = roster.active().collect();
        self.save_membership(&active, Some(roster), context).await?;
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
        self.save_membership(agents, None, None).await?;
        Ok(true)
    }

    async fn save_membership(
        &self,
        active: &[Agent],
        roster: Option<&Roster>,
        context: Option<&Settings>,
    ) -> Result<()> {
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
            "UPDATE settings SET roster=?1,context_settings=COALESCE(?2,context_settings),
                context_active=(?2 IS NOT NULL) WHERE id=1",
            (
                roster.map(serde_json::to_string).transpose()?,
                context.map(serde_json::to_string).transpose()?,
            ),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn remember_page(
        &self,
        page: &Updates,
        current: Option<&Roster>,
        context: Option<&Settings>,
    ) -> Result<bool> {
        if let Some(roster) = &page.roster {
            ensure!(
                page.changes
                    .iter()
                    .all(|c| roster.profile(c.job.agent).is_some()),
                "Received work for an unknown agent."
            );
            // Live activity can change many times within one roster revision.
            if Some(roster) == current && page.context.as_ref() == context {
                return Ok(false);
            }
            self.save_roster(roster, page.context.as_ref(), current)
                .await
        } else {
            ensure!(
                page.context.is_none(),
                "Memory settings require roster metadata."
            );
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

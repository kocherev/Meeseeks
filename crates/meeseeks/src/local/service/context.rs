//! Bind each tool call to the active, authenticated turn. Model arguments never select a caller.
mod history;
mod intent;
mod memory;
mod subject;
use super::*;
use meeseeks::memory::{Action, Origin, Reason};
use meeseeks_device::context::{Grant, Policy, Settings, VERSION};

impl Store {
    pub(super) fn chat_access(
        &self,
        agent: Agent,
        tools: ChatTools,
        requested: u8,
        grant: Option<Grant>,
    ) -> Result<ChatAccess> {
        let mut context = self.permitted_context(agent, grant)?;
        let mut management = if self.roster.main == agent {
            requested
        } else {
            0
        };
        if requested == meeseeks::ledger::delegation::VERSION {
            let pin = context
                .as_mut()
                .filter(|g| {
                    g.version >= meeseeks_device::context::DELEGATION
                        && g.roster_revision.is_some_and(|r| r > 0)
                })
                .context("Delegation needs a supported context and a known roster.")?;
            if management == 0 || pin.roster_revision != Some(self.roster.revision) {
                // Preserve ordinary chat across an edit without authorizing a new recipient.
                management = management.min(1);
                pin.roster_revision = None;
            }
        }
        Ok(ChatAccess {
            tools,
            management,
            context,
        })
    }

    pub(super) fn context_settings(&self) -> Result<Settings> {
        let mut revision = self
            .roster
            .revision
            .checked_add(self.library.revision())
            .and_then(|r| r.checked_add(self.computer.revision()))
            .context("Context version limit reached.")?;
        let mut agents = Vec::with_capacity(self.roster.agents.len());
        let capture = &self.policies;
        for profile in &self.roster.agents {
            let policy = capture.get(&profile.id).copied().unwrap_or_default();
            revision = revision
                .checked_add(policy.revision)
                .context("Context version limit reached.")?;
            agents.push(Policy {
                agent: profile.id,
                enabled: policy.enabled,
                revision: policy.revision,
            });
        }
        Ok(Settings {
            version: VERSION,
            revision,
            agents,
        })
    }

    pub(super) fn permitted_context(
        &self,
        agent: Agent,
        grant: Option<Grant>,
    ) -> Result<Option<Grant>> {
        let Some(mut grant) = grant else {
            return Ok(None);
        };
        ensure!(
            (1..=VERSION).contains(&grant.version),
            gateway::ClientError::Upgrade
        );
        if let Some(revision) = grant.capability_revision {
            ensure!(
                grant.version >= meeseeks_device::context::CAPABILITIES && revision > 0,
                "Unsupported library permission."
            );
            if revision != self.context_settings()?.revision {
                grant.capability_revision = None;
            }
        }
        if let Some(revision) = grant.capture_revision {
            let current = self.policies.get(&agent).copied().unwrap_or_default();
            // An ordinary queued message can still be delivered after consent is withdrawn.
            if !current.enabled || current.revision != revision {
                grant.capture_revision = None;
            }
        }
        Ok(Some(grant))
    }

    pub(super) async fn active_chat(&mut self, thread: &str, turn: &str) -> Result<Job> {
        let (agent, active) = self
            .active
            .iter()
            .find(|(_, a)| a.accepts(thread, turn))
            .context("This turn is no longer active.")?;
        let job = self
            .ledger
            .get(active.id)
            .await?
            .context("Missing active job.")?;
        ensure!(
            job.agent == *agent && self.roster.profile(*agent).is_some_and(|p| !p.archived),
            "Agent unavailable."
        );
        Ok(job)
    }

    pub(super) async fn verify_origin(&self, device: Option<String>) -> Result<()> {
        if let Some(id) = device {
            ensure!(
                self.devices.active(&id).await?,
                "This device is no longer paired."
            );
        }
        Ok(())
    }

    pub(super) async fn context_turn(&mut self, thread: &str, turn: &str) -> Result<(Job, Grant)> {
        let job = self.active_chat(thread, turn).await?;
        let (device, grant) = self.ledger.context_origin(job.id).await?;
        self.verify_origin(device).await?;
        let current = self
            .permitted_context(job.agent, Some(grant))?
            .context("This turn has no memory access.")?;
        Ok((job, current))
    }
}

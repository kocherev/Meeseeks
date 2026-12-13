//! Only Core chooses what crosses from an owner's message into another agent.
mod intent;
use super::*;
use meeseeks::ledger::delegation::{Delegation, Stage, VERSION};
use meeseeks_device::context::DELEGATION;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    agent: String,
}

// The owner sees the job and its result. The prompt prepared for the model
// can include quoted output from a different chat and is never a user message.
pub(super) fn present(job: &mut Job) {
    if let Some(source) = job.request.strip_prefix("delegation:peer:") {
        job.prompt = format!("Specialist request for message #{source}");
    } else if let Some(source) = job.request.strip_prefix("delegation:review:") {
        job.prompt = format!("Review for message #{source}");
    }
}

impl Service {
    pub(super) async fn delegation_tool(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
        args: &Value,
    ) -> Result<Value> {
        let (job, grant) = store.context_turn(thread, turn).await?;
        store.ledger.agent_origin(job.id, VERSION).await?;
        ensure!(
            job.agent == store.roster.main
                && grant.version >= DELEGATION
                && grant.roster_revision == Some(store.roster.revision),
            "Delegation requires a current, authorized main-agent turn."
        );
        let Some((target, brief)) = Target::deserialize(args)
            .ok()
            .and_then(|call| intent::resolve(&store.roster, &job.prompt, &call.agent))
        else {
            return Ok(
                json!({"ok":false,"message":"Ask for a single self-contained instruction such as “Ask Sales to compare A and B.” No work was authorized by this call."}),
            );
        };
        let receipt = store
            .ledger
            .delegate(
                job.id,
                target,
                brief,
                jiff::Timestamp::now().as_millisecond(),
            )
            .await?;
        store
            .active
            .get_mut(&job.agent)
            .context("Missing owner turn.")?
            .delegating = true;
        self.reminders.notify_one();
        self.changed.send_replace(());
        Ok(json!({"ok":true,"message":serde_json::to_string(&receipt)?}))
    }
}

impl Store {
    pub(super) async fn stop_handoff(&mut self, link: &Delegation, reason: &str) -> Result<bool> {
        if !self.ledger.stop_delegation(link.source, reason).await? {
            return Ok(false);
        }
        // Only interrupt these exact jobs. Either agent may already be processing
        // a different direct message while the other agent is answering.
        for active in self.active.values().filter(|a| link.stage(a.id).is_some()) {
            active.cancel.send_replace(true);
        }
        self.push.wake();
        Ok(true)
    }

    pub(super) async fn authorized_handoff(
        &mut self,
        link: &Delegation,
        time: i64,
    ) -> Result<bool> {
        if link.closed {
            return Ok(false);
        }
        let reason = if link.due <= time {
            "The handoff timed out. Ask again if you still need it."
        } else if self.roster.revision != link.roster_revision
            || self.roster.main != link.main
            || link.target == link.main
            || self.active_profile(link.main).is_err()
            || self.active_profile(link.target).is_err()
        {
            "The team changed. Check who should receive this request."
        } else if let Some(device) = &link.device
            && !self.devices.active(device).await?
        {
            "The device that requested this work was unpaired."
        } else {
            return Ok(true);
        };
        self.stop_handoff(link, reason).await?;
        Ok(false)
    }

    /// Recheck queued jobs as well as live turns. A busy specialist may never
    /// claim a queued job before the deadline or an owner change.
    pub(super) async fn handoff_deadline(&mut self, time: i64) -> Result<(Option<i64>, bool)> {
        let mut next = None;
        let mut changed = false;
        for link in self.ledger.active_delegations().await? {
            if self.authorized_handoff(&link, time).await? {
                next.get_or_insert(link.due);
            } else {
                changed = true;
            }
        }
        Ok((next, changed))
    }

    pub(super) async fn owner_finished(&mut self, source: i64, status: &str) -> Result<()> {
        let link = self
            .ledger
            .delegation(source)
            .await?
            .context("Missing handoff receipt.")?;
        if status != "complete" {
            self.stop_handoff(&link, "The main agent was interrupted.")
                .await?;
        } else if self
            .authorized_handoff(&link, jiff::Timestamp::now().as_millisecond())
            .await?
        {
            self.wake(link.target);
        }
        Ok(())
    }

    pub(super) async fn claim_handoff(&mut self, job: &Job) -> Result<Option<Delegation>> {
        let Some(link) = self.ledger.delegation(job.id).await? else {
            self.ledger
                .reconcile_delegations(jiff::Timestamp::now().as_millisecond())
                .await?;
            return Ok(None);
        };
        let expected = match link.stage(job.id) {
            Some(Stage::Peer) => job.agent == link.target,
            Some(Stage::Review) => job.agent == link.main,
            _ => false,
        };
        if !expected || job.has_image || link.current() != job.id || job.prompt.len() > 128 * 1024 {
            self.stop_handoff(&link, "Invalid handoff. Check the original request.")
                .await?;
            return Ok(None);
        }
        let allowed = self
            .authorized_handoff(&link, jiff::Timestamp::now().as_millisecond())
            .await?;
        Ok(allowed.then_some(link))
    }

    pub(super) async fn handoff_finished(
        &mut self,
        job: &Job,
        link: &Delegation,
        status: &str,
        output: &str,
    ) -> Result<()> {
        let time = jiff::Timestamp::now().as_millisecond();
        if self
            .active
            .get(&job.agent)
            .is_some_and(|a| *a.cancel.borrow())
        {
            self.stop_handoff(link, "The handoff was stopped.").await?;
        } else if self.authorized_handoff(link, time).await? {
            let saved = self
                .ledger
                .finish_delegation(job.id, status, output, time)
                .await?;
            if !saved.closed {
                self.wake(saved.main);
            }
        }
        Ok(())
    }
}

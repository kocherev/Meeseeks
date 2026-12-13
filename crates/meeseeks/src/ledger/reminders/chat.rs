//! Scope reminder access and the result of a change to one chat message.
use super::{
    Agent, ChatTools, Grant, Job, Ledger, ReminderAction, Reply, ScriptApprovals, apply, list,
    reminder,
};
use anyhow::{Context, Result, ensure};
use meeseeks_device::fingerprint;

impl Ledger {
    /// Only the first submission can grant access. Replaying an older request
    /// from a newer client cannot change its permissions or originating device.
    pub async fn accept_chat(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        device: Option<&str>,
        tools: ChatTools,
    ) -> Result<Job> {
        self.accept_owner_chat(agent, request, prompt, device, tools, 0)
            .await
    }

    pub async fn accept_owner_chat(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        device: Option<&str>,
        tools: ChatTools,
        agent_tools: u8,
    ) -> Result<Job> {
        Self::validate_request(request)?;
        ensure!(reminder::chat(prompt), "Expected a chat message.");
        let tx = self.db.unchecked_transaction().await?;
        let (job, inserted) = Self::insert(&tx, agent, request, prompt, None, None).await?;
        if inserted {
            tx.execute(
                "INSERT INTO reminder_actions(job,device,tasks) VALUES(?1,?2,?3)",
                (job.id, device, tools as i64),
            )
            .await?;
            if agent_tools > 0 {
                tx.execute(
                    "INSERT INTO chat_grants(job,tools) VALUES(?1,?2)",
                    (job.id, i64::from(agent_tools)),
                )
                .await?;
            }
        }
        tx.commit().await?;
        Ok(job)
    }

    /// The caller must also verify that this device and this agent still have access.
    pub async fn agent_origin(&self, id: i64, minimum: u8) -> Result<Option<String>> {
        let row = self
            .db
            .query(
                "SELECT a.device FROM chat_grants c JOIN reminder_actions a ON a.job=c.job
             JOIN jobs j ON j.id=c.job WHERE c.job=?1 AND c.tools>=?2 AND j.status='running'",
                (id, i64::from(minimum)),
            )
            .await?
            .next()
            .await?
            .context("This message has no agent access.")?;
        Ok(row.get(0)?)
    }

    /// None is the local owner. A missing grant is always an error.
    pub async fn reminder_origin(&self, id: i64) -> Result<(Option<String>, ChatTools)> {
        let row = self
            .db
            .query(
                "SELECT device,tasks FROM reminder_actions WHERE job=?1",
                [id],
            )
            .await?
            .next()
            .await?
            .context("This message has no reminder access.")?;
        Ok((row.get(0)?, ChatTools::from_level(row.get(1)?)))
    }

    pub async fn apply_reminder(
        &mut self,
        id: i64,
        action: &ReminderAction,
        now: i64,
    ) -> Result<Reply> {
        self.apply_with_scripts(id, action, now, &ScriptApprovals::new())
            .await
    }

    /// The call ID can change when Codex retries. Bind one successful change
    /// to the source job and its arguments, including the originally approved version.
    pub async fn apply_with_scripts(
        &mut self,
        id: i64,
        action: &ReminderAction,
        now: i64,
        scripts: &ScriptApprovals,
    ) -> Result<Reply> {
        let tx = self.db.unchecked_transaction().await?;
        let row = tx
            .query(
                "SELECT j.agent,a.digest,a.receipt,a.tasks FROM reminder_actions a
                 JOIN jobs j ON a.job=j.id WHERE j.id=?1 AND j.status='running'",
                [id],
            )
            .await?
            .next()
            .await?
            .context("No active reminder request.")?;
        let agent = row.get::<String>(0)?;
        let grant = Grant {
            job: id,
            tools: ChatTools::from_level(row.get(3)?),
            scripts,
        };
        let result = if matches!(action, ReminderAction::List {}) {
            // A lookup is quiet on paired devices and leaves any write receipt intact.
            tx.execute(
                "UPDATE reminder_actions SET used=1 WHERE job=?1 AND used=0",
                [id],
            )
            .await?;
            Reply::Confirm(list(&tx, &agent, &grant).await?)
        } else if let Some(saved) = row.get::<Option<String>>(1)? {
            if saved == fingerprint(&serde_json::to_string(action)?) {
                Reply::Confirm(row.get(2)?)
            } else {
                Reply::Reject(
                    "One schedule already changed. Ask for another change in a new message.",
                )
            }
        } else {
            let result = apply(&tx, &agent, action, now, &grant).await?;
            if let Reply::Confirm(receipt) = &result {
                let digest = fingerprint(&serde_json::to_string(action)?);
                let saved = tx
                    .execute(
                        "UPDATE reminder_actions SET used=1,digest=?1,receipt=?2
                     WHERE job=?3 AND digest IS NULL",
                        (digest, receipt.as_str(), id),
                    )
                    .await?;
                ensure!(saved == 1, "Missing reminder receipt.");
            }
            result
        };
        tx.commit().await?;
        Ok(result)
    }

    pub(in crate::ledger) async fn recover_receipts(&self, id: Option<i64>) -> Result<bool> {
        Ok(self
            .db
            .execute(
                "UPDATE jobs SET status='complete',
                 output=(SELECT receipt FROM reminder_actions WHERE job=jobs.id)
                 WHERE status='running' AND (?1 IS NULL OR id=?1)
                 AND EXISTS(SELECT 1 FROM reminder_actions WHERE job=jobs.id AND receipt IS NOT NULL)",
                [id],
            )
            .await?
            > 0)
    }
}

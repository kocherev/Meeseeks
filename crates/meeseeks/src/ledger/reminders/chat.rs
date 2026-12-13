//! Scope reminder access and the result of a change to one chat message.
use super::{Agent, Job, Ledger, ReminderAction, Reply, apply, list, reminder};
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
        tasks: bool,
    ) -> Result<Job> {
        Self::validate_request(request)?;
        ensure!(reminder::chat(prompt), "Expected a chat message.");
        let tx = self.db.unchecked_transaction().await?;
        let (job, inserted) = Self::insert(&tx, agent, request, prompt, None, None).await?;
        if inserted {
            tx.execute(
                "INSERT INTO reminder_actions(job,device,tasks) VALUES(?1,?2,?3)",
                (job.id, device, i64::from(tasks)),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(job)
    }

    /// None is the local owner. A missing grant is always an error.
    pub async fn reminder_origin(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query("SELECT device FROM reminder_actions WHERE job=?1", [id])
            .await?
            .next()
            .await?
            .context("This message has no reminder access.")?
            .get(0)?)
    }

    /// The call ID can change when Codex retries. Bind one successful change
    /// to the source job and its validated arguments instead.
    pub async fn apply_reminder(
        &mut self,
        id: i64,
        action: &ReminderAction,
        now: i64,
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
        let tasks = row.get::<i64>(3)? == 1;
        let result = if matches!(action, ReminderAction::List {}) {
            // A lookup is quiet on paired devices and leaves any write receipt intact.
            tx.execute(
                "UPDATE reminder_actions SET used=1 WHERE job=?1 AND used=0",
                [id],
            )
            .await?;
            Reply::Confirm(list(&tx, &agent, tasks).await?)
        } else if let Some(saved) = row.get::<Option<String>>(1)? {
            if saved == fingerprint(&serde_json::to_string(action)?) {
                Reply::Confirm(row.get(2)?)
            } else {
                Reply::Reject(
                    "One schedule already changed. Ask for another change in a new message.",
                )
            }
        } else {
            let result = apply(&tx, id, &agent, action, now, tasks).await?;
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

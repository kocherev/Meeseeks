//! A reconnect can recover the original receipt, but cannot expand the owner's grant.
use super::{ChatTools, Job, Ledger, delegation};
use anyhow::{Context, Result, ensure};
use meeseeks_device::{Agent, context, reminder};

pub struct ChatAccess {
    pub tools: ChatTools,
    pub management: u8,
    pub context: Option<context::Grant>,
}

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
        self.accept_with_access(
            agent,
            request,
            prompt,
            device,
            &ChatAccess {
                tools,
                management: agent_tools,
                context: None,
            },
        )
        .await
    }

    pub async fn accept_with_access(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        device: Option<&str>,
        access: &ChatAccess,
    ) -> Result<Job> {
        Self::validate_request(request)?;
        ensure!(reminder::chat(prompt), "Expected a chat message.");
        if let Some(grant) = access.context {
            ensure!(
                (1..=context::VERSION).contains(&grant.version)
                    && grant.capture_revision.is_none_or(|v| v > 0)
                    && grant
                        .capability_revision
                        .is_none_or(|v| v > 0 && grant.version >= context::CAPABILITIES),
                "Unsupported context grant."
            );
        }
        let tx = self.db.unchecked_transaction().await?;
        let result: Result<Job> = async {
            let (job, inserted) = Self::insert(&tx, agent, request, prompt, None, None).await?;
            if inserted {
                let roster = access.context.and_then(|grant| grant.roster_revision);
                let valid = match access.management {
                    0 | 1 => roster.is_none(),
                    delegation::VERSION => {
                        access
                            .context
                            .is_some_and(|g| g.version >= context::DELEGATION)
                            && roster.is_some_and(|revision| revision > 0)
                    }
                    _ => false,
                };
                ensure!(valid, "Unsupported agent grant.");
                tx.execute(
                    "INSERT INTO reminder_actions(job,device,tasks) VALUES(?1,?2,?3)",
                    (job.id, device, access.tools as i64),
                )
                .await?;
                if access.management > 0 {
                    tx.execute(
                        "INSERT INTO chat_grants(job,tools) VALUES(?1,?2)",
                        (job.id, i64::from(access.management)),
                    )
                    .await?;
                }
                if let Some(grant) = access.context {
                    tx.execute(
                        "INSERT INTO context_grants(job,version,capture) VALUES(?1,?2,?3)",
                        (job.id, i64::from(grant.version), grant.capture_revision),
                    )
                    .await?;
                    if let Some(revision) = grant.capability_revision {
                        tx.execute(
                            "INSERT INTO capability_grants(job,revision) VALUES(?1,?2)",
                            (job.id, revision),
                        )
                        .await?;
                    }
                }
                if let Some(revision) = roster {
                    tx.execute(
                        "INSERT INTO delegation_grants(job,revision) VALUES(?1,?2)",
                        (job.id, revision),
                    )
                    .await?;
                }
            }
            Ok(job)
        }
        .await;
        match result {
            Ok(job) => {
                tx.commit().await?;
                Ok(job)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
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

    /// Read only the grant bound to this executing owner turn, including its original sender.
    pub async fn context_origin(&self, id: i64) -> Result<(Option<String>, context::Grant)> {
        let row = self
            .db
            .query(
                "SELECT a.device,c.version,c.capture,g.revision,t.revision FROM context_grants c
            JOIN reminder_actions a ON a.job=c.job
            LEFT JOIN delegation_grants g ON g.job=c.job
            LEFT JOIN capability_grants t ON t.job=c.job
            JOIN jobs j ON j.id=c.job WHERE c.job=?1 AND j.status='running'",
                [id],
            )
            .await?
            .next()
            .await?
            .context("No active context permission for this message.")?;
        Ok((
            row.get(0)?,
            context::Grant {
                version: row.get::<i64>(1)?.try_into()?,
                capture_revision: row.get(2)?,
                roster_revision: row.get(3)?,
                capability_revision: row.get(4)?,
            },
        ))
    }
}

//! The receipt owns the schedule. A due message and its next deadline commit together.
use super::{Agent, Connection, Job, Ledger};
use crate::schedule;
use anyhow::{Context, Result, ensure};
use meeseeks_device::reminder;

mod chat;
mod tasks;
pub use tasks::Task;

const HELP: &str = "Try /remind in 10m Check the kettle\n\
    Or /remind weekdays 09:00 America/New_York Review notes\n\
    Use /remind list to see what’s scheduled.";
const PER_AGENT: i64 = 32;

#[derive(Debug, PartialEq, Eq)]
pub enum ReminderPoll {
    Delivered,
    Queued(Agent),
    WaitUntil(Option<i64>),
}

/// The on-disk levels preserve the permissions of messages accepted before an upgrade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum ChatTools {
    Reminders = 0,
    Tasks = 1,
    Scripts = 2,
}

impl ChatTools {
    fn from_level(value: i64) -> Self {
        match value {
            2 => Self::Scripts,
            1 => Self::Tasks,
            _ => Self::Reminders,
        }
    }
}

/// File names and hashes come from the owner’s directory, never from tool arguments.
pub type ScriptApprovals = std::collections::BTreeMap<String, String>;

struct Grant<'a> {
    job: i64,
    tools: ChatTools,
    scripts: &'a ScriptApprovals,
}

/// One schedule change per message. A lookup leaves the schedule unchanged.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum ReminderAction {
    List {},
    Create {
        when: String,
        message: String,
    },
    Script {
        when: String,
        script: String,
    },
    Task {
        when: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        only_if: Option<String>,
    },
    Update {
        id: i64,
        when: Option<String>,
        message: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        only_if: Option<String>,
    },
    Pause {
        id: i64,
    },
    Resume {
        id: i64,
    },
    Cancel {
        id: i64,
    },
}

impl ReminderAction {
    fn legacy(body: &str) -> Result<Self, &'static str> {
        if body == "list" {
            return Ok(Self::List {});
        }
        if let Some((action @ ("pause" | "resume" | "cancel"), rest)) = body.split_once(' ') {
            let id = rest.trim().parse().map_err(|_| reminder::MISSING)?;
            return Ok(match action {
                "pause" => Self::Pause { id },
                "resume" => Self::Resume { id },
                _ => Self::Cancel { id },
            });
        }
        let (when, message) = schedule::split(body).ok_or(reminder::INVALID)?;
        Ok(Self::Create {
            when: when.into(),
            message: message.into(),
        })
    }
}

// Invalid input gets a saved reply. Storage errors abort the whole receipt.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Confirm(String),
    Reject(&'static str),
}

impl Ledger {
    /// Call only for explicitly authorized commands. Retries return their first receipt
    /// even if the reminder has since been cancelled, delivered or restored.
    pub async fn accept_reminder(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        image: Option<&str>,
        now: i64,
    ) -> Result<Job> {
        Self::validate_request(request)?;
        if let Some(value) = image {
            meeseeks_device::image::validate(value)?;
        }
        let body = reminder::body(prompt).context("Expected /remind.")?;
        let tx = self.db.unchecked_transaction().await?;
        let (mut job, inserted) = Self::insert(&tx, agent, request, prompt, image, None).await?;
        if inserted {
            let result = if image.is_some() || body.chars().any(char::is_control) {
                Reply::Reject(reminder::INVALID)
            } else {
                match body {
                    "" | "help" => Reply::Confirm(HELP.to_owned()),
                    _ => match ReminderAction::legacy(body) {
                        Ok(action) => {
                            apply(
                                &tx,
                                job.agent.id(),
                                &action,
                                now,
                                &Grant {
                                    job: job.id,
                                    tools: ChatTools::Reminders,
                                    scripts: &ScriptApprovals::new(),
                                },
                            )
                            .await?
                        }
                        Err(reason) => Reply::Reject(reason),
                    },
                }
            };
            (job.status, job.output) = match result {
                Reply::Confirm(message) => ("complete".into(), message),
                Reply::Reject(detail) => ("failed".into(), detail.into()),
            };
            ensure!(
                tx.execute(
                    "UPDATE jobs SET status=?1,output=?2 WHERE id=?3 AND status='queued'",
                    (job.status.as_str(), job.output.as_str(), job.id)
                )
                .await?
                    == 1,
                "Missing reminder receipt."
            );
        }
        tx.commit().await?;
        Ok(job)
    }

    pub async fn reminder_counts(&self) -> Result<(i64, i64)> {
        let row = self.db.query(
            "SELECT count(*) FILTER (WHERE paused=0),count(*) FILTER (WHERE paused=1) FROM reminders",
            (),
        ).await?.next().await?.context("Missing reminder counts.")?;
        Ok((row.get(0)?, row.get(1)?))
    }

    /// Deliver at most one occurrence while holding the service lock. An overdue
    /// series produces one message and advances to the first future wall time.
    pub async fn poll_reminders(&mut self, now: i64) -> Result<ReminderPoll> {
        let tx = self.db.unchecked_transaction().await?;
        let row = tx
            .query(
                "SELECT r.job,r.due,r.rule,r.message,j.agent,t.authority,p.job IS NOT NULL
             FROM reminders r JOIN jobs j ON j.id=r.job
             LEFT JOIN scheduled_tasks t ON t.job=r.job
             LEFT JOIN scheduled_scripts p ON p.job=t.job
             LEFT JOIN jobs run ON run.id=t.run
             WHERE r.paused=0 AND (run.id IS NULL OR run.status NOT IN ('queued','running'))
             ORDER BY r.due,r.job LIMIT 1",
                (),
            )
            .await?
            .next()
            .await?;
        let Some(row) = row else {
            tx.commit().await?;
            return Ok(ReminderPoll::WaitUntil(None));
        };
        let due: i64 = row.get(1)?;
        if now < due {
            tx.commit().await?;
            return Ok(ReminderPoll::WaitUntil(Some(due)));
        }
        let id: i64 = row.get(0)?;
        let rule: Option<String> = row.get(2)?;
        let text: String = row.get(3)?;
        let agent: String = row.get(4)?;
        let authority: Option<i64> = row.get(5)?;
        let mut held = false;
        if let Some(rule) = rule {
            if let Some(next) = schedule::next(&rule, now) {
                tx.execute("UPDATE reminders SET due=?1 WHERE job=?2", (next, id))
                    .await?;
            } else {
                // The saved deadline still stands if we can no longer compute the next one.
                tx.execute("UPDATE reminders SET paused=1 WHERE job=?1", [id])
                    .await?;
                held = true;
            }
        } else if authority.is_none() {
            tx.execute("DELETE FROM reminders WHERE job=?1", [id])
                .await?;
        }
        if let Some(authority) = authority {
            let script = row.get::<i64>(6)? == 1;
            tasks::queue(&tx, &agent, id, authority, due, &text, script).await?;
            tx.commit().await?;
            return Ok(ReminderPoll::Queued(agent.parse()?));
        }
        let mut output = format!("Reminder · {text}");
        if held {
            output.push_str(&format!(
                "\nI paused reminder {id}. I couldn’t find its next time."
            ));
        }
        let request = format!("{}{id}:{due}", reminder::DELIVERY);
        tx.execute(
            "INSERT INTO jobs(request,agent,prompt,status,output) VALUES(?1,?2,?3,'complete',?4)
             ON CONFLICT(request) DO NOTHING",
            (request, agent, format!("Reminder {id}"), output),
        )
        .await?;
        tx.commit().await?;
        Ok(ReminderPoll::Delivered)
    }
}

async fn apply(
    db: &Connection,
    agent: &str,
    action: &ReminderAction,
    now: i64,
    grant: &Grant<'_>,
) -> Result<Reply> {
    use ReminderAction::*;
    let id = grant.job;
    match action {
        List {} => list(db, agent, grant).await.map(Reply::Confirm),
        Create { when, message } => {
            create(db, id, agent, when, message, now, Delivery::Message).await
        }
        Script { .. } if grant.tools != ChatTools::Scripts => Ok(Reply::Reject(
            "Use an updated app to schedule an approved script.",
        )),
        Script { when, script } => match grant.scripts.get(script) {
            None => Ok(Reply::Reject(
                "That script isn’t approved here. Check the list for this chat.",
            )),
            Some(digest) => {
                create(db, id, agent, when, script, now, Delivery::Script(digest)).await
            }
        },
        Task { .. } if grant.tools == ChatTools::Reminders => Ok(Reply::Reject(
            "Send a new message from an updated app to schedule work.",
        )),
        Task {
            when,
            message,
            only_if,
        } => {
            create(
                db,
                id,
                agent,
                when,
                message,
                now,
                Delivery::Turn(only_if.as_deref()),
            )
            .await
        }
        Update { id: target, .. }
        | Pause { id: target }
        | Resume { id: target }
        | Cancel { id: target } => edit(db, agent, action, *target, now, grant).await,
    }
}

enum Delivery<'a> {
    Message,
    Turn(Option<&'a str>),
    Script(&'a str),
}

async fn create(
    db: &Connection,
    id: i64,
    agent: &str,
    when: &str,
    message: &str,
    now: i64,
    delivery: Delivery<'_>,
) -> Result<Reply> {
    if let Delivery::Turn(Some(condition)) = delivery
        && !schedule::valid_text(condition)
    {
        return Ok(Reply::Reject(reminder::INVALID));
    }
    let spec = match schedule::resolve(when, message, now) {
        Ok(spec) => spec,
        Err(reason) => return Ok(Reply::Reject(reason)),
    };
    let count = db
        .query(
            "SELECT count(*) FROM reminders r JOIN jobs j ON j.id=r.job WHERE j.agent=?1",
            [agent],
        )
        .await?
        .next()
        .await?
        .context("Missing reminder count.")?
        .get::<i64>(0)?;
    if count >= PER_AGENT {
        return Ok(Reply::Reject(reminder::LIMIT));
    }
    db.execute(
        "INSERT INTO reminders(job,due,rule,message) VALUES(?1,?2,?3,?4)",
        (id, spec.due, spec.repeat, spec.text),
    )
    .await?;
    if !matches!(delivery, Delivery::Message) {
        db.execute(
            "INSERT INTO scheduled_tasks(job,authority) VALUES(?1,?1)",
            [id],
        )
        .await?;
    }
    let kind = match delivery {
        Delivery::Message => "Reminder",
        Delivery::Script(digest) => {
            db.execute(
                "INSERT INTO scheduled_scripts(job,digest) VALUES(?1,?2)",
                (id, digest),
            )
            .await?;
            "Script"
        }
        Delivery::Turn(condition) => {
            if let Some(condition) = condition {
                tasks::set_condition(db, id, condition).await?;
            }
            "Task"
        }
    };
    Ok(Reply::Confirm(format!(
        "{kind} {id} set · {}",
        schedule::display(spec.due, spec.repeat)
    )))
}

async fn list(db: &Connection, agent: &str, grant: &Grant<'_>) -> Result<String> {
    let tools = grant.tools;
    let mut rows = db
        .query(
            "SELECT r.job,r.due,r.rule,r.message,r.paused,t.job IS NOT NULL,c.only_if,p.digest
             FROM reminders r JOIN jobs j ON j.id=r.job LEFT JOIN scheduled_tasks t ON t.job=r.job
             LEFT JOIN task_conditions c ON c.job=r.job
             LEFT JOIN scheduled_scripts p ON p.job=r.job
             WHERE j.agent=?1 AND (?2>=1 OR t.job IS NULL) AND (?2=2 OR p.job IS NULL)
             ORDER BY r.paused,r.due,r.job",
            (agent, tools as i64),
        )
        .await?;
    let mut lines = Vec::new();
    while let Some(row) = rows.next().await? {
        let id: i64 = row.get(0)?;
        let due = schedule::display(row.get(1)?, row.get::<Option<String>>(2)?.as_deref());
        let text: String = row.get(3)?;
        let state = if row.get::<i64>(4)? == 1 {
            "Paused · "
        } else {
            ""
        };
        let kind = if let Some(digest) = row.get::<Option<String>>(7)? {
            if grant.scripts.get(&text) == Some(&digest) {
                "Script · "
            } else {
                "Script unavailable · "
            }
        } else if row.get::<i64>(5)? == 1 {
            "Task · "
        } else {
            ""
        };
        let mut line = format!("{id} · {kind}{state}{due} · {text}");
        if let Some(condition) = row.get::<Option<String>>(6)? {
            line.push_str(&format!(" · Only notify if {condition}"));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(
            if tools != ChatTools::Reminders {
                "No schedules in this chat."
            } else {
                "No reminders in this chat."
            }
            .to_owned(),
        );
    }
    if tools == ChatTools::Scripts && !grant.scripts.is_empty() {
        let names = grant
            .scripts
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("Approved scripts here · {names}"));
    }
    Ok(lines.join("\n\n"))
}

async fn edit(
    db: &Connection,
    agent: &str,
    action: &ReminderAction,
    id: i64,
    now: i64,
    grant: &Grant<'_>,
) -> Result<Reply> {
    use ReminderAction::*;
    let row = db
        .query(
            "SELECT r.due,r.rule,r.paused,r.message,t.job IS NOT NULL,p.digest
             FROM reminders r JOIN jobs j ON j.id=r.job LEFT JOIN scheduled_tasks t ON t.job=r.job
             LEFT JOIN scheduled_scripts p ON p.job=r.job
             WHERE r.job=?1 AND j.agent=?2 AND (?3>=1 OR t.job IS NULL) AND (?3=2 OR p.job IS NULL)",
            (id, agent, grant.tools as i64),
        )
        .await?
        .next()
        .await?;
    let Some(row) = row else {
        return Ok(Reply::Reject(reminder::MISSING));
    };
    let paused = row.get::<i64>(2)? == 1;
    let task = row.get::<i64>(4)? == 1;
    let digest = row.get::<Option<String>>(5)?;
    let script = digest.is_some();
    let (kind, label) = if script {
        ("script", "Script")
    } else if task {
        ("task", "Task")
    } else {
        ("reminder", "Reminder")
    };
    let receipt = match action {
        Update {
            when,
            message,
            only_if,
            ..
        } => {
            if script && (message.is_some() || only_if.is_some()) {
                return Ok(Reply::Reject(
                    "You can change when a script runs. Schedule a new script to change what it does.",
                ));
            }
            if let Some(condition) = only_if
                && (!task || (!condition.is_empty() && !schedule::valid_text(condition)))
            {
                return Ok(Reply::Reject(reminder::INVALID));
            }
            let text = match message {
                Some(text) => text.as_str(),
                None => &row.get::<String>(3)?,
            };
            let (due, rule) = if let Some(when) = when {
                let spec = match schedule::resolve(when, text, now) {
                    Ok(spec) => spec,
                    Err(reason) => return Ok(Reply::Reject(reason)),
                };
                (spec.due, spec.repeat.map(String::from))
            } else if (message.is_some() || only_if.is_some()) && schedule::valid_text(text) {
                (row.get(0)?, row.get(1)?)
            } else {
                return Ok(Reply::Reject(reminder::INVALID));
            };
            db.execute(
                "UPDATE reminders SET due=?1,rule=?2,message=?3 WHERE job=?4",
                (due, rule.as_deref(), text, id),
            )
            .await?;
            if let Some(condition) = only_if {
                tasks::set_condition(db, id, condition).await?;
            }
            let state = if paused { " (still paused)" } else { "" };
            format!(
                "Updated {kind} {id}{state} · {}",
                schedule::display(due, rule.as_deref())
            )
        }
        Cancel { .. } => {
            db.execute("DELETE FROM reminders WHERE job=?1", [id])
                .await?;
            format!("Cancelled {kind} {id}.")
        }
        Pause { .. } => {
            db.execute("UPDATE reminders SET paused=1 WHERE job=?1", [id])
                .await?;
            format!("Paused {kind} {id}.")
        }
        List {} | Create { .. } | Task { .. } | Script { .. } => unreachable!(),
        Resume { .. } => {
            if let Some(digest) = digest
                && grant.scripts.get(&row.get::<String>(3)?) != Some(&digest)
            {
                return Ok(Reply::Reject(
                    "The approved script is missing or changed. Restore the original file or schedule a new one.",
                ));
            }
            let rule: Option<String> = row.get(1)?;
            let mut due: i64 = row.get(0)?;
            if paused {
                // Preserve future deadlines, including after a clock rollback.
                if due <= now {
                    let Some(rule) = &rule else {
                        return Ok(Reply::Reject(reminder::PAST));
                    };
                    let Some(next) = schedule::next(rule, now) else {
                        return Ok(Reply::Reject(reminder::INVALID));
                    };
                    due = next;
                }
                db.execute(
                    "UPDATE reminders SET paused=0,due=?1 WHERE job=?2",
                    (due, id),
                )
                .await?;
            }
            format!(
                "{label} {id} is on · {}",
                schedule::display(due, rule.as_deref())
            )
        }
    };
    if task {
        match action {
            Update {
                when: None,
                message: Some(text),
                ..
            } => tasks::revise(db, id, text).await?,
            Update { when: None, .. } | Resume { .. } => {}
            _ => tasks::withdraw(db, id).await?,
        }
        if matches!(action, Update { .. }) || (paused && matches!(action, Resume { .. })) {
            db.execute(
                "UPDATE scheduled_tasks SET authority=?1 WHERE job=?2",
                (grant.job, id),
            )
            .await?;
        }
    }
    Ok(Reply::Confirm(receipt))
}

//! The receipt owns the schedule. A due message and its next deadline commit together.
use super::{Agent, Connection, Job, Ledger};
use crate::schedule;
use anyhow::{Context, Result, ensure};
use meeseeks_device::reminder;

const HELP: &str = "Try /remind in 10m Check the kettle\n\
    Or /remind weekdays 09:00 America/New_York Review notes\n\
    Use /remind list to see what’s scheduled.";
const PER_AGENT: i64 = 32;

#[derive(Debug, PartialEq, Eq)]
pub enum ReminderPoll {
    Delivered,
    WaitUntil(Option<i64>),
}

// Invalid input gets a saved reply. Storage errors abort the whole receipt.
enum Reply {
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
                apply(&tx, &job, body, now).await?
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
        let row = tx.query(
            "SELECT r.job,r.due,r.rule,r.message,j.agent FROM reminders r JOIN jobs j ON j.id=r.job
             WHERE r.paused=0 ORDER BY r.due,r.job LIMIT 1", ()
        ).await?.next().await?;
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
        let mut output = format!("Reminder · {text}");
        if let Some(rule) = rule {
            if let Some(next) = schedule::next(&rule, now) {
                tx.execute("UPDATE reminders SET due=?1 WHERE job=?2", (next, id))
                    .await?;
            } else {
                // The time zone database can change between service starts.
                tx.execute("UPDATE reminders SET paused=1 WHERE job=?1", [id])
                    .await?;
                output.push_str(&format!(
                    "\nI paused reminder {id}. Check its time zone before resuming."
                ));
            }
        } else {
            tx.execute("DELETE FROM reminders WHERE job=?1", [id])
                .await?;
        }
        let request = format!("{}{id}:{due}", reminder::DELIVERY);
        tx.execute(
            "INSERT INTO jobs(request,agent,prompt,status,output) VALUES(?1,?2,?3,'complete',?4)",
            (request, agent, format!("Reminder {id}"), output),
        )
        .await?;
        tx.commit().await?;
        Ok(ReminderPoll::Delivered)
    }
}

async fn apply(db: &Connection, job: &Job, body: &str, now: i64) -> Result<Reply> {
    let agent = job.agent.id();
    match body {
        "" | "help" => return Ok(Reply::Confirm(HELP.to_owned())),
        "list" => return list(db, agent).await.map(Reply::Confirm),
        _ => {}
    }
    if let Some((action @ ("pause" | "resume" | "cancel"), number)) = body.split_once(' ') {
        return edit(db, agent, action, number, now).await;
    }
    let spec = match schedule::parse(body, now) {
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
        (job.id, spec.due, spec.repeat, spec.text),
    )
    .await?;
    Ok(Reply::Confirm(format!(
        "Reminder {} set · {}",
        job.id,
        schedule::display(spec.due, spec.repeat)
    )))
}

async fn list(db: &Connection, agent: &str) -> Result<String> {
    let mut rows = db
        .query(
            "SELECT r.job,r.due,r.rule,r.message,r.paused FROM reminders r
             JOIN jobs j ON j.id=r.job WHERE j.agent=?1 ORDER BY r.paused,r.due,r.job",
            [agent],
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
        lines.push(format!("{id} · {state}{due} · {text}"));
    }
    Ok(if lines.is_empty() {
        "No reminders in this chat.".to_owned()
    } else {
        lines.join("\n\n")
    })
}

async fn edit(db: &Connection, agent: &str, action: &str, number: &str, now: i64) -> Result<Reply> {
    let Ok(id) = number.trim().parse::<i64>() else {
        return Ok(Reply::Reject(reminder::MISSING));
    };
    let row = db
        .query(
            "SELECT due,rule,paused FROM reminders r JOIN jobs j ON j.id=r.job
         WHERE r.job=?1 AND j.agent=?2",
            (id, agent),
        )
        .await?
        .next()
        .await?;
    let Some(row) = row else {
        return Ok(Reply::Reject(reminder::MISSING));
    };
    Ok(Reply::Confirm(match action {
        "cancel" => {
            db.execute("DELETE FROM reminders WHERE job=?1", [id])
                .await?;
            format!("Cancelled reminder {id}.")
        }
        "pause" => {
            db.execute("UPDATE reminders SET paused=1 WHERE job=?1", [id])
                .await?;
            format!("Paused reminder {id}.")
        }
        _ => {
            let rule: Option<String> = row.get(1)?;
            let mut due: i64 = row.get(0)?;
            if row.get::<i64>(2)? == 1 {
                if let Some(rule) = &rule {
                    // A clock rollback must not put a delivered occurrence back on the calendar.
                    let Some(next) = schedule::next(rule, now.max(due.saturating_sub(1))) else {
                        return Ok(Reply::Reject(reminder::INVALID));
                    };
                    due = next;
                } else if due <= now {
                    return Ok(Reply::Reject(reminder::PAST));
                }
                db.execute(
                    "UPDATE reminders SET paused=0,due=?1 WHERE job=?2",
                    (due, id),
                )
                .await?;
            }
            format!(
                "Reminder {id} is on · {}",
                schedule::display(due, rule.as_deref())
            )
        }
    }))
}

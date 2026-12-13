//! A scheduled occurrence is an ordinary job in its owner's queue. Only the
//! original chat request can authorize a run. The run gets no scheduling tools.
use super::{Connection, Ledger, Result};
use anyhow::Context;

pub struct Task {
    pub schedule: i64,
    pub device: Option<String>,
    pub held: bool,
}

impl Ledger {
    pub async fn task(&self, run: i64) -> Result<Task> {
        let row = self
            .db
            .query(
                "SELECT t.job, a.device, r.paused FROM scheduled_tasks t
             JOIN reminders r ON t.job=r.job
             JOIN reminder_actions a ON a.job=t.authority AND a.tasks=1
             JOIN jobs source ON source.id=a.job
             JOIN jobs current ON current.id=t.run AND current.agent=source.agent
             WHERE t.run=?1 AND current.status='running'",
                [run],
            )
            .await?
            .next()
            .await?
            .context("Missing scheduled task permission.")?;
        Ok(Task {
            schedule: row.get(0)?,
            device: row.get(1)?,
            held: row.get::<i64>(2)? == 1,
        })
    }
}

fn prompt(schedule: i64, text: &str) -> String {
    format!("Scheduled task {schedule}. Do this now. Do not change any schedules.\n{text}")
}

// Explicit edits have a new authority. A poll retry has the same authority and deadline.
pub(super) async fn queue(
    db: &Connection,
    agent: &str,
    schedule: i64,
    authority: i64,
    due: i64,
    text: &str,
) -> Result<()> {
    let request = format!("{}{schedule}:{authority}:{due}", super::reminder::TASK);
    db.execute(
        "INSERT INTO jobs(request,agent,prompt,status) VALUES(?1,?2,?3,'queued')
         ON CONFLICT(request) DO NOTHING",
        (request.as_str(), agent, prompt(schedule, text)),
    )
    .await?;
    db.execute(
        "UPDATE scheduled_tasks SET run=(SELECT id FROM jobs WHERE request=?1) WHERE job=?2",
        (request, schedule),
    )
    .await?;
    Ok(())
}

// Keep the same place in the queue when only the instructions change.
pub(super) async fn revise(db: &Connection, schedule: i64, text: &str) -> Result<()> {
    db.execute(
        "UPDATE jobs SET prompt=?1 WHERE id=(SELECT run FROM scheduled_tasks WHERE job=?2)
                AND status='queued'",
        (prompt(schedule, text), schedule),
    )
    .await?;
    Ok(())
}

// Detach first so the terminal job trigger leaves a paused or moved task intact.
pub(super) async fn withdraw(db: &Connection, schedule: i64) -> Result<()> {
    let row = db
        .query(
            "SELECT t.run FROM scheduled_tasks t JOIN jobs j ON j.id=t.run
         WHERE t.job=?1 AND j.status='queued'",
            [schedule],
        )
        .await?
        .next()
        .await?;
    if let Some(row) = row {
        let run: i64 = row.get(0)?;
        db.execute(
            "UPDATE scheduled_tasks SET run=NULL WHERE job=?1",
            [schedule],
        )
        .await?;
        db.execute("UPDATE jobs SET status='failed', output='The schedule changed before this task started.' WHERE id=?1",[run]).await?;
    }
    Ok(())
}

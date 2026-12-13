//! A scheduled occurrence is an ordinary job in its owner's queue. Only the
//! original chat request can authorize a run. The run gets no scheduling tools.
use super::{Connection, Ledger, Result};
use anyhow::ensure;

pub struct Script {
    pub name: String,
    pub digest: String,
}

pub struct Task {
    pub schedule: i64,
    pub device: Option<String>,
    pub held: bool,
    pub only_if: Option<String>,
    pub script: Option<Script>,
}

impl Ledger {
    pub async fn task(&self, run: i64) -> Result<Option<Task>> {
        let Some(row) = self
            .db
            .query(
                "SELECT t.job,a.device,r.paused,c.only_if,r.message,p.digest FROM scheduled_tasks t
             LEFT JOIN scheduled_scripts p ON p.job=t.job
             LEFT JOIN task_conditions c ON c.job=t.job
             JOIN reminders r ON t.job=r.job
             JOIN reminder_actions a ON a.job=t.authority AND a.tasks IN (1,2)
             JOIN jobs source ON source.id=a.job
             JOIN jobs current ON current.id=t.run AND current.agent=source.agent
             WHERE t.run=?1 AND current.status='running'
             AND (p.job IS NULL OR a.tasks=2)
             AND (p.job IS NOT NULL) = (current.request GLOB 'reminder:task:script:*')",
                [run],
            )
            .await?
            .next()
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(Task {
            schedule: row.get(0)?,
            device: row.get(1)?,
            held: row.get::<i64>(2)? == 1,
            only_if: row.get(3)?,
            script: match row.get::<Option<String>>(5)? {
                Some(digest) => Some(Script {
                    name: row.get(4)?,
                    digest,
                }),
                None => None,
            },
        }))
    }

    /// A conditional check can complete without producing a message. The job
    /// remains auditable and its terminal event still advances every cursor.
    pub async fn finish_task(
        &mut self,
        run: i64,
        task: &Task,
        status: &str,
        mut output: String,
    ) -> Result<()> {
        if status == "complete" {
            let quiet = if task.script.is_some() {
                output.trim().is_empty()
            } else {
                task.only_if.is_some() && output.trim() == "NO_UPDATE"
            };
            if quiet && !task.held {
                let tx = self.db.unchecked_transaction().await?;
                quiet_result(&tx, run, "No update.").await?;
                tx.commit().await?;
                return Ok(());
            }
            if task.held {
                if quiet {
                    output.clear();
                }
                output.push_str(&format!(
                    "\nI paused task {}. I couldn’t find its next time.",
                    task.schedule
                ));
            }
        }
        self.finish(run, status, &output).await
    }
}

pub(super) async fn set_condition(db: &Connection, id: i64, condition: &str) -> Result<()> {
    if condition.is_empty() {
        db.execute("DELETE FROM task_conditions WHERE job=?1", [id])
            .await?;
    } else {
        db.execute(
            "INSERT INTO task_conditions(job,only_if) VALUES(?1,?2)
            ON CONFLICT(job) DO UPDATE SET only_if=excluded.only_if",
            (id, condition),
        )
        .await?;
    }
    Ok(())
}

async fn quiet_result(db: &Connection, run: i64, note: &str) -> Result<()> {
    db.execute("INSERT INTO quiet_runs(run) VALUES(?1)", [run])
        .await?;
    let changed = db
        .execute(
            "UPDATE jobs SET status='complete',output=?1 WHERE id=?2
         AND request GLOB 'reminder:task:*' AND status IN ('queued','running')",
            (note, run),
        )
        .await?;
    ensure!(changed == 1, "Expected an unfinished scheduled task.");
    Ok(())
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
    script: bool,
) -> Result<()> {
    let (prefix, description) = if script {
        ("script:", format!("Approved script {text}"))
    } else {
        ("", prompt(schedule, text))
    };
    let request = format!(
        "{}{prefix}{schedule}:{authority}:{due}",
        super::reminder::TASK
    );
    db.execute(
        "INSERT INTO jobs(request,agent,prompt,status) VALUES(?1,?2,?3,'queued')
         ON CONFLICT(request) DO NOTHING",
        (request.as_str(), agent, description),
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
        quiet_result(db, run, "Withdrawn before the task started.").await?;
    }
    Ok(())
}

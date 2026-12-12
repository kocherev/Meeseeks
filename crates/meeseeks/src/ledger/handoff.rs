//! One durable Chad request depends on one Sales job. Only Core writes the link.
use super::{Job, Ledger};
use crate::qualification::{Batch, Report, Work};
use anyhow::{Context, Result, ensure};
use meeseeks_device::{Agent, batch};
use serde_json::{Value, json};

pub enum Assignment {
    Chat,
    Structured(Work),
    NeedsReview,
}

pub(super) struct Run {
    chad: i64,
    sales: i64,
    batch: String,
    assessment: Option<String>,
}

impl Run {
    fn work(&self, id: i64) -> Result<Work> {
        let batch = Batch::parse(&self.batch)?;
        if id == self.sales {
            Ok(batch.sales_work())
        } else {
            batch.review_work(
                self.assessment
                    .as_deref()
                    .context("Missing Sales result.")?,
            )
        }
    }

    fn validate(&self, id: i64, output: &str) -> Result<Report> {
        let batch = Batch::parse(&self.batch)?;
        if id == self.sales {
            batch.sales_report(output)
        } else {
            batch.final_report(
                self.assessment
                    .as_deref()
                    .context("Missing Sales result.")?,
                output,
            )
        }
    }
}

impl Ledger {
    pub(super) async fn accept_batch(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        image: Option<&str>,
        body: &str,
    ) -> Result<Job> {
        let batch = match (agent, image) {
            (Agent::Chad, None) => Batch::parse(body)
                .map_err(|e| batch::correction(&e.to_string()).unwrap_or(batch::INVALID)),
            (Agent::Chad, Some(_)) => Err(batch::IMAGE),
            _ => Err(batch::WRONG_AGENT),
        };
        let tx = self.db.unchecked_transaction().await?;
        let (job, inserted) = Self::insert(
            &tx,
            agent,
            request,
            prompt,
            image,
            batch.as_ref().err().copied(),
        )
        .await?;
        if inserted && let Ok(batch) = batch {
            let (sales, new) = Self::insert(
                &tx,
                Agent::Sales,
                &format!("{}{}", batch::SALES_REQUEST, job.id),
                &format!("Check the lead list for Chad. Run #{}.", job.id),
                None,
                None,
            )
            .await?;
            ensure!(new, "The Sales request already exists.");
            tx.execute(
                "INSERT INTO qualifications(chad,sales,batch) VALUES (?1,?2,?3)",
                (job.id, sales.id, serde_json::to_string(&batch)?),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(job)
    }

    pub(super) async fn run_for(&self, id: i64) -> Result<Option<Run>> {
        let mut rows = self
            .db
            .query(
                "SELECT q.chad,q.sales,q.batch, CASE WHEN s.status='complete' THEN q.assessment END
             FROM qualifications q JOIN jobs s ON s.id=q.sales WHERE q.chad=?1 OR q.sales=?1",
                [id],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        Ok(Some(Run {
            chad: row.get(0)?,
            sales: row.get(1)?,
            batch: row.get(2)?,
            assessment: row.get(3)?,
        }))
    }

    pub async fn assignment(&self, job: &Job) -> Result<Assignment> {
        if !job.request.starts_with(batch::SALES_REQUEST) && batch::body(&job.prompt).is_none() {
            return Ok(Assignment::Chat);
        }
        // An unknown or interrupted run must never fall through to ordinary conversation.
        Ok(
            match self
                .run_for(job.id)
                .await?
                .and_then(|run| run.work(job.id).ok())
            {
                Some(work) => Assignment::Structured(work),
                None => Assignment::NeedsReview,
            },
        )
    }

    pub(super) async fn finish_stage(
        &mut self,
        run: Run,
        id: i64,
        status: &str,
        raw: &str,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction().await?;
        let (status, answer) = if status == "complete" {
            let report = run.validate(id, raw).ok();
            if id == run.sales {
                tx.execute(
                    "UPDATE qualifications SET assessment=?1 WHERE sales=?2",
                    (raw, id),
                )
                .await?;
            } else {
                let result = report.as_ref().map(serde_json::to_string).transpose()?;
                tx.execute(
                    "UPDATE qualifications SET review=?1,report=?2 WHERE chad=?3",
                    (raw, result, id),
                )
                .await?;
            }
            match report {
                Some(report) => ("complete", format!("{}\n", report.summary)),
                None => ("attention", batch::UNCERTAIN.to_owned()),
            }
        } else {
            (status, raw.to_owned())
        };
        Self::finish_one(&tx, id, status, &answer).await?;
        tx.commit().await?;
        Ok(())
    }

    /// A user stop applies to both jobs if the selected one still has work.
    pub async fn stop_run(&mut self, id: i64) -> Result<Option<[i64; 2]>> {
        let Some(run) = self.run_for(id).await? else {
            return Ok(None);
        };
        let Some(target) = self.get(id).await? else {
            return Ok(None);
        };
        if !matches!(target.status.as_str(), "queued" | "running") {
            return Ok(None);
        }
        self.db.execute(
            "UPDATE jobs SET status='failed',output='Stopped by you.' WHERE id IN (?1,?2) AND status='queued'",
            (run.chad,run.sales),
        ).await?;
        Ok(Some([run.chad, run.sales]))
    }

    /// Owner export. Devices see the two human summaries, never partial JSON.
    pub async fn report(&self, id: i64) -> Result<Value> {
        let row = self
            .db
            .query(
                "SELECT q.chad,q.sales,q.batch,c.status,s.status,q.assessment,q.review,q.report
             FROM qualifications q JOIN jobs c ON c.id=q.chad JOIN jobs s ON s.id=q.sales
             WHERE q.chad=?1 OR q.sales=?1",
                [id],
            )
            .await?
            .next()
            .await?
            .context("No lead batch for that job.")?;
        let result = row
            .get::<Option<String>>(7)?
            .as_deref()
            .map(serde_json::from_str::<Value>)
            .transpose()?;
        Ok(json!({
            "id":row.get::<i64>(0)?, "sales_id":row.get::<i64>(1)?,
            "batch":serde_json::from_str::<Value>(&row.get::<String>(2)?)?,
            "status":row.get::<String>(3)?, "sales_status":row.get::<String>(4)?,
            "sales_output":row.get::<Option<String>>(5)?, "review_output":row.get::<Option<String>>(6)?,
            "result":result
        }))
    }
}

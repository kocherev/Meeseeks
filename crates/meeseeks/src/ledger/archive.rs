//! Only the owner can read reports saved by the retired pilot.
use super::Ledger;
use anyhow::{Context, Result, ensure};
use meeseeks_device::batch;
use serde_json::{Value, json};

impl Ledger {
    async fn has_reviews(&self) -> Result<bool> {
        Ok(self
            .db
            .query(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='qualifications'",
                (),
            )
            .await?
            .next()
            .await?
            .is_some())
    }

    pub(super) async fn hold_reviews(&mut self) -> Result<()> {
        if self.has_reviews().await? {
            self.db.execute(
                "UPDATE jobs SET status='attention',output=?1
                 WHERE status IN ('queued','running') AND
                     (id IN (SELECT chad FROM qualifications) OR id IN (SELECT sales FROM qualifications))",
                [batch::RETIRED],
            ).await?;
        }
        // The queue can also contain commands from builds that did not save a link.
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt FROM jobs WHERE status IN ('queued','running')",
                (),
            )
            .await?;
        let mut held = Vec::new();
        while let Some(row) = rows.next().await? {
            if row.get::<String>(1)?.starts_with(batch::SALES_REQUEST)
                || batch::retired(&row.get::<String>(2)?)
            {
                held.push(row.get::<i64>(0)?);
            }
        }
        drop(rows);
        for id in held {
            self.db.execute(
                "UPDATE jobs SET status='attention',output=?1 WHERE id=?2 AND status IN ('queued','running')",
                (batch::RETIRED,id)
            ).await?;
        }
        Ok(())
    }

    /// Owner export. Devices see the two human summaries, never partial JSON.
    pub async fn report(&self, id: i64) -> Result<Value> {
        ensure!(
            self.has_reviews().await?,
            "No archived report for that job."
        );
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

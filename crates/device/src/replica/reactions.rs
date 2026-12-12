//! Pending edits remain visible until their ordered server revisions arrive.
use super::Device;
use crate::{
    reactions::{Edit, Revision, Side},
    session::Message,
};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

impl Device {
    pub(crate) async fn queue_reaction(&self, edit: &Edit) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO reactions(operation,request,side,edit) VALUES(?1,?2,?3,?4)",
                (
                    edit.operation.as_str(),
                    edit.request.as_str(),
                    edit.side == Side::Chad,
                    serde_json::to_string(edit)?,
                ),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn pending_reaction(&self) -> Result<Option<Edit>> {
        let mut rows = self
            .db
            .query(
                "SELECT edit FROM reactions WHERE sent=0 ORDER BY id LIMIT 1",
                (),
            )
            .await?;
        rows.next()
            .await?
            .map(|row| Ok(serde_json::from_str(&row.get::<String>(0)?)?))
            .transpose()
    }

    pub(crate) async fn confirm_reaction(&self, edit: &Edit) -> Result<()> {
        ensure!(
            self.db
                .execute(
                    "UPDATE reactions SET sent=1 WHERE operation=?1 AND edit=?2",
                    (edit.operation.as_str(), serde_json::to_string(edit)?)
                )
                .await?
                == 1,
            "Unknown reaction receipt."
        );
        Ok(())
    }

    pub(crate) async fn reaction_cursor(&self) -> Result<i64> {
        Ok(self
            .db
            .query("SELECT COALESCE(MAX(seq),0) FROM reactions", ())
            .await?
            .next()
            .await?
            .context("Missing reaction cursor.")?
            .get(0)?)
    }

    pub(crate) async fn apply_reactions(&self, revisions: Vec<Revision>) -> Result<i64> {
        let mut cursor = self.reaction_cursor().await?;
        if revisions.is_empty() {
            return Ok(cursor);
        }
        let tx = self.db.unchecked_transaction().await?;
        for Revision { seq, edit } in revisions {
            ensure!(seq > 0, "Invalid reaction revision.");
            if seq <= cursor {
                continue;
            }
            ensure!(
                cursor.checked_add(1) == Some(seq),
                "Missing reaction revision."
            );
            let side = edit.side == Side::Chad;
            // The replacement and cursor advance commit together. Later local edits stay on top.
            tx.execute(
                "DELETE FROM reactions WHERE request=?1 AND side=?2 AND seq IS NOT NULL",
                (edit.request.as_str(), side),
            )
            .await?;
            ensure!(tx.execute(
                "INSERT INTO reactions(operation,request,side,edit,seq,sent) VALUES(?1,?2,?3,?4,?5,1)
                 ON CONFLICT(operation) DO UPDATE SET seq=excluded.seq,sent=1
                 WHERE reactions.edit=excluded.edit AND reactions.seq IS NULL",
                (edit.operation.as_str(), edit.request.as_str(), side, serde_json::to_string(&edit)?, seq)
            ).await? == 1, "Conflicting reaction revision.");
            cursor = seq;
        }
        tx.commit().await?;
        Ok(cursor)
    }

    pub(crate) async fn load_reactions(&self, jobs: &mut [Message]) -> Result<()> {
        if jobs.is_empty() {
            return Ok(());
        }
        let mut displayed: HashMap<_, _> = jobs
            .iter_mut()
            .map(|job| (job.request.as_str(), &mut job.reactions))
            .collect();
        let ids = serde_json::to_string(&displayed.keys().collect::<Vec<_>>())?;
        let mut rows = self
            .db
            .query(
                "SELECT edit FROM reactions WHERE request IN (SELECT value FROM json_each(?1))
             ORDER BY seq IS NULL,id",
                [ids],
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let edit: Edit = serde_json::from_str(&row.get::<String>(0)?)?;
            if let Some(reactions) = displayed.get_mut(edit.request.as_str()) {
                reactions.apply(&edit);
            }
        }
        Ok(())
    }
}

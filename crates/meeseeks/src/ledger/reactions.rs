use super::Ledger;
use anyhow::{Result, ensure};
use meeseeks_device::{
    PAGE,
    reactions::{Edit, Revision, Side},
};
use uuid::Uuid;

impl Ledger {
    /// Retain the original command so an old retry can never replace a newer selection.
    pub async fn react(&self, edit: &Edit) -> Result<bool> {
        ensure!(
            Uuid::parse_str(&edit.operation)?.to_string() == edit.operation,
            "Invalid reaction operation."
        );
        let body = serde_json::to_string(edit)?;
        ensure!(body.len() <= 384, "Reaction is too large.");
        let inserted = self
            .db
            .execute(
                "INSERT INTO reactions(operation,edit)
             SELECT ?1,?2 FROM jobs WHERE request=?3 AND
                 (?4 OR (status IN ('complete','failed','attention') AND trim(output)<>''))
             ON CONFLICT(operation) DO NOTHING",
                (
                    edit.operation.as_str(),
                    body.as_str(),
                    edit.request.as_str(),
                    edit.side == Side::User,
                ),
            )
            .await?;
        if inserted == 1 {
            return Ok(true);
        }
        let mut previous = self
            .db
            .query(
                "SELECT 1 FROM reactions WHERE operation=?1 AND edit=?2",
                (edit.operation.as_str(), body),
            )
            .await?;
        ensure!(
            previous.next().await?.is_some(),
            "Missing message or conflicting reaction."
        );
        Ok(false)
    }

    pub async fn reactions(&self, after: i64) -> Result<Vec<Revision>> {
        ensure!(after >= 0, "Invalid reaction cursor.");
        let mut rows = self
            .db
            .query(
                "SELECT seq,edit FROM reactions WHERE seq>=?1 ORDER BY seq LIMIT ?2",
                (after, PAGE + i64::from(after > 0)),
            )
            .await?;
        if after > 0 {
            ensure!(
                rows.next()
                    .await?
                    .is_some_and(|row| row.get::<i64>(0).ok() == Some(after)),
                "Reaction history changed. Recover the device before resuming."
            );
        }
        let mut edits = Vec::new();
        while let Some(row) = rows.next().await? {
            edits.push(Revision {
                seq: row.get(0)?,
                edit: serde_json::from_str(&row.get::<String>(1)?)?,
            });
        }
        Ok(edits)
    }
}

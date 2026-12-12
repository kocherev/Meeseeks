use anyhow::{Result, ensure};
use turso::Connection;

pub(super) struct Invitations(Connection);
pub(super) const LIFETIME: i64 = 300;

impl Invitations {
    pub async fn open(db: Connection) -> Result<Self> {
        // Activation and consumption must commit together, even on a lost reply.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS invitations (
                digest TEXT PRIMARY KEY NOT NULL, issued INTEGER NOT NULL, redeemed TEXT
             );
             CREATE TRIGGER IF NOT EXISTS activate_device AFTER UPDATE OF redeemed ON invitations
             WHEN OLD.redeemed IS NULL AND NEW.redeemed IS NOT NULL BEGIN
                 INSERT INTO devices(id) VALUES(NEW.redeemed);
             END;",
        )
        .await?;
        Ok(Self(db))
    }

    pub async fn issue(&self, digest: &str, now: i64) -> Result<()> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid invitation."
        );
        self.0
            .execute(
                "DELETE FROM invitations WHERE issued<=?1 OR issued>?2",
                (now - LIFETIME, now),
            )
            .await?;
        self.0
            .execute(
                "INSERT INTO invitations(digest,issued) VALUES(?1,?2)",
                (digest, now),
            )
            .await?;
        Ok(())
    }

    pub async fn redeem(&self, digest: &str, id: &str, now: i64) -> Result<bool> {
        Ok(self
            .0
            .execute(
                "UPDATE invitations SET redeemed=?1
             WHERE digest=?2 AND redeemed IS NULL AND issued<=?3 AND issued>?4
             AND NOT EXISTS(SELECT 1 FROM devices WHERE id=?1)",
                (id, digest, now, now - LIFETIME),
            )
            .await?
            == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::gateway::Devices;
    use super::*;

    #[tokio::test]
    async fn redeem_once_during_the_five_minute_window_only() -> anyhow::Result<()> {
        let db = turso::Builder::new_local(":memory:")
            .build()
            .await?
            .connect()?;
        let devices = Devices::open(db.clone()).await?;
        let invites = Invitations::open(db.clone()).await?;
        let (invite, first, second) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        invites.issue(&invite, 1000).await?;
        assert!(!invites.redeem(&invite, &first, 999).await?);
        assert!(!invites.redeem(&second, &first, 1001).await?);
        assert!(!devices.active(&first).await?);
        assert!(invites.redeem(&invite, &first, 1299).await?);
        assert!(devices.active(&first).await?);
        let reopened = Invitations::open(db).await?;
        assert!(!reopened.redeem(&invite, &second, 1299).await?);
        devices.revoke(&first).await?;
        reopened.issue(&second, 1500).await?;
        assert!(!reopened.redeem(&second, &first, 1501).await?);
        assert!(!reopened.redeem(&second, &second, 1800).await?);
        assert!(!devices.active(&first).await? && !devices.active(&second).await?);
        Ok(())
    }
}

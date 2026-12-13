use super::{Actor, Assignment, Entry, Library, Manifest, Receipt, Skill, Snapshot};
use anyhow::{Context, Result, ensure};
use meeseeks_device::{AgentId, fingerprint};
use turso::{Connection, Row, transaction::Transaction};

impl Library {
    /// Use the same profile database as Registry.
    pub async fn open(db: Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS skill_editions (
                id TEXT NOT NULL, version TEXT NOT NULL, manifest TEXT NOT NULL,
                seal TEXT NOT NULL, content TEXT, PRIMARY KEY(id,version)
            );
            CREATE TABLE IF NOT EXISTS skill_assignments (
                agent TEXT NOT NULL REFERENCES agent_profiles(agent), id TEXT NOT NULL,
                version TEXT NOT NULL, category TEXT NOT NULL,
                enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
                PRIMARY KEY(agent,id),
                FOREIGN KEY(id,version) REFERENCES skill_editions(id,version)
            );
            CREATE TABLE IF NOT EXISTS skill_changes (
                revision INTEGER PRIMARY KEY CHECK(revision>0), request TEXT NOT NULL UNIQUE,
                digest TEXT NOT NULL, receipt TEXT NOT NULL
            );",
        )
        .await?;
        Ok(Self { db })
    }

    /// Pin queued access without loading all editions and assignments.
    pub async fn revision(&self) -> Result<i64> {
        revision(&self.db).await
    }

    pub async fn snapshot(&self, actor: Actor) -> Result<Snapshot> {
        let tx = self.db.unchecked_transaction().await?;
        let result = async {
            authorize(&tx, actor).await?;
            let mut installed = Vec::new();
            let mut rows = tx
                .query(
                    "SELECT id,version,manifest,seal FROM skill_editions
                 WHERE content IS NOT NULL ORDER BY id,version",
                    (),
                )
                .await?;
            while let Some(row) = rows.next().await? {
                installed.push(manifest(&row)?);
            }
            let mut assignments = Vec::new();
            let mut rows = tx
                .query(
                    "SELECT agent,id,version,category,enabled FROM skill_assignments
                 ORDER BY agent,category,id",
                    (),
                )
                .await?;
            while let Some(row) = rows.next().await? {
                assignments.push(assignment(&row)?);
            }
            Ok(Snapshot {
                revision: revision(&tx).await?,
                installed,
                assignments,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// The newest changes, without skill bodies or request IDs.
    pub async fn audit(&self, actor: Actor, limit: usize) -> Result<Vec<Receipt>> {
        ensure!(
            (1..=100).contains(&limit),
            "Request between 1 and 100 changes."
        );
        let tx = self.db.unchecked_transaction().await?;
        let result = async {
            authorize(&tx, actor).await?;
            let mut rows = tx
                .query(
                    "SELECT receipt FROM skill_changes ORDER BY revision DESC LIMIT ?1",
                    [limit as i64],
                )
                .await?;
            let mut receipts = Vec::new();
            while let Some(row) = rows.next().await? {
                receipts.push(serde_json::from_str(&row.get::<String>(0)?)?);
            }
            Ok(receipts)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn list(&self, agent: AgentId, grants: &[String]) -> Result<Vec<Entry>> {
        Ok(self
            .effective(agent, None, grants)
            .await?
            .into_iter()
            .map(|(entry, _)| entry)
            .collect())
    }

    /// Repeat the same eligibility check as discovery. A stale listing is not a grant.
    pub async fn read(
        &self,
        agent: AgentId,
        id: &str,
        version: &str,
        grants: &[String],
    ) -> Result<Skill> {
        let (entry, content) = self
            .effective(agent, Some((id, version)), grants)
            .await?
            .pop()
            .context("This skill is not available for this agent.")?;
        Ok(Skill {
            entry,
            content: content.context("Missing skill content.")?,
        })
    }

    async fn effective(
        &self,
        agent: AgentId,
        selection: Option<(&str, &str)>,
        grants: &[String],
    ) -> Result<Vec<(Entry, Option<String>)>> {
        let (id, version) = selection.unzip();
        let mut rows = self
            .db
            .query(
                "SELECT e.id,e.version,e.manifest,e.seal,a.category,
                CASE WHEN ?2 IS NOT NULL THEN e.content END
             FROM skill_assignments a
             JOIN agent_profiles p ON p.agent=a.agent AND p.archived=0
             JOIN skill_editions e ON e.id=a.id AND e.version=a.version
             WHERE a.agent=?1 AND a.enabled=1 AND e.content IS NOT NULL
               AND (?2 IS NULL OR (e.id=?2 AND e.version=?3))
             ORDER BY a.category,e.id",
                (agent.id(), id, version),
            )
            .await?;
        let mut visible = Vec::new();
        while let Some(row) = rows.next().await? {
            let m = manifest(&row)?;
            if !m.access.iter().all(|name| grants.contains(name)) {
                continue;
            }
            let content: Option<String> = row.get(5)?;
            if let Some(text) = &content {
                super::package::check_digest(&m, text)?;
            }
            visible.push((
                Entry {
                    id: m.id,
                    version: m.version,
                    description: m.description,
                    group: row.get(4)?,
                },
                content,
            ));
        }
        Ok(visible)
    }
}

pub(super) async fn finish<T>(tx: Transaction<'_>, result: Result<T>) -> Result<T> {
    if result.is_ok() {
        tx.commit().await?;
    } else {
        // Waiting for Turso's deferred rollback can block the next profile writer.
        tx.rollback().await?;
    }
    result
}

pub(super) async fn authorize(db: &Connection, actor: Actor) -> Result<Option<AgentId>> {
    let Actor::Main(agent) = actor else {
        return Ok(None);
    };
    ensure!(
        db.query(
            "SELECT 1 FROM agent_roster r JOIN agent_profiles p ON p.agent=r.main
         WHERE r.id=1 AND p.agent=?1 AND p.archived=0",
            [agent.id()]
        )
        .await?
        .next()
        .await?
        .is_some(),
        "Only the owner or current main agent can manage skills."
    );
    Ok(Some(agent))
}

pub(super) async fn active(db: &Connection, agent: AgentId) -> Result<()> {
    ensure!(
        db.query(
            "SELECT 1 FROM agent_profiles WHERE agent=?1 AND archived=0",
            [agent.id()]
        )
        .await?
        .next()
        .await?
        .is_some(),
        "Select an active agent."
    );
    Ok(())
}

pub(super) async fn revision(db: &Connection) -> Result<i64> {
    Ok(db
        .query("SELECT COALESCE(MAX(revision),0) FROM skill_changes", ())
        .await?
        .next()
        .await?
        .context("Missing skill library revision.")?
        .get(0)?)
}

pub(super) async fn replay(
    db: &Connection,
    request: &str,
    digest: &str,
) -> Result<Option<Receipt>> {
    let Some(row) = db
        .query(
            "SELECT digest,receipt FROM skill_changes WHERE request=?1",
            [request],
        )
        .await?
        .next()
        .await?
    else {
        return Ok(None);
    };
    ensure!(
        row.get::<String>(0)? == digest,
        "The request ID belongs to another skill change."
    );
    Ok(Some(serde_json::from_str(&row.get::<String>(1)?)?))
}

fn manifest(row: &Row) -> Result<Manifest> {
    let raw: String = row.get(2)?;
    let manifest: Manifest = serde_json::from_str(&raw)?;
    ensure!(
        row.get::<String>(0)? == manifest.id
            && row.get::<String>(1)? == manifest.version
            && row.get::<String>(3)? == fingerprint(&raw),
        "The reviewed skill metadata changed."
    );
    Ok(manifest)
}

pub(super) async fn installed(db: &Connection, id: &str, version: &str) -> Result<Manifest> {
    let row = db
        .query(
            "SELECT id,version,manifest,seal FROM skill_editions
        WHERE id=?1 AND version=?2 AND content IS NOT NULL",
            [id, version],
        )
        .await?
        .next()
        .await?
        .context("Select an installed skill version.")?;
    manifest(&row)
}

// A damaged edition must not displace an agent's working copy. Keep removal
// and deactivation available even if the file fails this integrity check.
pub(super) async fn verify_content(db: &Connection, manifest: &Manifest) -> Result<()> {
    let row = db
        .query(
            "SELECT content FROM skill_editions WHERE id=?1 AND version=?2",
            [manifest.id.as_str(), manifest.version.as_str()],
        )
        .await?
        .next()
        .await?
        .context("Missing skill file.")?;
    super::package::check_digest(manifest, &row.get::<String>(0)?)
}

pub(super) async fn install(db: &Connection, m: &Manifest, body: &str, reuse: bool) -> Result<()> {
    let id = m.id.as_str();
    let version = m.version.as_str();
    let raw = serde_json::to_string(m)?;
    let seal = fingerprint(&raw);
    // One source owns a skill name across editions. Prefer the exact version
    // when checking a reinstall, including after uninstallation.
    if let Some(row) = db
        .query(
            "SELECT id,version,manifest,seal,content IS NOT NULL FROM skill_editions
             WHERE id=?1 ORDER BY (version=?2) DESC LIMIT 1",
            [id, version],
        )
        .await?
        .next()
        .await?
    {
        let prior = manifest(&row)?;
        ensure!(
            prior.source == m.source,
            "This skill name already belongs to another source."
        );
        if prior.version == version {
            ensure!(
                &prior == m,
                "An existing version cannot change after review."
            );
            if row.get::<i64>(4)? == 1 {
                ensure!(reuse, "This skill version is already installed.");
                return Ok(());
            }
        }
    }
    let installed = db
        .query(
            "SELECT count(*) FROM skill_editions WHERE content IS NOT NULL",
            (),
        )
        .await?
        .next()
        .await?
        .context("Could not check installed skills.")?
        .get::<i64>(0)?;
    ensure!(
        installed < 128,
        "Remove an unused version before installing another."
    );
    db.execute(
        "INSERT INTO skill_editions(id,version,manifest,seal,content) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(id,version) DO UPDATE SET content=excluded.content",
        (id, version, raw, seal, body),
    )
    .await?;
    Ok(())
}

fn assignment(row: &Row) -> Result<Assignment> {
    Ok(Assignment {
        agent: row.get::<String>(0)?.parse()?,
        id: row.get(1)?,
        version: row.get(2)?,
        group: row.get(3)?,
        enabled: row.get::<i64>(4)? == 1,
    })
}

pub(super) async fn assigned(db: &Connection, agent: AgentId, id: &str) -> Result<Assignment> {
    let row = db
        .query(
            "SELECT agent,id,version,category,enabled FROM skill_assignments
         WHERE agent=?1 AND id=?2",
            (agent.id(), id),
        )
        .await?
        .next()
        .await?
        .context("This agent does not have that skill.")?;
    assignment(&row)
}

pub(super) async fn assign(
    db: &Connection,
    agent: AgentId,
    m: &Manifest,
    group: &str,
) -> Result<Assignment> {
    verify_content(db, m).await?;
    // Updating or moving a disabled skill must leave it disabled.
    let changed = db
        .execute(
            "INSERT INTO skill_assignments(agent,id,version,category,enabled)
         SELECT ?1,?2,?3,?4,1 WHERE
            (SELECT count(*) FROM skill_assignments WHERE agent=?1)<32
            OR EXISTS(SELECT 1 FROM skill_assignments WHERE agent=?1 AND id=?2)
         ON CONFLICT(agent,id) DO UPDATE SET version=excluded.version,category=excluded.category",
            (agent.id(), m.id.as_str(), m.version.as_str(), group),
        )
        .await?;
    ensure!(
        changed == 1,
        "Remove an assigned skill before adding another."
    );
    assigned(db, agent, &m.id).await
}

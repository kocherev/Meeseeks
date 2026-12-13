//! Persist only local switches, audit receipts and the last approved revision.
use super::{Action, Actor, Approval, Connections, Receipt, Snapshot, label, source};
use anyhow::{Context, Result, anyhow, ensure};
use meeseeks_device::{AgentId, fingerprint};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use turso::{
    Connection,
    transaction::{Transaction, TransactionBehavior},
};

const STALE: &str = "Connection access changed. Refresh and try again.";
const INVALID: &str = "Check the private connection approvals and their revision.";

pub(super) struct Current {
    pub revision: i64,
    pub epoch: i64,
    pub instance: String,
    pub digest: String,
    pub policy: source::Policy,
    online: bool,
}

impl Connections {
    /// Use the Registry database and a dedicated operator directory outside the profile.
    /// None disables discovery and access without discarding saved switches.
    pub async fn open(db: Connection, root: Option<PathBuf>, home: &Path) -> Result<Self> {
        if let Some(path) = &root {
            let home = home.canonicalize().map_err(|_| anyhow!(INVALID))?;
            ensure!(
                !path.starts_with(&home)
                    && !home.starts_with(path)
                    && source::directory(path).is_ok(),
                INVALID
            );
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS connection_policy (
                id INTEGER PRIMARY KEY CHECK(id=1), instance TEXT NOT NULL,
                revision INTEGER NOT NULL, epoch INTEGER NOT NULL,
                approval_revision INTEGER NOT NULL, digest TEXT NOT NULL,
                online INTEGER NOT NULL CHECK(online IN (0,1))
            );
            CREATE TABLE IF NOT EXISTS connection_settings (
                agent TEXT NOT NULL REFERENCES agent_profiles(agent), feed TEXT NOT NULL,
                revision INTEGER NOT NULL, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
                PRIMARY KEY(agent,feed)
            );
            CREATE TABLE IF NOT EXISTS connection_changes (
                revision INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, digest TEXT NOT NULL,
                receipt TEXT NOT NULL
            );",
        )
        .await?;
        db.execute(
            "INSERT OR IGNORE INTO connection_policy VALUES(1,?1,0,0,0,'',0)",
            [uuid::Uuid::new_v4().to_string()],
        )
        .await?;
        Ok(Self { db, root })
    }

    /// Keep other tools available during an outage without reusing an older feed grant.
    pub async fn revision(&self) -> Result<i64> {
        Ok(self.observe().await?.revision)
    }

    pub(super) async fn current(&self) -> Result<Current> {
        let state = self.observe().await?;
        ensure!(state.online || self.root.is_none(), INVALID);
        Ok(state)
    }

    /// An observed outage ends queued access even if the same policy returns later.
    async fn observe(&self) -> Result<Current> {
        let mut policy = source::Policy::default();
        let mut digest = String::new();
        if let Some(path) = &self.root
            && let Ok(loaded) = source::policy(path.clone()).await
        {
            policy = loaded;
            digest = fingerprint(&serde_json::to_string(&(
                path.as_os_str().as_encoded_bytes(),
                &policy,
            ))?);
        }
        let row = self
            .db
            .query(
                "SELECT instance,revision,epoch,approval_revision,digest,online
             FROM connection_policy WHERE id=1",
                (),
            )
            .await?
            .next()
            .await?
            .context(INVALID)?;
        let mut revision: i64 = row.get(1)?;
        let mut epoch: i64 = row.get(2)?;
        let prior: i64 = row.get(3)?;
        let same = policy.revision == prior && digest == row.get::<String>(4)?;
        let online = policy.revision > 0 && (policy.revision > prior || same);
        if online != (row.get::<i64>(5)? == 1) || online && !same {
            let next = revision.checked_add(1).context(STALE)?;
            let changed = self
                .db
                .execute(
                    "UPDATE connection_policy SET revision=?1,epoch=?1,online=?2,
                     approval_revision=CASE WHEN ?2=1 THEN ?3 ELSE approval_revision END,
                     digest=CASE WHEN ?2=1 THEN ?4 ELSE digest END WHERE id=1 AND revision=?5",
                    (
                        next,
                        i64::from(online),
                        policy.revision,
                        digest.as_str(),
                        revision,
                    ),
                )
                .await?;
            ensure!(changed == 1, STALE);
            revision = next;
            epoch = next;
        }
        Ok(Current {
            online,
            revision,
            epoch,
            instance: row.get(0)?,
            digest,
            policy,
        })
    }

    pub async fn snapshot(&self, actor: Actor) -> Result<Snapshot> {
        let current = self.current().await?;
        let tx = self.db.unchecked_transaction().await?;
        let result = async {
            authorize(&tx, actor).await?;
            let state = settings(&tx, current.revision, None).await?;
            let mut approvals = Vec::new();
            for f in current.policy.feeds {
                for agent in f.agents {
                    if state.agents.contains_key(&agent) {
                        approvals.push(Approval {
                            agent,
                            id: f.id.clone(),
                            label: f.label.clone(),
                            enabled: state.enabled(agent, &f.id),
                        });
                    }
                }
            }
            Ok(Snapshot {
                revision: current.revision,
                approval_revision: current.policy.revision,
                approvals,
            })
        }
        .await;
        finish(tx, result).await
    }

    pub async fn apply(
        &mut self,
        actor: Actor,
        request: &str,
        expected: i64,
        action: &Action,
    ) -> Result<Receipt> {
        ensure!(
            label(request, 128) && expected >= 0 && source::valid_id(&action.id),
            "Check the connection request."
        );
        let request = fingerprint(request);
        let current = self.current().await?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            let actor = authorize(&tx, actor).await?;
            let approved = current.policy.feeds.iter()
                .any(|f| f.id == action.id && f.agents.contains(&action.agent));
            ensure!(approved, "Select a feed approved for that agent.");
            let digest = fingerprint(&serde_json::to_string(&(actor, expected, action))?);
            // A concurrent retry can acquire this transaction after the first
            // commit. Check its receipt before comparing the local revision.
            if let Some(row) = tx.query(
                "SELECT h.digest,h.receipt FROM connection_changes h
                 JOIN agent_profiles p ON p.agent=?2 AND p.archived=0
                 JOIN connection_policy c ON c.id=1 AND c.epoch=?3 WHERE h.request=?1",
                (request.as_str(), action.agent.id(), current.epoch)
            ).await?.next().await? {
                ensure!(
                    digest == row.get::<String>(0)?,
                    "This request ID belongs to a different connection change."
                );
                return Ok(serde_json::from_str(&row.get::<String>(1)?)?);
            }
            ensure!(expected == current.revision, STALE);
            let state = settings(&tx, current.revision, Some(action.agent)).await?;
            ensure!(
                state.enabled(action.agent, &action.id) != action.enabled,
                "The feed is already in that state."
            );
            let revision = expected.checked_add(1).context(STALE)?;
            let receipt = Receipt {
                revision,
                approval_revision: current.policy.revision,
                actor,
                agent: action.agent,
                id: action.id.clone(),
                enabled: action.enabled,
                at_ms: jiff::Timestamp::now().as_millisecond(),
            };
            let changed = tx.execute(
                "UPDATE connection_policy SET revision=?1 WHERE id=1 AND revision=?2",
                (revision, expected),
            ).await?;
            ensure!(changed == 1, STALE);
            tx.execute(
                "INSERT INTO connection_settings(agent,feed,revision,enabled) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(agent,feed) DO UPDATE
                 SET revision=excluded.revision,enabled=excluded.enabled",
                (action.agent.id(), action.id.as_str(), revision, i64::from(action.enabled)),
            ).await?;
            tx.execute(
                "INSERT INTO connection_changes(revision,request,digest,receipt) VALUES(?1,?2,?3,?4)",
                (revision, request, digest, serde_json::to_string(&receipt)?),
            ).await?;
            Ok(receipt)
        }
        .await;
        finish(tx, result).await
    }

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
                    "SELECT receipt FROM connection_changes ORDER BY revision DESC LIMIT ?1",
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
}

async fn authorize(db: &Connection, actor: Actor) -> Result<Option<AgentId>> {
    let Actor::Main(agent) = actor else {
        return Ok(None);
    };
    let main = db
        .query(
            "SELECT 1 FROM agent_roster r JOIN agent_profiles p ON p.agent=r.main
             WHERE r.id=1 AND p.agent=?1 AND p.archived=0",
            [agent.id()],
        )
        .await?
        .next()
        .await?;
    ensure!(
        main.is_some(),
        "Only the owner or current main agent can manage connections."
    );
    Ok(Some(agent))
}

async fn finish<T>(tx: Transaction<'_>, result: Result<T>) -> Result<T> {
    if result.is_ok() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    result
}

#[derive(Default)]
pub(super) struct Settings {
    agents: HashMap<AgentId, HashMap<String, bool>>,
    pub latest: (i64, i64),
}

impl Settings {
    pub fn enabled(&self, agent: AgentId, id: &str) -> bool {
        self.agents
            .get(&agent)
            .is_some_and(|feeds| feeds.get(id).copied().unwrap_or(true))
    }
}

// Read the live roster and switches together. A disabled and then re-enabled
// feed has the same effective permissions but a later change revision.
pub(super) async fn settings(
    db: &Connection,
    revision: i64,
    agent: Option<AgentId>,
) -> Result<Settings> {
    let mut rows = db
        .query(
            "SELECT p.agent,s.feed,s.enabled,s.revision,
                    (SELECT MAX(revision) FROM roster_receipts WHERE agent=p.agent)
             FROM agent_profiles p JOIN connection_policy c ON c.id=1 AND c.revision=?1
             LEFT JOIN connection_settings s ON s.agent=p.agent
             WHERE p.archived=0 AND (?2 IS NULL OR p.agent=?2)",
            (revision, agent.as_ref().map(AgentId::id)),
        )
        .await?;
    let mut state = Settings::default();
    while let Some(row) = rows.next().await? {
        let profile = row.get::<String>(0)?.parse()?;
        let feeds = state.agents.entry(profile).or_default();
        if let Some(id) = row.get::<Option<String>>(1)? {
            feeds.insert(id, row.get::<i64>(2)? == 1);
            state.latest.0 = state.latest.0.max(row.get(3)?);
        }
        state.latest.1 = state.latest.1.max(row.get::<Option<i64>>(4)?.unwrap_or(0));
    }
    ensure!(!state.agents.is_empty(), STALE);
    Ok(state)
}

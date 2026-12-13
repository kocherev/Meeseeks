use super::{ProfileSeed, Registry};
use anyhow::{Context, Result, ensure};
use meeseeks_device::{
    Agent, AgentId, REQUEST_LIMIT,
    roster::{AgentProfile, Roster, Soul},
};
use turso::{
    Connection, Row,
    transaction::{Transaction, TransactionBehavior},
};

impl Registry {
    /// Use the profile's Core database. The ledger must be open before archiving agents.
    pub async fn open(
        mut db: Connection,
        seed: ProfileSeed,
        chad_instructions: &str,
    ) -> Result<Self> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = initialize(&tx, seed, chad_instructions).await;
        finish(tx, result).await?;
        Ok(Self { db })
    }

    pub async fn snapshot(&self) -> Result<Roster> {
        snapshot(&self.db).await
    }

    /// Omit the revision to read the current instructions. Archived versions remain readable.
    pub async fn soul(&self, agent: AgentId, revision: Option<i64>) -> Result<Soul> {
        soul(&self.db, agent, revision).await
    }
}

// Turso defers rollback on drop until the next use of this connection. Release
// the write lock now so a rejected edit cannot block work on other connections.
pub(super) async fn finish<T>(tx: Transaction<'_>, result: Result<T>) -> Result<T> {
    if result.is_ok() {
        tx.commit().await?;
    } else {
        tx.finish().await?;
    }
    result
}

async fn initialize(db: &Connection, seed: ProfileSeed, instructions: &str) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_profiles (
            agent TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            role TEXT NOT NULL,
            archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1))
        );
        CREATE TABLE IF NOT EXISTS agent_souls (
            agent TEXT NOT NULL REFERENCES agent_profiles(agent),
            revision INTEGER NOT NULL CHECK(revision>0),
            body TEXT NOT NULL,
            PRIMARY KEY(agent,revision)
        );
        CREATE TABLE IF NOT EXISTS agent_roster (
            id INTEGER PRIMARY KEY CHECK(id=1),
            revision INTEGER NOT NULL CHECK(revision>0),
            main TEXT NOT NULL REFERENCES agent_profiles(agent)
        );
        CREATE TABLE IF NOT EXISTS soul_proposals (
            job INTEGER PRIMARY KEY, agent TEXT NOT NULL,
            roster_revision INTEGER NOT NULL, created_at INTEGER NOT NULL, action TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS roster_receipts (
            request TEXT PRIMARY KEY NOT NULL,
            digest TEXT NOT NULL,
            revision INTEGER NOT NULL UNIQUE,
            agent TEXT NOT NULL REFERENCES agent_profiles(agent)
        );",
    )
    .await?;
    if db
        .query("SELECT 1 FROM agent_roster WHERE id=1", ())
        .await?
        .next()
        .await?
        .is_some()
    {
        return Ok(());
    }
    ensure!(
        instructions.len() <= REQUEST_LIMIT,
        "instructions.md exceeds 64 KiB. Preserve a copy and shorten it before importing."
    );
    insert(
        db,
        AgentId::Chad,
        Agent::Chad.name(),
        Agent::Chad.role(),
        instructions,
    )
    .await?;
    if let ProfileSeed::Legacy = seed {
        insert(
            db,
            AgentId::Sales,
            Agent::Sales.name(),
            Agent::Sales.role(),
            include_str!("../../sales.md"),
        )
        .await?;
    }
    db.execute(
        "INSERT INTO agent_roster(id,revision,main) VALUES(1,1,?1)",
        [Agent::Chad.id()],
    )
    .await?;
    Ok(())
}

pub(super) async fn insert(
    db: &Connection,
    agent: AgentId,
    name: &str,
    role: &str,
    text: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO agent_profiles(agent,name,role) VALUES(?1,?2,?3)",
        (agent.id(), name, role),
    )
    .await?;
    append_soul(db, agent, 0, text).await
}

pub(super) async fn append_soul(
    db: &Connection,
    agent: AgentId,
    current: i64,
    text: &str,
) -> Result<()> {
    let revision = current
        .checked_add(1)
        .context("Soul revision limit reached.")?;
    db.execute(
        "INSERT INTO agent_souls(agent,revision,body) VALUES(?1,?2,?3)",
        (agent.id(), revision, text),
    )
    .await?;
    Ok(())
}

pub(super) async fn soul(db: &Connection, agent: AgentId, revision: Option<i64>) -> Result<Soul> {
    let mut rows = match revision {
        Some(revision) => {
            db.query(
                "SELECT revision,body FROM agent_souls WHERE agent=?1 AND revision=?2",
                (agent.id(), revision),
            ).await?
        }
        None => {
            db.query(
                "SELECT revision,body FROM agent_souls WHERE agent=?1 ORDER BY revision DESC LIMIT 1",
                [agent.id()],
            ).await?
        }
    };
    let row = rows
        .next()
        .await?
        .context("Unknown agent or Soul revision.")?;
    Ok(Soul {
        agent,
        revision: row.get(0)?,
        text: row.get(1)?,
    })
}

fn profile(row: &Row) -> Result<AgentProfile> {
    Ok(AgentProfile {
        id: row.get::<String>(0)?.parse()?,
        name: row.get(1)?,
        role: row.get(2)?,
        archived: row.get::<i64>(3)? != 0,
        soul_revision: row.get(4)?,
    })
}

pub(super) async fn snapshot(db: &Connection) -> Result<Roster> {
    // Read the main agent, revision and labels in one consistent snapshot.
    let mut rows = db
        .query(
            "SELECT p.agent,p.name,p.role,p.archived,
            (SELECT max(revision) FROM agent_souls s WHERE s.agent=p.agent),r.revision,r.main
         FROM agent_profiles p JOIN agent_roster r ON r.id=1 ORDER BY p.rowid",
            (),
        )
        .await?;
    let first = rows.next().await?.context("Missing the agent roster.")?;
    let mut roster = Roster {
        revision: first.get(5)?,
        main: first.get::<String>(6)?.parse()?,
        agents: vec![profile(&first)?],
    };
    while let Some(row) = rows.next().await? {
        roster.agents.push(profile(&row)?);
    }
    Ok(roster)
}

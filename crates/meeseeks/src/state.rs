use meeseeks::roster::{ProfileSeed, Registry};
use meeseeks_device::{
    Agent, fingerprint,
    roster::{Action, AgentProfile},
};
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub const PROFILE_FORMAT: u32 = 9;

pub struct Profile {
    pub home: PathBuf,
    database: turso::Database,
    pub db: turso::Connection,
    pub registry: Registry,
    runtime_home: Option<PathBuf>,
    _lock: ProfileLock,
}

pub struct State {
    pub agent: Agent,
    pub identity: AgentProfile,
    pub main: bool,
    pub automatic_memory: bool,
    pub workspace: PathBuf,
    pub runtime_home: Option<PathBuf>,
    pub instructions: String,
    pub thread_id: Option<String>,
    pub context_revision: i64,
    policy: Option<String>,
    pub(crate) db: turso::Connection,
}

pub(crate) struct ProfileLock(File);

impl ProfileLock {
    pub(crate) fn acquire(home: &Path) -> Result<Self> {
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(home.join("core.lock"))?;
        lock.try_lock()
            .context("Could not lock this home. Close any other Meeseeks session first.")?;
        Ok(Self(lock))
    }
}

impl Drop for ProfileLock {
    fn drop(&mut self) {
        // A child starting at shutdown can briefly retain a duplicate descriptor.
        let _ = self.0.unlock();
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.recursive(true).create(path)
}

impl Profile {
    pub fn home() -> Result<PathBuf> {
        let home = match env::var_os("MEESEEKS_HOME") {
            Some(path) => {
                ensure!(!path.is_empty(), "MEESEEKS_HOME is empty.");
                PathBuf::from(path)
            }
            None => env::home_dir()
                .context("Set MEESEEKS_HOME.")?
                .join(".meeseeks"),
        };
        private_dir(&home)?;
        Ok(home.canonicalize()?)
    }

    pub async fn open(home: &Path) -> Result<Self> {
        let lock = ProfileLock::acquire(home)?;
        let marker = home.join("PROFILE_FORMAT");
        let previous = match marker.symlink_metadata() {
            Ok(info) => {
                ensure!(
                    info.is_file() && info.len() <= 12,
                    "Invalid profile format marker."
                );
                let contents = fs::read_to_string(&marker)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(info.nlink() == 1, "Invalid profile format marker.");
                }
                let version = (7..=PROFILE_FORMAT).find(|n| contents == format!("{n}\n"));
                ensure!(
                    version.is_some(),
                    "Unsupported profile format. Check the installed release."
                );
                version
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        workspace(home, Agent::Chad)?;
        let file = home.join("instructions.md");
        match File::create_new(&file) {
            Ok(mut out) => out.write_all(include_bytes!("../instructions.md"))?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        ensure!(
            file.symlink_metadata()?.is_file(),
            "Expected an instructions file."
        );
        let instructions = fs::read_to_string(file)?;
        let path = home.join("core.db");
        let database = turso::Builder::new_local(
            path.to_str()
                .context("Use a UTF-8 path for MEESEEKS_HOME.")?,
        )
        .build()
        .await?;
        let db = database.connect()?;
        // Import before creating any legacy tables, including on login and offline restore.
        let legacy = db
            .query(
                "SELECT 1 FROM sqlite_schema WHERE name='bot' AND type='table'",
                (),
            )
            .await?
            .next()
            .await?
            .is_some();
        let seed = if legacy {
            ProfileSeed::Legacy
        } else {
            ProfileSeed::New
        };
        let mut registry = Registry::open(db.clone(), seed, &instructions).await?;
        import_chad_edits(&db, &mut registry, &instructions).await?;
        db.execute(
            "CREATE TABLE IF NOT EXISTS bot (
            id TEXT PRIMARY KEY NOT NULL CHECK (id = 'chief-of-staff'),
            thread_id TEXT NOT NULL CHECK (length(thread_id) > 0)
        )",
            (),
        )
        .await?;
        // A pre-0.0.3 thread can only resume from its original Codex history.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS runtime (
            id INTEGER PRIMARY KEY CHECK (id=1), isolated INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO runtime SELECT 1, NOT EXISTS (SELECT 1 FROM bot);",
        )
        .await?;
        let mut runtime = db
            .query("SELECT isolated FROM runtime WHERE id=1", ())
            .await?;
        let isolated: i64 = runtime
            .next()
            .await?
            .context("Missing runtime binding.")?
            .get(0)?;
        drop(runtime);
        let runtime_home = if isolated == 1 {
            let path = home.join("runtime");
            private_dir(&path)?;
            ensure!(
                path.canonicalize()? == path,
                "Expected a private runtime directory."
            );
            #[cfg(unix)]
            crate::local::private_home(&path)?;
            Some(path)
        } else {
            None
        };
        meeseeks::ledger::install_history_limits(&db).await?;
        // Preserve the original Codex account and binding when opening a single-agent profile.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_threads (
                agent TEXT PRIMARY KEY NOT NULL,
                thread_id TEXT NOT NULL UNIQUE CHECK (length(thread_id) > 0)
             );
             CREATE TABLE IF NOT EXISTS thread_boundaries (
                 thread_id TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL CHECK(revision>=0)
             );
             CREATE TABLE IF NOT EXISTS thread_policy (
                thread_id TEXT PRIMARY KEY NOT NULL,
                digest TEXT NOT NULL
             );
             INSERT INTO agent_threads(agent,thread_id)
                SELECT 'chad',thread_id FROM bot WHERE id='chief-of-staff'
                ON CONFLICT(agent) DO NOTHING;",
        )
        .await?;
        for agent in registry.snapshot().await?.active() {
            workspace(home, agent)?;
        }
        if previous != Some(PROFILE_FORMAT) {
            let staged = home.join(format!(".format-{}", uuid::Uuid::new_v4()));
            let mut out = File::create_new(&staged)?;
            writeln!(out, "{PROFILE_FORMAT}")?;
            out.sync_all()?;
            fs::rename(&staged, &marker)?;
            #[cfg(unix)]
            File::open(home)?.sync_all()?;
        }
        Ok(Self {
            home: home.into(),
            runtime_home,
            database,
            db,
            registry,
            _lock: lock,
        })
    }

    pub fn history_reader(&self) -> Result<turso::Connection> {
        Ok(self.database.connect()?)
    }

    pub async fn main(&self) -> Result<State> {
        let roster = self.registry.snapshot().await?;
        let main = roster.profile(roster.main).context("Missing main agent.")?;
        self.state(main, true).await
    }

    pub async fn state(&self, identity: &AgentProfile, main: bool) -> Result<State> {
        ensure!(!identity.archived, "This agent is archived.");
        let agent = identity.id;
        let workspace = workspace(&self.home, agent)?;
        let soul = self
            .registry
            .soul(agent, Some(identity.soul_revision))
            .await?;
        let context_revision = meeseeks::ledger::context_revision(&self.db, agent).await?;
        let (thread_id, policy) = State::binding(&self.db, agent, context_revision).await?;
        Ok(State {
            agent,
            identity: identity.clone(),
            main,
            automatic_memory: false,
            workspace,
            runtime_home: self.runtime_home.clone(),
            instructions: soul.text,
            thread_id,
            context_revision,
            policy,
            db: self.db.clone(),
        })
    }
}

pub fn workspace(home: &Path, agent: Agent) -> Result<PathBuf> {
    let mut path = home.to_owned();
    let paths: &[&str] = if agent == Agent::Chad {
        &["workspace"]
    } else {
        &["agents", agent.id(), "workspace"]
    };
    for component in paths {
        path.push(component);
        private_dir(&path)?;
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "Expected a private agent directory."
        );
        #[cfg(unix)]
        crate::local::private_home(&path)?;
    }
    Ok(path)
}

// Old terminal users can still edit instructions.md between sessions.
// An unchanged file must never overwrite a newer Soul from another client.
async fn import_chad_edits(
    db: &turso::Connection,
    registry: &mut Registry,
    instructions: &str,
) -> Result<()> {
    db.execute("CREATE TABLE IF NOT EXISTS chad_import(id INTEGER PRIMARY KEY CHECK(id=1), digest TEXT NOT NULL)",()).await?;
    let hash = fingerprint(instructions);
    let last = db
        .query("SELECT digest FROM chad_import WHERE id=1", ())
        .await?
        .next()
        .await?;
    if let Some(last) = last {
        if last.get::<String>(0)? == hash {
            return Ok(());
        }
        if registry.soul(Agent::Chad, None).await?.text != instructions {
            let current = registry.snapshot().await?;
            if current.profile(Agent::Chad).is_some_and(|p| p.archived) {
                // Keep the previous digest so the first startup after restore imports the edit.
                return Ok(());
            }
            registry
                .apply(
                    &format!("import.{}.{hash}", current.revision),
                    current.revision,
                    &Action::SetSoul {
                        id: Agent::Chad,
                        soul: instructions.to_owned(),
                    },
                )
                .await?;
        }
    }
    db.execute(
        "INSERT OR REPLACE INTO chad_import(id,digest) VALUES(1,?1)",
        [hash],
    )
    .await?;
    Ok(())
}

impl State {
    async fn binding(
        db: &turso::Connection,
        agent: Agent,
        revision: i64,
    ) -> Result<(Option<String>, Option<String>)> {
        let row = db
            .query(
                "SELECT a.thread_id,p.digest FROM agent_threads a
            LEFT JOIN thread_policy p ON a.thread_id=p.thread_id
            LEFT JOIN thread_boundaries b ON a.thread_id=b.thread_id
            WHERE a.agent=?1 AND coalesce(b.revision,0)=?2",
                (agent.id(), revision),
            )
            .await?
            .next()
            .await?;
        match row {
            Some(row) => Ok((Some(row.get(0)?), row.get(1)?)),
            None => Ok((None, None)),
        }
    }

    pub fn needs_policy(&self, policy: &str) -> bool {
        self.policy.as_deref() != Some(&meeseeks_device::fingerprint(policy))
    }

    pub async fn remember(&mut self, id: &str, policy: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction().await?;
        if meeseeks::ledger::context_revision(&tx, self.agent).await? != self.context_revision {
            tx.rollback().await?;
            anyhow::bail!("Context changed while the conversation was opening.");
        }
        if self.thread_id.is_none() {
            // A withdrawal rotates the provider context. The local conversation stays intact.
            tx.execute(
                "INSERT INTO agent_threads(agent,thread_id) VALUES (?1,?2)
                 ON CONFLICT(agent) DO UPDATE SET thread_id=excluded.thread_id",
                [self.agent.id(), id],
            )
            .await?;
            tx.execute(
                "INSERT INTO thread_boundaries(thread_id,revision) VALUES(?1,?2)",
                (id, self.context_revision),
            )
            .await?;
        }
        let digest = meeseeks_device::fingerprint(policy);
        tx.execute(
            "INSERT INTO thread_policy(thread_id,digest) VALUES (?1,?2)
             ON CONFLICT(thread_id) DO UPDATE SET digest=excluded.digest",
            [id, digest.as_str()],
        )
        .await?;
        tx.commit().await?;
        self.thread_id = Some(id.to_owned());
        self.policy = Some(digest);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs::TryLockError;
    use std::sync::Arc;

    #[tokio::test]
    async fn withdrawn_history_cannot_reopen_a_warm_or_legacy_binding() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let home = dir.path().canonicalize()?;
        let original = Profile::open(&home).await?;
        let mut state = original.main().await?;
        state.remember("before", "policy").await?;
        original
            .db
            .execute("INSERT INTO bot VALUES('chief-of-staff','before')", ())
            .await?;
        assert_eq!(original.main().await?.thread_id.as_deref(), Some("before"));
        let mut notes = meeseeks::memory::Notebook::open(original.db.clone()).await?;
        notes.set("chad", "label", 0, Some("Blue")).await?;
        notes.set("chad", "label", 1, None).await?;
        drop(notes);
        assert!(original.main().await?.thread_id.is_none());
        assert!(state.remember("before", "new policy").await.is_err());
        drop(state);
        drop(original);
        let reopened = Profile::open(&home).await?;
        let mut fresh = reopened.main().await?;
        assert!(fresh.thread_id.is_none());
        fresh.remember("after", "updated").await?;
        assert_eq!(reopened.main().await?.thread_id.as_deref(), Some("after"));
        Ok(())
    }

    #[tokio::test]
    async fn standalone_retirement_rotates_a_thread_without_any_ledger_jobs() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let home = dir.path().canonicalize()?;
        let profile = Profile::open(&home).await?;
        let mut notes = meeseeks::memory::Notebook::open(profile.db.clone()).await?;
        let mut first = profile.main().await?;
        first.remember("first", "policy").await?;
        for (scope, thread) in [("company", "second"), ("chad", "third")] {
            notes.set(scope, "label", 0, Some("Blue")).await?;
            notes.set(scope, "label", 1, None).await?;
            let mut next = profile.main().await?;
            assert!(next.thread_id.is_none(), "Stale binding for {scope}");
            next.remember(thread, "policy").await?;
        }
        assert_eq!(profile.main().await?.thread_id.as_deref(), Some("third"));
        Ok(())
    }

    #[test]
    fn only_the_last_profile_owner_releases_the_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let owner = Arc::new(ProfileLock::acquire(home)?);
        let worker = owner.clone();
        // A child between fork and exec holds a duplicate of the same open file.
        let inherited = worker.0.try_clone()?;
        let contender = File::options().write(true).open(home.join("core.lock"))?;
        drop(owner);
        assert!(matches!(
            contender.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        drop(worker);
        let next = ProfileLock::acquire(home)?;
        drop(inherited);
        assert!(matches!(
            contender.try_lock(),
            Err(TryLockError::WouldBlock)
        ));
        drop(next);
        contender.try_lock()?;
        Ok(())
    }
}

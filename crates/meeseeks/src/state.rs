use meeseeks_device::Agent;
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};

pub struct State {
    pub agent: Agent,
    pub workspace: PathBuf,
    pub runtime_home: Option<PathBuf>,
    pub instructions: String,
    pub thread_id: Option<String>,
    policy: Option<String>,
    pub(crate) db: turso::Connection,
    pub(crate) profile_lock: Arc<ProfileLock>,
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

impl State {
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
        let workspace = home.join("workspace");
        private_dir(&workspace)?;
        let file = home.join("instructions.md");
        match File::create_new(&file) {
            Ok(mut out) => out.write_all(include_bytes!("../instructions.md"))?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        let instructions = fs::read_to_string(file)?;
        let path = home.join("core.db");
        let db = turso::Builder::new_local(
            path.to_str()
                .context("Use a UTF-8 path for MEESEEKS_HOME.")?,
        )
        .build()
        .await?
        .connect()?;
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
        // Preserve the original Codex account and binding when opening a single-agent profile.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_threads (
                agent TEXT PRIMARY KEY NOT NULL,
                thread_id TEXT NOT NULL UNIQUE CHECK (length(thread_id) > 0)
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
        let (thread_id, policy) = Self::binding(&db, Agent::Chad).await?;
        Ok(Self {
            agent: Agent::Chad,
            workspace,
            runtime_home,
            instructions,
            thread_id,
            policy,
            db,
            profile_lock: Arc::new(lock),
        })
    }

    pub async fn specialist(&self, home: &Path, agent: Agent) -> Result<Self> {
        let instructions = match agent {
            Agent::Chad => anyhow::bail!("Chad already owns the original workspace."),
            Agent::Sales => include_str!("../sales.md"),
        };
        let mut workspace = home.to_owned();
        for name in ["agents", agent.id(), "workspace"] {
            workspace.push(name);
            private_dir(&workspace)?;
            let meta = workspace.symlink_metadata()?;
            ensure!(meta.is_dir(), "Expected a private agent directory.");
            #[cfg(unix)]
            crate::local::private_home(&workspace)?;
        }
        let (thread_id, policy) = Self::binding(&self.db, agent).await?;
        Ok(Self {
            agent,
            workspace,
            runtime_home: self.runtime_home.clone(),
            instructions: instructions.to_owned(),
            thread_id,
            policy,
            db: self.db.clone(),
            profile_lock: self.profile_lock.clone(),
        })
    }

    async fn binding(
        db: &turso::Connection,
        agent: Agent,
    ) -> Result<(Option<String>, Option<String>)> {
        let row=db.query(
            "SELECT a.thread_id,p.digest FROM agent_threads a LEFT JOIN thread_policy p ON a.thread_id=p.thread_id WHERE a.agent=?1",
            [agent.id()]
        ).await?.next().await?;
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
        if self.thread_id.is_none() {
            tx.execute(
                "INSERT INTO agent_threads(agent,thread_id) VALUES (?1,?2)",
                [self.agent.id(), id],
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

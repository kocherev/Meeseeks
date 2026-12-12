use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};

pub struct State {
    pub workspace: PathBuf,
    pub instructions: String,
    pub thread_id: Option<String>,
    db: turso::Connection,
    _lock: File,
}

impl State {
    pub async fn open() -> Result<Self> {
        let home = match env::var_os("MEESEEKS_HOME") {
            Some(path) => {
                ensure!(!path.is_empty(), "MEESEEKS_HOME is empty.");
                PathBuf::from(path)
            }
            None => env::home_dir()
                .context("Set MEESEEKS_HOME.")?
                .join(".meeseeks"),
        };
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(&home)?;
        let home = home.canonicalize()?;
        let lock = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(home.join("core.lock"))?;
        lock.try_lock()
            .context("Could not lock this home. Close any other Meeseeks session first.")?;
        let workspace = home.join("workspace");
        dirs.create(&workspace)?;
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
        let mut rows = db.query("SELECT thread_id FROM bot", ()).await?;
        let thread_id = rows.next().await?.map(|row| row.get(0)).transpose()?;
        Ok(Self {
            workspace,
            instructions,
            thread_id,
            db,
            _lock: lock,
        })
    }

    pub async fn remember(&mut self, id: &str) -> Result<()> {
        self.db
            .execute("INSERT INTO bot VALUES ('chief-of-staff', ?1)", [id])
            .await?;
        self.thread_id = Some(id.to_owned());
        Ok(())
    }
}

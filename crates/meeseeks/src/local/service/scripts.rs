//! Optional named programs. The owner supplies code outside the profile.
//! Chat can select a name, never code, a path, arguments or an environment.
use anyhow::{Context, Result, ensure};
use meeseeks::ledger::ScriptApprovals;
use meeseeks_device::{Agent, fingerprint};
use rustix::{
    fs::{Mode, OFlags, open, openat},
    process::{Pid, Signal, geteuid, kill_process_group},
};
use std::{
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::watch,
    time::timeout,
};

const MAX_SOURCE: u64 = 64 * 1024;
const MAX_OUTPUT: usize = 16 * 1024;
const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::RDONLY);

#[derive(Clone, Default)]
pub(super) struct Scripts(Option<PathBuf>);

fn valid(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
}

fn private(file: &File) -> Result<()> {
    let m = file.metadata()?;
    ensure!(
        m.uid() == geteuid().as_raw() && m.mode() & 0o7777 == 0o700,
        "Use mode 700 for the script and its private directories."
    );
    Ok(())
}

impl Scripts {
    pub fn open(root: Option<PathBuf>, home: &Path) -> Result<Self> {
        let Some(path) = root else {
            return Ok(Self::default());
        };
        let canonical = path
            .canonicalize()
            .context("Check the approved script directory.")?;
        ensure!(
            path.is_absolute() && canonical == path && !canonical.starts_with(home.canonicalize()?),
            "Use a separate absolute script directory outside the profile."
        );
        private(&File::from(open(&path, DIRECTORY, Mode::empty())?))?;
        Ok(Self(Some(path)))
    }

    fn directory(&self, agent: Agent) -> Result<(File, Vec<String>)> {
        let root = File::from(open(
            self.0.as_ref().context("No approved scripts.")?,
            DIRECTORY,
            Mode::empty(),
        )?);
        private(&root)?;
        let dir = File::from(openat(&root, agent.id(), DIRECTORY, Mode::empty())?);
        private(&dir)?;
        // An exact directory entry matters on case-insensitive volumes.
        let mut names = Vec::new();
        for (index, entry) in rustix::fs::Dir::read_from(&dir)?.enumerate() {
            ensure!(index < 128, "Too many files in the approved directory.");
            let entry = entry?;
            if let Ok(name) = entry.file_name().to_str()
                && valid(name)
            {
                ensure!(
                    names.len() < 32,
                    "Keep at most 32 approved names per agent."
                );
                names.push(name.to_owned());
            }
        }
        Ok((dir, names))
    }

    fn source(dir: &File, name: &str) -> Result<String> {
        let file = File::from(openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        private(&file)?;
        let m = file.metadata()?;
        ensure!(
            m.is_file() && m.nlink() == 1 && m.len() <= MAX_SOURCE,
            "Expected one private file."
        );
        let mut body = String::new();
        file.take(MAX_SOURCE + 1).read_to_string(&mut body)?;
        ensure!(
            body.len() as u64 == m.len() && body.starts_with("#!/bin/sh\n") && !body.contains('\0'),
            "Use a small POSIX shell script."
        );
        Ok(body)
    }

    pub fn configured(&self) -> bool {
        self.0.is_some()
    }

    pub async fn approvals(&self, agent: Agent) -> ScriptApprovals {
        let registry = self.clone();
        tokio::task::spawn_blocking(move || {
            let (dir, names) = registry.directory(agent).ok()?;
            Some(
                names
                    .into_iter()
                    .filter_map(|name| {
                        let code = Self::source(&dir, &name).ok()?;
                        Some((name, fingerprint(&code)))
                    })
                    .collect(),
            )
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
    }

    fn pinned_source(&self, agent: Agent, name: &str) -> Result<String> {
        let (dir, names) = self.directory(agent)?;
        ensure!(
            names.iter().any(|n| n == name),
            "That script is not approved."
        );
        Self::source(&dir, name)
    }

    pub async fn run(
        &self,
        agent: Agent,
        name: &str,
        digest: &str,
        cancel: watch::Receiver<bool>,
    ) -> (&'static str, String) {
        let registry = self.clone();
        let key = name.to_owned();
        let Ok(Ok(code)) =
            tokio::task::spawn_blocking(move || registry.pinned_source(agent, &key)).await
        else {
            return (
                "failed",
                format!(
                    "I can’t access the approved script {name}. Check its approval before resuming."
                ),
            );
        };
        if fingerprint(&code) != digest {
            return (
                "failed",
                format!("{name} changed. Review the new version and schedule it again."),
            );
        }
        execute(&code, cancel, Duration::from_secs(60)).await
    }
}

struct Group(Pid);
impl Drop for Group {
    fn drop(&mut self) {
        // A script can leave a descendant holding stdout after the parent exits.
        let _ = kill_process_group(self.0, Signal::KILL);
    }
}

async fn execute(
    code: &str,
    mut cancel: watch::Receiver<bool>,
    budget: Duration,
) -> (&'static str, String) {
    if *cancel.borrow() {
        return ("failed", "Stopped before the script started.".into());
    }
    // Feed the checked bytes directly to the interpreter. Never reopen the path.
    let Ok(mut child) = Command::new("/bin/sh")
        .arg("-s")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return ("failed", "I couldn’t start the approved script.".into());
    };
    let Some(pid) = child.id().and_then(|id| Pid::from_raw(id as i32)) else {
        return (
            "attention",
            "I couldn’t follow the script. Check its result before retrying.".into(),
        );
    };
    let group = Group(pid);
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap().take(MAX_OUTPUT as u64 + 1);
    let collect = async {
        let feed = async move {
            // A valid early exit can close the pipe before the last comment is read.
            match input.write_all(code.as_bytes()).await {
                Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                    Err("I couldn’t send the whole script.")
                }
                _ => Ok(()),
            }
        };
        let read = async move {
            let mut data = Vec::new();
            output
                .read_to_end(&mut data)
                .await
                .map_err(|_| "I couldn’t read the result.")?;
            if data.len() > MAX_OUTPUT {
                return Err("The script returned more than 16 KiB.");
            }
            Ok(data)
        };
        let (_, data) = tokio::try_join!(feed, read)?;
        let status = child
            .wait()
            .await
            .map_err(|_| "I lost the script’s exit status.")?;
        if !status.success() {
            return Err("The script exited with an error.");
        }
        let invalid = "The script must return plain UTF-8 text.";
        let text = String::from_utf8(data).map_err(|_| invalid)?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
        {
            return Err(invalid);
        }
        Ok(text)
    };
    let result = tokio::select! {
        biased;
        _ = cancel.wait_for(|stop| *stop) => (
            "attention", "Script stopped. Check what ran before you retry.".into()
        ),
        result = timeout(budget, collect) => match result {
            Ok(Ok(text)) => ("complete", text),
            Ok(Err(why)) => ("attention", format!("{why} Check its result before retrying.")),
            Err(_) => ("attention", "The script ran out of time. Check its result before retrying.".into()),
        }
    };
    drop(group);
    let _ = timeout(Duration::from_secs(2), child.wait()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use Agent::{Chad, Sales};
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn put(file: &Path, body: &str) -> Result<()> {
        fs::write(file, format!("#!/bin/sh\n{body}\n"))?;
        fs::set_permissions(file, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn fixture() -> Result<(tempfile::TempDir, PathBuf, Scripts)> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let home = dir.join("profile");
        let scripts = dir.join("scripts");
        let agent = scripts.join("chad");
        for path in [&home, &scripts, &agent] {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        let registry = Scripts::open(Some(scripts), &home)?;
        Ok((temp, agent, registry))
    }

    #[tokio::test]
    async fn a_script_is_scoped_pinned_and_receives_no_user_arguments() -> Result<()> {
        let (_temp, dir, registry) = fixture()?;
        let file = dir.join("stock");
        put(
            &file,
            r#"printf '%s %s %s %s' "$#" "${HOME:-clean}" "${MEESEEKS_HOME:-clean}" "$PWD""#,
        )?;
        assert!(Scripts::default().approvals(Chad).await.is_empty());
        let approved = registry.approvals(Chad).await;
        assert_eq!(approved.len(), 1);
        let digest = approved["stock"].clone();
        let (_keep, rx) = watch::channel(false);
        assert_eq!(
            registry.run(Chad, "stock", &digest, rx.clone()).await,
            ("complete", "0 clean clean /".into())
        );
        assert!(registry.approvals(Sales).await.is_empty());
        assert!(registry.pinned_source(Sales, "stock").is_err());
        for label in [
            "",
            "../chad/stock",
            "./stock",
            "stock;true",
            "stock test",
            "/tmp/stock",
            "stock\n",
            &"a".repeat(49),
        ] {
            assert!(registry.pinned_source(Chad, label).is_err());
        }
        let touched = dir.join("unexpected");
        put(&file, &format!("touch '{}'", touched.display()))?;
        let (status, why) = registry.run(Chad, "stock", &digest, rx).await;
        assert_eq!(status, "failed");
        assert!(why.contains("changed") && !touched.exists());
        Ok(())
    }

    #[tokio::test]
    async fn approval_cannot_bypass_exact_spelling_or_the_list_limit() -> Result<()> {
        let (_temp, dir, registry) = fixture()?;
        put(&dir.join("UNLISTED"), "true")?;
        assert!(registry.pinned_source(Chad, "unlisted").is_err());
        for i in 0..33 {
            put(&dir.join(format!("p{i}")), "true")?;
        }
        assert!(registry.approvals(Chad).await.is_empty());
        assert!(registry.pinned_source(Chad, "p32").is_err());
        Ok(())
    }

    #[test]
    fn reject_links_shared_files_large_programs_and_insecure_locations() -> Result<()> {
        let (temp, dir, registry) = fixture()?;
        let file = dir.join("check");
        put(&file, "exit 0")?;
        symlink(&file, dir.join("link"))?;
        symlink(&dir, dir.parent().unwrap().join("sales"))?;
        assert!(registry.pinned_source(Chad, "link").is_err());
        assert!(registry.pinned_source(Sales, "check").is_err());
        let linked = dir.join("linked");
        fs::hard_link(&file, &linked)?;
        assert!(registry.pinned_source(Chad, "linked").is_err());
        fs::remove_file(linked)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
        assert!(registry.pinned_source(Chad, "check").is_err());
        put(&file, &"a".repeat(MAX_SOURCE as usize))?;
        assert!(registry.pinned_source(Chad, "check").is_err());
        put(&file, "exit 0")?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777))?;
        assert!(registry.pinned_source(Chad, "check").is_err());
        let home = temp.path().canonicalize()?.join("profile");
        assert!(Scripts::open(Some(home.clone()), &home).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn timeouts_cancellation_and_excess_output_stop_the_whole_job() -> Result<()> {
        let (_keep, rx) = watch::channel(false);
        let budget = Duration::from_secs(3);
        for input in [
            "echo PRIVATE;echo PRIVATE >&2;exit 7",
            "printf '\\377'",
            "printf '\\001'",
            "yes stop",
        ] {
            let (status, note) = execute(input, rx.clone(), budget).await;
            assert_eq!(status, "attention");
            assert!(!note.contains("PRIVATE"));
        }
        let early = format!("exit 0\n#{}\n", "a".repeat(60000));
        let (status, text) = execute(&early, rx.clone(), budget).await;
        assert_eq!((status, text), ("complete", String::new()));
        let (status, note) = execute("sleep 30 & wait", rx, Duration::from_millis(120)).await;
        assert_eq!(status, "attention");
        assert!(note.contains("time"));
        let temp = tempfile::tempdir_in("/tmp")?;
        let pipe = temp.path().join("child");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()?
                .success()
        );
        let mut reader = File::from(open(
            &pipe,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let script = format!("(printf x; exec sleep 20) > '{}' & wait", pipe.display());
        let (stop, rx) = watch::channel(false);
        // Wait for the child to hold the pipe. EOF after cancellation proves it exited.
        let stopping = async {
            let mut byte = [0];
            loop {
                if matches!(reader.read(&mut byte), Ok(1)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            stop.send_replace(true);
            while !matches!(reader.read(&mut byte), Ok(0)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let ((status, note), eof) = tokio::join!(
            execute(&script, rx.clone(), Duration::from_secs(10)),
            timeout(Duration::from_secs(8), stopping)
        );
        eof?;
        assert_eq!(status, "attention");
        assert!(note.contains("stopped"));
        assert_eq!(execute("exit 0", rx, budget).await.0, "failed");
        Ok(())
    }
}

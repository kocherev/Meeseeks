use std::io::Write;
use std::process::{Command, Stdio};
use tempfile::tempdir;

#[test]
fn status_and_exit_work_offline_without_starting_a_conversation() {
    let home = tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
        .env("MEESEEKS_HOME", home.path())
        .env("PATH", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\n/status\n/exit\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(output.contains("Chief of Staff"), "{output}");
    assert!(output.contains("No conversation yet"), "{output}");
    assert!(home.path().join("workspace").is_dir());
    assert!(home.path().join("instructions.md").is_file());
}

#[test]
fn a_busy_home_is_left_alone() {
    let home = tempdir().unwrap();
    let path = home.path().join("core.lock");
    let mut lock = std::fs::File::create(&path).unwrap();
    lock.write_all(b"held").unwrap();
    lock.try_lock().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
        .env("MEESEEKS_HOME", home.path())
        .env("PATH", home.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("lock"));
    assert!(!home.path().join("core.db").exists());
    drop(lock);
    assert_eq!(std::fs::read(path).unwrap(), b"held");
}

#[cfg(unix)]
#[test]
fn service_refuses_a_shared_home_and_preserves_unrelated_files() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    let home = tempdir().unwrap();
    let path = home.path();
    let check = |mode, expected: &str| {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
            .env_remove("MEESEEKS_APNS_CONFIG")
            .env_remove("MEESEEKS_HINDSIGHT_CONFIG")
            .env("MEESEEKS_HOME", path)
            .arg("serve")
            .output()
            .unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(expected), "{error}");
    };
    let socket = path.join("core.sock");
    fs::write(&socket, b"preserve").unwrap();
    check(0o755, "private MEESEEKS_HOME");
    assert!(!path.join("core.db").exists());
    check(0o700, "non-service file");
    assert_eq!(fs::read(socket).unwrap(), b"preserve");
}

#[tokio::test]
async fn existing_conversation_keeps_original_runtime_on_upgrade() {
    let home = tempdir().unwrap();
    let path = home.path();
    {
        let db = turso::Builder::new_local(path.join("core.db").to_str().unwrap())
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        db.execute_batch(
            "CREATE TABLE bot(id TEXT PRIMARY KEY,thread_id TEXT NOT NULL);
            INSERT INTO bot VALUES('chief-of-staff','legacy-thread');",
        )
        .await
        .unwrap();
    }
    for _ in 0..2 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
            .env("MEESEEKS_HOME", path)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"/status\n/exit\n")
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("legacy-thread"));
        assert!(!path.join("runtime").exists());
    }
}

#[test]
fn unknown_profile_formats_are_rejected_before_writing_any_profile_data() {
    let home = tempdir().unwrap();
    let marker = home.path().join("PROFILE_FORMAT");
    for format in [b"99\n".as_slice(), b"8.0", b"", b"-1", b"08\n", b"+8\n"] {
        std::fs::write(&marker, format).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
            .env("MEESEEKS_HOME", home.path())
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("profile format"));
        assert_eq!(std::fs::read(&marker).unwrap(), format);
        assert!(!home.path().join("core.db").exists());
        assert!(!home.path().join("instructions.md").exists());
    }
}

#[test]
fn opening_a_format_nine_profile_marks_it_for_linked_jobs() {
    let profile = tempdir().unwrap();
    let marker = profile.path().join("PROFILE_FORMAT");
    std::fs::write(&marker, "9\n").unwrap();
    let binary = env!("CARGO_BIN_EXE_meeseeks");
    let advertised = Command::new(binary)
        .arg("profile-format")
        .env("MEESEEKS_HOME", profile.path())
        .output()
        .unwrap();
    assert!(advertised.status.success());
    let version = std::str::from_utf8(&advertised.stdout).unwrap().trim();
    assert!(
        version.parse::<u32>().unwrap() >= 12,
        "Earlier workers cannot check a queued computer grant or recover its files."
    );
    assert_eq!(std::fs::read(&marker).unwrap(), b"9\n");
    for _ in 0..2 {
        let result = Command::new(binary)
            .env("MEESEEKS_HOME", profile.path())
            .env("PATH", profile.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(std::fs::read(&marker).unwrap(), advertised.stdout);
    }
}

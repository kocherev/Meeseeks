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

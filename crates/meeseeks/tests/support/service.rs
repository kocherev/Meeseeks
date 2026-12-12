use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_meeseeks"));
    cmd.env("MEESEEKS_HOME", home)
        .env("SCENARIO", "service")
        .env("PATH", home)
        .stdin(Stdio::null());
    cmd
}

fn until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "service did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn serve(home: &Path) -> Server {
    let mut server = Server(cli(home).arg("serve").spawn().unwrap());
    until(|| {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "service exited during startup"
        );
        cli(home).arg("status").output().unwrap().status.success()
    });
    server
}

fn run(home: &Path, args: &[&str]) -> String {
    let out = cli(home).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn query(home: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&run(home, args)).unwrap()
}

pub fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let daemon = serve(home);
    let sends = || fs::read_to_string(home.join("sends")).unwrap_or_default();

    // Drop the client immediately after submitting so the response cannot be delivered.
    let mut stream = UnixStream::connect(home.join("core.sock")).unwrap();
    writeln!(
        stream,
        "{}",
        json!({"op":"submit","request":"r1","prompt":"hold"})
    )
    .unwrap();
    drop(stream);
    until(|| sends() == "hold\n");
    assert_eq!(query(home, &["submit", "--id", "r1", "hold"])["id"], 1);
    assert!(
        !cli(home)
            .args(["submit", "--id", "r1", "changed"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(query(home, &["job", "1"])["status"], "running");
    assert!(!cli(home).arg("stop").output().unwrap().status.success());
    let feed = home.join("feed");
    let follower = Server(
        cli(home)
            .args(["events", "1", "--follow"])
            .stdout(fs::File::create(&feed).unwrap())
            .spawn()
            .unwrap(),
    );
    until(|| fs::read_to_string(&feed).unwrap().contains("running"));
    fs::write(home.join("release"), b"").unwrap();
    until(|| query(home, &["job", "1"])["status"] == "complete");
    until(|| fs::read_to_string(&feed).unwrap().contains("complete"));
    drop(follower);
    assert_eq!(
        fs::read_to_string(feed).unwrap(),
        run(home, &["events", "1"])
    );
    assert_eq!(run(home, &["wait", "1"]).trim(), "answered hold");

    assert_eq!(
        query(home, &["submit", "--id", "r2", "interrupted"])["id"],
        2
    );
    until(|| sends() == "hold\ninterrupted\n");
    assert_eq!(
        query(home, &["submit", "--id", "r3", "queued"])["status"],
        "queued"
    );
    drop(daemon);
    let mut restarted = serve(home);
    until(|| query(home, &["job", "3"])["status"] == "complete");
    assert_eq!(query(home, &["job", "2"])["status"], "attention");
    assert_eq!(query(home, &["submit", "--id", "r1", "hold"])["id"], 1);
    assert_eq!(run(home, &["wait", "1"]).trim(), "answered hold");
    assert_eq!(sends(), "hold\ninterrupted\nqueued\n");
    let events = run(home, &["events", "3"]);
    let rows: Vec<Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 6);
    for (n, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], (n + 4) as i64);
    }
    assert_eq!(rows.last().unwrap()["status"], "complete");
    run(home, &["stop"]);
    assert!(!home.join("core.sock").exists());
    assert!(
        home.join("closed").exists(),
        "stop returned before the runtime shut down"
    );
    until(|| restarted.0.try_wait().unwrap().is_some());
}

pub fn turns(mut lines: impl Iterator<Item = std::io::Result<String>>) {
    let home = std::path::PathBuf::from(std::env::var_os("MEESEEKS_HOME").unwrap());
    let mut log = fs::File::options()
        .create(true)
        .append(true)
        .open(home.join("sends"))
        .unwrap();
    while let Some(line) = lines.next() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(request["method"], "turn/start");
        let text = request["params"]["input"][0]["text"].as_str().unwrap();
        writeln!(log, "{text}").unwrap();
        println!(
            "{}",
            json!({"id":request["id"],"result":{"turn":{"id":text}}})
        );
        if text == "interrupted" {
            assert!(lines.next().is_none());
            return;
        }
        if text == "hold" {
            until(|| home.join("release").exists());
        }
        println!(
            "{}",
            json!({"method":"item/completed","params":{"threadId":"thread-A","turnId":text,
            "item":{"id":"answer","type":"agentMessage","text":format!("answered {text}")}}})
        );
        println!(
            "{}",
            json!({"method":"turn/completed","params":{"threadId":"thread-A","turn":{"id":text,"status":"completed"}}})
        );
    }
    fs::write(home.join("closed"), b"").unwrap();
}

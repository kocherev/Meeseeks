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

#[track_caller]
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

fn device_request(home: &Path, device: &str, body: Value, expected: u16) -> Value {
    let pairing: Value =
        serde_json::from_slice(&fs::read(Path::new(device).join("pairing.json")).unwrap()).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let http = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .unix_socket(home.join("device.sock"))
                .build()
                .unwrap();
            let response = http
                .post("http://localhost/v1/request")
                .bearer_auth(pairing["token"].as_str().unwrap())
                .json(&body)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), expected);
            if expected == 200 {
                response.json().await.unwrap()
            } else {
                assert!(response.bytes().await.unwrap().is_empty());
                Value::Null
            }
        })
}

fn reconnect_trials(home: &Path, device: &str) {
    let mut times = Vec::new();
    for n in 1..=100 {
        let prompt = format!("cycle-{n}");
        let queued = query(home, &["device", device, "queue", &prompt]);
        // Lose the acknowledgement before it reaches the local outbox.
        let receipt = device_request(
            home,
            device,
            json!({"op":"submit","request":queued["request"],"prompt":prompt}),
            200,
        );
        let job = 4 + n;
        assert_eq!(receipt["id"], job);
        assert_eq!(
            run(home, &["wait", &job.to_string()]).trim(),
            format!("answered {prompt}")
        );
        let start = Instant::now();
        let sync = query(home, &["device", device, "sync"]);
        times.push(start.elapsed().as_micros());
        assert_eq!(sync, json!({"sent":1,"cursor":3*job}));
        let saved = query(home, &["device", device, "history"]);
        assert_eq!(saved[0]["output"], format!("answered {prompt}\n"));
        assert_eq!(saved[0]["id"], job);
    }
    let sends = fs::read_to_string(home.join("sends")).unwrap();
    assert_eq!(sends.lines().count(), 104);
    times.sort_unstable();
    println!(
        "100 cold CLI reconnects to warm local gateway, 100 unique jobs, zero failures. Sync in microseconds: min {} p50 {} p95 {} max {}",
        times[0], times[49], times[94], times[99]
    );
}

pub fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let daemon = serve(home);
    assert!(
        home.join("device.sock").exists(),
        "Device gateway is missing"
    );
    let a = home.join("a");
    let b = home.join("b");
    let a = a.to_str().unwrap();
    let b = b.to_str().unwrap();
    let paired = query(home, &["pair", a]);
    let id = paired["id"].as_str().unwrap();
    assert_ne!(id, query(home, &["pair", b])["id"]);
    for op in ["stop", "devices", "status"] {
        device_request(home, a, json!({"op":op}), 401);
    }
    for op in ["pair", "revoke"] {
        device_request(home, a, json!({"op":op,"id":id}), 401);
    }
    let devices = query(home, &["devices"]);
    assert_eq!(devices.as_array().unwrap().len(), 2);
    assert_eq!(devices[0], json!({"id":id,"revoked":false}));
    assert!(
        !cli(home)
            .args(["pair", a])
            .output()
            .unwrap()
            .status
            .success()
    );
    let sends = || fs::read_to_string(home.join("sends")).unwrap_or_default();

    // Closing both halves before accept loses macOS peer credentials. Discard
    // the receipt but keep the peer identifiable until the worker has the job.
    let mut stream = UnixStream::connect(home.join("core.sock")).unwrap();
    stream.shutdown(std::net::Shutdown::Read).unwrap();
    writeln!(
        stream,
        "{}",
        json!({"op":"submit","request":"r1","prompt":"hold"})
    )
    .unwrap();
    until(|| {
        let jobs = query(home, &["jobs"]);
        if let Some(status) = jobs[0]["status"].as_str() {
            assert!(
                matches!(status, "queued" | "running"),
                "Unexpected job: {}",
                query(home, &["job", "1"])
            );
        }
        sends() == "hold\n"
    });
    drop(stream);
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
    assert_eq!(query(home, &["device", a, "sync"])["cursor"], 3);
    assert_eq!(query(home, &["device", b, "sync"])["cursor"], 3);
    let mut blocked = Server(
        cli(home)
            .args(["device", a, "follow"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    until(|| query(home, &["status"])["device_waiters"] == 1);
    run(home, &["revoke", id]);
    until(|| blocked.0.try_wait().unwrap().is_some());
    assert!(!blocked.0.wait().unwrap().success());
    device_request(home, a, json!({"op":"job","id":1}), 401);
    device_request(
        home,
        a,
        json!({"op":"submit","request":"r1","prompt":"hold"}),
        401,
    );
    device_request(
        home,
        a,
        json!({"op":"submit","request":"new","prompt":"no"}),
        401,
    );

    assert_eq!(
        query(home, &["submit", "--id", "r2", "interrupted"])["id"],
        2
    );
    until(|| sends() == "hold\ninterrupted\n");
    let observer = home.join("observer");
    let observer = observer.to_str().unwrap();
    run(home, &["pair", observer]);
    let resumed = home.join("resumed");
    let watch = Server(
        cli(home)
            .args(["device", observer, "follow"])
            .stdout(fs::File::create(&resumed).unwrap())
            .spawn()
            .unwrap(),
    );
    until(|| query(home, &["status"])["device_waiters"] == 1);
    // A client can also disappear before authentication. In either delivery
    // order a reconnect with the same ID must produce exactly one job.
    let mut early = UnixStream::connect(home.join("core.sock")).unwrap();
    writeln!(
        early,
        "{}",
        json!({"op":"submit","request":"r3","prompt":"queued"})
    )
    .unwrap();
    drop(early);
    assert_eq!(
        query(home, &["submit", "--id", "r3", "queued"])["status"],
        "queued"
    );
    drop(daemon);
    let queued = query(home, &["device", b, "queue", "offline"]);
    assert!(queued["request"].is_string());
    assert_eq!(
        query(home, &["device", b, "history"])[0]["output"],
        "answered hold\n"
    );
    let mut restarted = serve(home);
    until(|| query(home, &["job", "3"])["status"] == "complete");
    until(|| {
        fs::read_to_string(&resumed)
            .unwrap()
            .contains("\"cursor\":9")
    });
    drop(watch);
    assert_eq!(
        query(home, &["device", observer, "history"])[0]["output"],
        "answered queued\n"
    );
    println!(
        "A waiting client reconnected automatically after a worker crash and cached the next result."
    );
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
    assert!(
        !cli(home)
            .args(["device", a, "sync"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let lost = device_request(
        home,
        b,
        json!({"op":"submit","request":queued["request"],"prompt":"offline"}),
        200,
    );
    assert_eq!(lost["id"], 4);
    assert_eq!(query(home, &["device", b, "sync"])["sent"], 1);
    assert_eq!(run(home, &["wait", "4"]).trim(), "answered offline");
    let saved = query(home, &["device", b, "sync"]);
    assert_eq!(saved["cursor"], 12);
    assert_eq!(saved["sent"], 0);
    assert_eq!(
        query(home, &["device", b, "history"])[0]["output"],
        "answered offline\n"
    );
    assert_eq!(sends(), "hold\ninterrupted\nqueued\noffline\n");
    println!(
        "Two-device recovery, offline queue, lost receipt, authorization and in-flight revocation passed."
    );
    if std::env::var_os("MEESEEKS_STRESS").is_some() {
        reconnect_trials(home, b);
    }
    run(home, &["stop"]);
    assert!(!home.join("core.sock").exists());
    assert!(!home.join("device.sock").exists());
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

use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "computer.rs"]
pub mod computer;
#[path = "continuity.rs"]
mod continuity;
#[path = "conversation_memory.rs"]
mod conversation_memory;
#[path = "delegation.rs"]
mod delegation;
#[path = "library.rs"]
mod library;
#[path = "mcp.rs"]
mod mcp;
#[path = "memory.rs"]
mod memory;
#[path = "reminders.rs"]
mod reminders;
#[path = "agents.rs"]
mod roster_checks;
#[path = "search.rs"]
mod search;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(super::binary());
    cmd.env_remove("MEESEEKS_APNS_CONFIG")
        .env_remove("MEESEEKS_HINDSIGHT_CONFIG")
        .env_remove("MEESEEKS_SCRIPTS")
        .env_remove("MEESEEKS_CONNECTIONS")
        .env("MEESEEKS_HOME", home)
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

fn legacy(home: &Path) {
    // A v7 owner already has a bot table, including before the first Sales message.
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let db=turso::Builder::new_local(home.join("core.db").to_str().unwrap()).build().await.unwrap();
        db.connect().unwrap().execute("CREATE TABLE bot(id TEXT PRIMARY KEY NOT NULL CHECK(id='chief-of-staff'),thread_id TEXT NOT NULL CHECK(length(thread_id)>0))",()).await.unwrap();
    })
}

fn serve(home: &Path) -> Server {
    service_with(home, &["serve"])
}

fn service_with(home: &Path, args: &[&str]) -> Server {
    start(home, cli(home).args(args))
}

fn start(home: &Path, cmd: &mut Command) -> Server {
    let mut server = Server(cmd.spawn().unwrap());
    until(|| {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "service exited during startup"
        );
        cli(home).arg("status").output().unwrap().status.success()
    });
    server
}

fn explicit_endpoint_and_offline_reset() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    let path = |name: &str| home.join(name).to_str().unwrap().to_owned();
    let (invite, phone, pending) = (
        path("one.meeseeks"),
        path("phone"),
        path("pending.meeseeks"),
    );
    let mut server = service_with(
        home,
        &["serve", "--listen", "127.0.0.1:0", "--host", "localhost"],
    );
    let status = query(home, &["status"]);
    assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(status["profile_format"], query(home, &["profile-format"]));
    let bind = format!("127.0.0.1:{}", status["https_port"]);
    run(home, &["invite", &invite]);
    let json: Value = serde_json::from_slice(&fs::read(&invite).unwrap()).unwrap();
    assert_eq!(json["endpoint"]["host"], "localhost");
    run(home, &["join", &invite, &phone]);
    run(home, &["device", &phone, "sync"]);
    run(home, &["invite", &pending]);
    assert!(
        !cli(home)
            .arg("reset-devices")
            .output()
            .unwrap()
            .status
            .success()
    );
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    run(home, &["reset-devices"]);
    let mut server = service_with(home, &["serve", "--listen", &bind, "--host", "localhost"]);
    assert!(
        !cli(home)
            .args(["device", &phone, "sync"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cli(home)
            .args(["join", &pending, &path("other")])
            .output()
            .unwrap()
            .status
            .success()
    );
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!("Explicit HTTPS hostname and offline exclusion of old device credentials passed.");
}

fn app_session() {
    use meeseeks_device::session::{Command as Action, Reaction, Session, Side, Snapshot};
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let mut server = service_with(home, &["serve", "--https", "0"]);
    let port = query(home, &["status"])["https_port"]
        .as_u64()
        .unwrap()
        .to_string();
    let client = |name: &str| {
        let (tx, rx) = std::sync::mpsc::channel();
        let session = Session::start(home.join(name), move |view| {
            let _ = tx.send(view);
        });
        let wait = move |check: fn(&Snapshot) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let snapshot = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("session timed out");
                assert!(
                    snapshot
                        .jobs
                        .iter()
                        .all(|j| j.status != "running" || j.output.is_empty()),
                    "A partial model answer reached a chat client"
                );
                if check(&snapshot) {
                    return snapshot;
                }
            }
        };
        (session, wait)
    };
    let pair = |name: &str| {
        let (session, wait) = client(name);
        let file = home.join(format!("{name}.meeseeks"));
        run(home, &["invite", file.to_str().unwrap()]);
        session
            .send(Action::Pair(fs::read_to_string(file).unwrap()))
            .unwrap();
        wait(|s| s.connected && s.paired);
        (session, wait)
    };
    let (rejected, watch_rejected) = client("invalid");
    watch_rejected(|s| !s.paired);
    let invalid_invite = home.join("invalid.meeseeks");
    run(home, &["invite", invalid_invite.to_str().unwrap()]);
    let mut document: Value = serde_json::from_slice(&fs::read(invalid_invite).unwrap()).unwrap();
    let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    document["endpoint"]["port"] = json!(unused.local_addr().unwrap().port());
    drop(unused);
    rejected.send(Action::Pair(document.to_string())).unwrap();
    let refused = watch_rejected(|s| s.paired || s.notice.is_some());
    assert!(
        !refused.paired,
        "Unreachable servers must never appear paired."
    );
    assert!(!home.join("invalid/device/pairing-v2.json").exists());
    drop(rejected);
    let (mac, wait_mac) = pair("mac");
    let (phone, wait_phone) = pair("phone");
    phone.send(Action::Send("stream".into())).unwrap();
    wait_phone(|s| s.sent.as_deref() == Some("stream"));
    // The CLI can observe a delta. Sync a reaction during that same turn so
    // both app sessions have to process an update before we cancel the job.
    let active = wait_mac(|s| {
        s.jobs.iter().any(|j| j.status == "running")
            && s.activity.as_deref()
                == Some(&[(
                    meeseeks_device::Agent::Chad,
                    meeseeks_device::Activity::Viewing,
                )])
    });
    until(|| {
        device_request(
            home,
            home.join("phone/device").to_str().unwrap(),
            json!({"op":"updates","stream":true,"after":2,"follow":false}),
            200,
        )["live"]["text"]
            == "hello 🌊"
    });
    phone
        .send(Action::React {
            request: active.jobs[0].request.clone(),
            side: Side::User,
            reaction: Some(Reaction::Up),
        })
        .unwrap();
    wait_mac(|s| s.jobs[0].reaction(Side::User) == Some(Reaction::Up));
    mac.send(Action::Cancel(1)).unwrap();
    let stopped = wait_phone(|s| s.jobs[0].status == "failed");
    assert_eq!(stopped.activity, Some(Vec::new()));
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    wait_phone(|s| !s.connected);
    phone.send(Action::Send("offline".into())).unwrap();
    let queued = wait_phone(|s| s.sent.as_deref() == Some("offline"));
    assert_eq!(queued.jobs[1].status, "local");
    let react = |side, reaction| Action::React {
        request: queued.jobs[1].request.clone(),
        side,
        reaction,
    };
    phone.send(react(Side::User, Some(Reaction::Up))).unwrap();
    wait_phone(|s| s.jobs[1].reaction(Side::User) == Some(Reaction::Up));
    phone.send(Action::Logout).unwrap();
    let blocked = wait_phone(|s| s.notice.is_some() || !s.paired);
    assert!(
        blocked.paired && blocked.jobs.len() == 2,
        "A rejected sign-out must keep local work visible."
    );
    drop(phone);
    until(|| {
        fs::File::open(home.join("phone/device/pairing-v2.json"))
            .is_ok_and(|f| f.try_lock().is_ok())
    });
    let (phone, watch) = client("phone");
    let cached = watch(|s| s.paired);
    assert_eq!(cached.jobs[1].prompt, "offline");
    assert_eq!(cached.jobs[1].reaction(Side::User), Some(Reaction::Up));
    let mut server = service_with(home, &["serve", "--https", &port]);
    let final_job = |s: &Snapshot| {
        s.jobs
            .last()
            .is_some_and(|j| j.output.trim() == "answered offline")
    };
    watch(final_job);
    wait_mac(|s| {
        s.jobs.get(1).is_some_and(|job| {
            job.output.trim() == "answered offline"
                && job.reaction(Side::User) == Some(Reaction::Up)
        })
    });
    mac.send(react(Side::Chad, Some(Reaction::Heart))).unwrap();
    watch(|s| s.jobs[1].reaction(Side::Chad) == Some(Reaction::Heart));
    phone
        .send(react(Side::Chad, Some(Reaction::Laugh)))
        .unwrap();
    wait_mac(|s| s.jobs[1].reaction(Side::Chad) == Some(Reaction::Laugh));
    phone.send(react(Side::User, None)).unwrap();
    let cleared = wait_mac(|s| s.jobs[1].reaction(Side::User).is_none());
    assert_eq!(cleared.jobs[1].reaction(Side::Chad), Some(Reaction::Laugh));
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(home.join("sends")).unwrap(),
        "stream\noffline\n"
    );
    phone.send(Action::Logout).unwrap();
    watch(|s| !s.paired);
    assert!(!home.join("phone/device/cache.db").exists());
    let mac_id = query(home, &["devices"])
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["revoked"] == false)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    mac.send(Action::Draft("private unsent draft".into()))
        .unwrap();
    mac.send(Action::Older).unwrap();
    wait_mac(|s| s.draft == "private unsent draft");
    run(home, &["revoke", &mac_id]);
    let denied = wait_mac(|s| s.notice.is_some() || !s.paired);
    assert!(
        !denied.paired && denied.jobs.is_empty(),
        "Revocation must remove the private timeline."
    );
    assert!(!home.join("mac/device/cache.db").exists());
    assert!(!home.join("mac/device/pairing-v2.json").exists());
    let recovery = fs::read_dir(home.join("mac"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("unsent-"))
        .unwrap()
        .path();
    assert_eq!(
        fs::read_to_string(recovery.join("draft.txt")).unwrap(),
        "private unsent draft"
    );
    drop(mac);
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!(
        "Native clients passed two profiles, final replies only, cancellation, offline restart, reconnect, single execution and sign-out."
    );
}

fn live_updates() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let mut server = serve(home);
    let phone = home.join("phone");
    let phone = phone.to_str().unwrap();
    run(home, &["pair", phone]);
    let request = |body| device_request(home, phone, body, 200);
    let submit = |text| request(json!({"op":"submit","request":text,"prompt":text}));
    assert_eq!(submit("stream")["id"], 1);
    let read = |after| request(json!({"op":"updates","stream":true,"after":after,"follow":false}));
    until(|| read(0)["live"]["text"] == "hello 🌊");
    let result = read(0);
    assert_eq!(result["changes"][1]["job"]["status"], "running");
    assert_eq!(result["changes"][1]["job"]["prompt"], "stream");
    assert_eq!(
        request(json!({"op":"updates","stream":true,"after":2,"follow":false,"seen":[1,6]}))["live"]
            ["text"],
        "🌊"
    );
    assert_eq!(submit("queued")["id"], 2);
    request(json!({"op":"cancel","id":2}));
    assert_eq!(query(home, &["job", "2"])["status"], "failed");
    assert_eq!(read(2)["live"]["id"], 1);
    request(json!({"op":"cancel","id":1}));
    until(|| query(home, &["job", "1"])["status"] == "failed");
    assert!(read(0)["live"].is_null());
    assert_eq!(fs::read_to_string(home.join("sends")).unwrap(), "stream\n");
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!(
        "Stream recovery, Unicode boundaries, targeted interruption and queue cancellation passed."
    );
}

fn secure_clients() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let daemon = service_with(home, &["serve", "--https", "0"]);
    let port = query(home, &["status"])["https_port"]
        .as_u64()
        .unwrap()
        .to_string();
    let path = |name: &str| home.join(name).to_str().unwrap().to_owned();
    let (invite, a, b) = (path("invite.meeseeks"), path("phone"), path("mac"));
    run(home, &["invite", &invite]);
    assert_eq!(
        fs::metadata(&invite).unwrap().permissions().mode() & 0o077,
        0
    );
    let paired = query(home, &["join", &invite, &a]);
    assert!(paired["id"].is_string());
    // Recreate a crash after the server consumed the invitation but before the local rename.
    fs::rename(
        home.join("phone/pairing-v2.json"),
        home.join("phone/pairing.pending"),
    )
    .unwrap();
    assert_eq!(query(home, &["device", &a, "sync"])["cursor"], 0);
    assert!(home.join("phone/pairing-v2.json").exists());
    assert!(!home.join("phone/pairing.pending").exists());
    assert!(
        !cli(home)
            .args(["join", &invite, &path("repeat")])
            .output()
            .unwrap()
            .status
            .success()
    );
    let second = path("second.meeseeks");
    run(home, &["invite", &second]);
    run(home, &["join", &second, &b]);
    assert_eq!(query(home, &["devices"]).as_array().unwrap().len(), 2);
    run(home, &["device", &a, "queue", "encrypted"]);
    assert_eq!(query(home, &["device", &a, "sync"])["sent"], 1);
    assert_eq!(run(home, &["wait", "1"]).trim(), "answered encrypted");
    drop(daemon);
    let mut restarted = service_with(home, &["serve", "--https", &port]);
    assert_eq!(query(home, &["device", &b, "sync"])["cursor"], 3);
    assert_eq!(
        query(home, &["device", &b, "history"])[0]["output"],
        "answered encrypted\n"
    );
    let mut blocked = Server(
        cli(home)
            .args(["device", &a, "follow"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    until(|| query(home, &["status"])["device_waiters"] == 1);
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    until(|| blocked.0.try_wait().unwrap().is_some());
    assert!(!blocked.0.wait().unwrap().success());
    run(home, &["device", &b, "logout"]);
    assert!(!home.join("mac/pairing-v2.json").exists());
    assert!(!home.join("mac/cache.db").exists());
    assert!(
        query(home, &["devices"])
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["revoked"] == true)
    );
    run(home, &["stop"]);
    until(|| restarted.0.try_wait().unwrap().is_some());
    println!(
        "HTTPS loopback pairing, invitation replay rejection, crash recovery, revocation and logout passed."
    );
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
    send_request(home, device, body, expected, false)
}

fn send_request(home: &Path, device: &str, body: Value, expected: u16, context: bool) -> Value {
    let pairing: Value =
        serde_json::from_slice(&fs::read(Path::new(device).join("pairing-v2.json")).unwrap())
            .unwrap();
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
            let mut request = http.post("http://localhost/v1/request");
            if context {
                request = request
                    .header("x-meeseeks-agents", "1")
                    .header("x-meeseeks-roster", "1")
                    .header("x-meeseeks-context", "1");
            }
            let response = request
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

fn check_agent_session(home: &Path) {
    use meeseeks_device::{
        Agent,
        session::{Command as Action, Session, Snapshot},
    };
    let parent = home.join("mac");
    fs::create_dir(&parent).unwrap();
    let path = parent.join("device");
    let dir = path.to_str().unwrap();
    run(home, &["pair", dir]);
    // A legacy client would label every response as Chad's. Preserve its cache for upgrade.
    device_request(
        home,
        dir,
        json!({"op":"updates","after":0,"follow":false}),
        426,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let session = Session::start(parent, move |s| {
        let _ = tx.send(s);
    });
    let wait = |check: fn(&Snapshot) -> bool| {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let s = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("agent switch timed out");
            if check(&s) {
                return s;
            }
        }
    };
    let chad = wait(|s| s.connected && s.jobs.len() == 2);
    assert_eq!(chad.agent, Agent::Chad);
    assert_eq!(chad.agents, Agent::ALL);
    assert_eq!(chad.jobs[1].id, Some(5));
    session
        .send(Action::Draft("Private to Chad".into()))
        .unwrap();
    session.send(Action::Select(Agent::Sales)).unwrap();
    let sales = wait(|s| s.selected == Some(Agent::Sales));
    assert!(sales.draft.is_empty());
    assert_eq!(
        sales.jobs.iter().map(|j| j.id.unwrap()).collect::<Vec<_>>(),
        [1, 2, 4]
    );
    session.send(Action::Draft("Sales draft".into())).unwrap();
    session.send(Action::Locate(3)).unwrap();
    let returned = wait(|s| s.located == Some(3));
    assert_eq!(returned.agent, Agent::Chad);
    assert_eq!(returned.draft, "Private to Chad");
    session.send(Action::Locate(999)).unwrap();
    assert_eq!(wait(|s| s.located == Some(999)).agent, Agent::Chad);
    session.send(Action::Locate(4)).unwrap();
    let sales = wait(|s| s.located == Some(4));
    assert_eq!(sales.agent, Agent::Sales);
    assert_eq!(sales.draft, "Sales draft");
    session.send(Action::Send("review".into())).unwrap();
    let delivered = wait(|s| {
        s.jobs.last().is_some_and(|j| {
            j.reply()
                .is_some_and(|r| r.trim() == "sales answered review")
        })
    });
    assert_eq!(delivered.jobs.last().unwrap().id, Some(6));
    session.send(Action::Logout).unwrap();
    wait(|s| !s.paired);
    println!(
        "Paired client scoped both histories, drafts, alert navigation and a direct Sales reply."
    );
}

fn agents() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    legacy(home);
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let mut server = serve(home);
    let sales =
        |key: &str, text: &str| query(home, &["submit", "--agent", "sales", "--id", key, text]);
    let hold = sales("a", "hold");
    assert_eq!(hold["agent"], "sales");
    assert_eq!(hold["id"], 1);
    until(|| home.join("sends-sales").exists());
    assert_eq!(sales("a", "hold")["id"], 1);
    assert!(
        !cli(home)
            .args(["submit", "--id", "a", "hold"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cli(home)
            .args(["submit", "--agent", "unknown", "hello"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(sales("b", "second")["id"], 2);
    let chad = query(home, &["submit", "--id", "c", "second"]);
    assert_eq!(chad["agent"], "chad");
    assert_eq!(chad["id"], 3);
    until(|| query(home, &["job", "3"])["status"] == "complete");
    assert_eq!(query(home, &["job", "2"])["status"], "queued");
    assert_eq!(query(home, &["job", "1"])["status"], "running");
    assert_eq!(run(home, &["wait", "3"]).trim(), "answered second");
    assert!(!cli(home).arg("stop").output().unwrap().status.success());
    fs::write(home.join("release"), b"").unwrap();
    assert_eq!(run(home, &["wait", "2"]).trim(), "sales answered second");
    assert_eq!(query(home, &["job", "1"])["agent"], "sales");
    fs::write(home.join("pause-shutdown"), b"").unwrap();
    let mut stop = cli(home).arg("stop").stdout(Stdio::null()).spawn().unwrap();
    until(|| home.join("closing-sales").exists() && home.join("closing-chad").exists());
    let lock = fs::File::open(home.join("core.lock")).unwrap();
    let held = lock.try_lock().is_err();
    drop(lock);
    fs::remove_file(home.join("pause-shutdown")).unwrap();
    assert!(stop.wait().unwrap().success());
    assert!(
        held,
        "A restart can replace the sockets during runtime shutdown"
    );
    until(|| server.0.try_wait().unwrap().is_some());
    let mut server = serve(home);
    assert_eq!(sales("d", "recall")["id"], 4);
    assert_eq!(query(home, &["submit", "--id", "e", "recall"])["id"], 5);
    assert_eq!(run(home, &["wait", "4"]).trim(), "sales answered recall");
    assert_eq!(run(home, &["wait", "5"]).trim(), "answered recall");
    assert_eq!(
        fs::read_to_string(home.join("sends-sales")).unwrap(),
        "hold\nsecond\nrecall\n"
    );
    assert_eq!(
        fs::read_to_string(home.join("sends")).unwrap(),
        "second\nrecall\n"
    );
    check_agent_session(home);
    let sales_chat = |line: &str| {
        let mut child = cli(home)
            .args(["chat", "--agent", "sales"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{line}\n/exit").unwrap();
        child.wait_with_output().unwrap()
    };
    let other = sales_chat("/show 5");
    assert!(
        !other.status.success() && other.stdout.is_empty(),
        "Chad's response was shown in Sales"
    );
    let rows: Value = serde_json::from_slice(&sales_chat("/jobs").stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 4);
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|job| job["agent"] == "sales")
    );
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 6);
    let controller = home.join("controller");
    let controller = controller.to_str().unwrap();
    run(home, &["pair", controller]);
    assert_eq!(sales("stop-sales", "stream")["id"], 7);
    assert_eq!(query(home, &["submit", "stream"])["id"], 8);
    until(|| {
        ["sends-sales", "sends"].iter().all(|file| {
            fs::read_to_string(home.join(file))
                .unwrap()
                .ends_with("stream\n")
        })
    });
    for id in [7, 8] {
        assert_eq!(query(home, &["job", &id.to_string()])["status"], "running");
        device_request(home, controller, json!({"op":"cancel","id":id}), 200);
        until(|| query(home, &["job", &id.to_string()])["status"] == "failed");
        assert_eq!(
            query(home, &["job", &id.to_string()])["output"],
            "Stopped by you."
        );
    }
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!(
        "Sales and Chad ran concurrently. Both resumed their own threads. Retries ran once, stops affected only the selected job and the profile stayed locked through shutdown."
    );
}

pub fn check() {
    computer::check(false);
    library::check();
    delegation::check();
    continuity::check();
    roster_checks::check();
    roster_checks::chat();
    roster_checks::starter();
    conversation_memory::check();
    reminders::conversation();
    reminders::tasks();
    reminders::scripts();
    reminders::check();
    search::check();
    memory::check();
    memory::offline_questions();
    agents();
    secure_clients();
    explicit_endpoint_and_offline_reset();
    live_updates();
    app_session();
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

pub fn turns(mut lines: impl Iterator<Item = std::io::Result<String>>, thread: &str, sales: bool) {
    let home = std::path::PathBuf::from(std::env::var_os("MEESEEKS_HOME").unwrap());
    if home.join("check-handoffs").exists() {
        return delegation::turns(&home, lines, thread, sales);
    }
    let mut log = fs::File::options()
        .create(true)
        .append(true)
        .open(
            home.join(if let Some(id) = thread.strip_prefix("thread-a") {
                format!("sends-a{id}")
            } else if sales {
                "sends-sales".into()
            } else {
                "sends".into()
            }),
        )
        .unwrap();
    while let Some(line) = lines.next() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(request["method"], "turn/start");
        let structured = request["params"].get("outputSchema").is_some();
        assert_eq!(
            structured,
            thread == "thread-review",
            "Note selection used a private chat thread"
        );
        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
        let selection = request["params"]["outputSchema"]["properties"]["matches"].is_object();
        let memory_turn = format!("memory-{}", log.metadata().unwrap().len());
        let text = if home.join("test-memory").exists() {
            &memory_turn
        } else if matches!(prompt, library::ADD | library::REMOVE | library::DISABLE) {
            "library-owner-change"
        } else if prompt == roster_checks::CREATE {
            "team-create"
        } else if prompt == roster_checks::PROPOSE {
            "team-propose"
        } else if prompt == roster_checks::STARTER {
            "team-starter"
        } else if prompt == "Approve Soul 2" {
            "team-approve"
        } else if prompt == reminders::ASK {
            "stretch"
        } else if prompt.contains("Scheduled task ") && prompt.ends_with("Write the brief.") {
            assert_eq!(prompt.contains("NEW_CHAD_NOTE"), !sales);
            assert_eq!(prompt.contains("NEW_SALES_NOTE"), sales);
            "result"
        } else if selection {
            assert!(structured);
            fs::write(
                home.join(if sales {
                    "context-sales"
                } else {
                    "context-chad"
                }),
                prompt,
            )
            .unwrap();
            "selection"
        } else if prompt.ends_with("market-review") || prompt.ends_with("vantage") {
            fs::write(
                home.join(if sales {
                    "context-sales"
                } else {
                    "context-chad"
                }),
                prompt,
            )
            .unwrap();
            "facts"
        } else {
            prompt
        };
        let answer = if text == "library-hold" {
            "HIDDEN_SKILL_OUTPUT".to_owned()
        } else if selection {
            if prompt.contains("late edit") {
                fs::write(home.join("selecting"), b"").unwrap();
                until(|| home.join("resume-selection").exists());
            }
            if prompt.contains("related but insufficient") {
                json!({"matches":[]}).to_string()
            } else if prompt.contains("unexpected selection") {
                json!({"matches":[1,99],"answer":"PRIVATE"}).to_string()
            } else {
                json!({"matches":[1]}).to_string()
            }
        } else {
            format!("{}answered {text}", if sales { "sales " } else { "" })
        };
        assert_eq!(request["params"]["threadId"], thread);
        writeln!(log, "{text}").unwrap();
        println!(
            "{}",
            json!({"id":request["id"],"result":{"turn":{"id":text}}})
        );
        if home.join("test-memory").exists() {
            conversation_memory::invoke(&home, thread, text, prompt);
        }
        if text.starts_with("library-") {
            library::invoke(&home, thread, text, prompt, sales);
        }
        if text.starts_with("computer-") || text == "result" {
            computer::invoke(&home, thread, text, sales);
        }
        if text.starts_with("history-") {
            continuity::invoke(&home, thread, text);
        }
        if text.starts_with("team-") || text.starts_with("Approve Soul ") {
            roster_checks::invoke(&home, thread, text);
        }
        if matches!(
            text,
            "stretch" | "revoked" | "legacy-chat" | "brief" | "weeklycheck" | "result" | "runtally"
        ) {
            if text == "revoked" {
                fs::write(home.join("ready"), b"").unwrap();
                until(|| home.join("continue").exists());
            }
            reminders::call(&home, thread, text);
            if home.join("lose-reply").exists() {
                fs::write(home.join("committed"), b"").unwrap();
                assert!(lines.next().is_none());
                return;
            }
        }
        if text == "stream" {
            println!(
                "{}",
                json!({"method":"item/started","params":{"threadId":thread,"turnId":text,"item":{"id":"view","type":"imageView","path":"PRIVATE"}}})
            );
            println!(
                "{}",
                json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":text,"itemId":"one","delta":"hello 🌊"}})
            );
        }
        if matches!(
            text,
            "stream"
                | "computer-cancel"
                | "computer-revoke"
                | "computer-disconnect"
                | "computer-role"
        ) {
            let cancel: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
            assert_eq!(cancel["method"], "turn/interrupt");
            assert_eq!(cancel["params"]["turnId"], text);
            println!("{}", json!({"id":cancel["id"],"result":{}}));
            println!(
                "{}",
                json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":text,"status":"interrupted"}}})
            );
            continue;
        }
        if text == "computer-end" {
            until(|| home.join("allow-end").exists());
        }
        if matches!(text, "interrupted" | "computer-crash") {
            assert!(lines.next().is_none());
            return;
        }
        if text == "hold" {
            until(|| home.join("release").exists());
        }
        if text == "offline" {
            // Both devices must recover only the final answer, even after progress and a delta.
            println!(
                "{}",
                json!({"method":"item/completed","params":{"threadId":thread,"turnId":text,
                "item":{"id":"progress","type":"agentMessage","phase":"commentary","text":"Checking"}}})
            );
            println!(
                "{}",
                json!({"method":"item/agentMessage/delta","params":{"threadId":thread,
                "turnId":text,"itemId":"answer","delta":"answered "}})
            );
        }
        println!(
            "{}",
            json!({"method":"item/completed","params":{"threadId":thread,"turnId":text,
            "item":{"id":"answer","type":"agentMessage","text":answer}}})
        );
        println!(
            "{}",
            json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":text,"status":"completed"}}})
        );
    }
    if home.join("pause-shutdown").exists() {
        fs::write(
            home.join(if sales {
                "closing-sales"
            } else {
                "closing-chad"
            }),
            b"",
        )
        .unwrap();
        until(|| !home.join("pause-shutdown").exists());
    }
    fs::write(home.join("closed"), b"").unwrap();
}

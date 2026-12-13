use super::*;

pub(super) const ASK: &str = "Remind me in ten minutes to stretch.";

pub(super) fn conversation() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let server = serve(home);
    run(home, &["submit", "hello"]);
    run(home, &["wait", "1"]);
    drop(server);
    // An existing profile has a conversation but no record of tool instructions.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let db = turso::Builder::new_local(home.join("core.db").to_str().unwrap())
                .build()
                .await
                .unwrap();
            db.connect()
                .unwrap()
                .execute("DROP TABLE thread_policy", ())
                .await
                .unwrap();
        });
    fs::write(home.join("upgrade"), b"").unwrap();
    let server = serve(home);
    run(home, &["submit", "--id", "timer", ASK]);
    run(home, &["wait", "2"]);
    assert_eq!(query(home, &["status"])["reminders"]["enabled"], 1);
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 2);
    assert!(!home.join("upgrade").exists());
    drop(server);
    let server = serve(home);
    let device = home.join("phone");
    let dir = device.to_str().unwrap();
    let paired = query(home, &["pair", dir]);
    device_request(
        home,
        dir,
        json!({"op":"reminder_tool","thread":"thread-A","turn":"stretch","arguments":{"action":"list"}}),
        401,
    );
    device_request(
        home,
        dir,
        json!({"op":"submit","prompt":"legacy-chat","request":"old"}),
        200,
    );
    run(home, &["wait", "3"]);
    run(home, &["device", dir, "queue", "revoked"]);
    run(home, &["device", dir, "sync"]);
    until(|| home.join("ready").exists());
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    fs::write(home.join("continue"), b"").unwrap();
    run(home, &["wait", "4"]);
    assert_eq!(query(home, &["status"])["reminders"]["enabled"], 1);

    // Two intentional requests may have the same text. Lose the second reply
    // after the tool commits, then replay its client receipt across a crash.
    fs::write(home.join("lose-reply"), b"").unwrap();
    let second = ["submit", "--id", "again", ASK];
    let accepted = query(home, &second);
    until(|| home.join("committed").exists());
    drop(server);
    let _server = serve(home);
    let recovered = query(home, &second);
    assert_eq!(accepted["id"], recovered["id"]);
    assert_eq!(recovered["status"], "complete");
    assert!(run(home, &["wait", "5"]).contains("Reminder 5 set"));
    assert_eq!(query(home, &["status"])["reminders"]["enabled"], 2);
    assert_eq!(
        fs::read_to_string(home.join("sends"))
            .unwrap()
            .lines()
            .filter(|s| *s == "stretch")
            .count(),
        2
    );
    println!(
        "Resumed an existing chat. One saved timer, one reply. Rejected wrong turns, forged agents, old messages and a revoked device."
    );
}

// Exercise the actual Rust stdio server, with host metadata separate from arguments.
pub(super) fn call(home: &Path, thread: &str, turn: &str) {
    use std::io::{BufRead, BufReader};
    let mut child = cli(home)
        .arg("reminder-mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut seq = 0;
    let mut rpc = |method: &str, params: Value| {
        seq += 1;
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if method != "notifications/initialized" {
            msg["id"] = json!(seq);
        }
        writeln!(input, "{msg}").unwrap();
        if msg["id"].is_null() {
            return Value::Null;
        }
        let response: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], seq);
        assert!(response["error"].is_null(), "{response}");
        response["result"].clone()
    };
    rpc(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    rpc("notifications/initialized", json!({}));
    let info = rpc("tools/list", json!({}));
    assert_eq!(info["tools"].as_array().unwrap().len(), 1);
    assert_eq!(info["tools"][0]["name"], "reminders");
    let create = match turn {
        "runtally" => json!({"action":"script","script":"tally","when":"in 10m"}),
        "brief" => json!({"action":"task","when":"in 10m","message":"Write the brief."}),
        "weeklycheck" => {
            json!({"action":"task","when":"cron 0 8 * * 5 America/New_York","message":"Write the weekly brief."})
        }
        _ => json!({"action":"create","when":"in 10m","message":"Stretch"}),
    };
    let mut invoke = |thread: &str, turn: &str, args: &Value| {
        rpc(
            "tools/call",
            json!({
                "name":"reminders","arguments":args,
                "_meta":{"threadId":thread,"x-codex-turn-metadata":{"thread_id":thread,"turn_id":turn}}
            }),
        )
    };
    assert_eq!(invoke(thread, "late", &create)["isError"], true);
    assert_eq!(invoke("another", turn, &create)["isError"], true);
    let mut forged = create.clone();
    forged["agent"] = json!("sales");
    assert_eq!(invoke(thread, turn, &forged)["isError"], true);
    if turn == "runtally" {
        let listing = invoke(thread, turn, &json!({"action":"list"}));
        assert!(
            listing["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Approved scripts here · tally")
        );
        let bad = invoke(
            thread,
            turn,
            &json!({"action":"script","script":"missing","when":"in 10m"}),
        );
        assert_eq!(bad["isError"], true);
    }
    let first = invoke(thread, turn, &create);
    if matches!(turn, "stretch" | "brief" | "weeklycheck" | "runtally") {
        assert_ne!(first["isError"], true);
        assert!(
            first["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("set")
        );
        assert_eq!(invoke(thread, turn, &create), first);
    } else {
        assert_eq!(first["isError"], true);
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

// Generate real tool calls with the same process boundary as a Codex turn.
// A stopped server lets us move the deadlines without depending on test speed.
pub(super) fn tasks() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let server = serve(home);
    let phone = home.join("phone");
    let dir = phone.to_str().unwrap();
    let owner = query(home, &["pair", dir]);
    run(home, &["device", dir, "sync"]);
    run(
        home,
        &["device", dir, "queue", "--agent", "sales", "weeklycheck"],
    );
    run(home, &["device", dir, "sync"]);
    run(home, &["wait", "1"]);
    run(home, &["submit", "brief"]);
    run(home, &["wait", "2"]);
    run(home, &["submit", "--agent", "sales", "brief"]);
    run(home, &["wait", "3"]);
    run(home, &["submit", "--id", "lost-grant", "weeklycheck"]);
    run(home, &["wait", "4"]);
    assert_eq!(query(home, &["status"])["reminders"]["enabled"], 4);
    memory::put(home, "chad", "brief", "NEW_CHAD_NOTE");
    memory::put(home, "sales", "brief", "NEW_SALES_NOTE");
    run(home, &["revoke", owner["id"].as_str().unwrap()]);
    drop(server);
    due_now(home);
    let server = serve(home);
    until(|| {
        let jobs = query(home, &["jobs"]);
        let rows = jobs.as_array().unwrap();
        rows.len() == 8
            && rows.iter().all(|job| {
                matches!(
                    job["status"].as_str(),
                    Some("complete" | "failed" | "attention")
                )
            })
    });
    let jobs = query(home, &["jobs"]);
    let mut completed = vec![];
    let mut revoked = 0;
    let mut lost = 0;
    for item in jobs
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| j["request"].as_str().unwrap().starts_with("reminder:task:"))
    {
        let job = query(home, &["job", &item["id"].to_string()]);
        let output = job["output"].as_str().unwrap().trim();
        if job["status"] == "attention" {
            assert_eq!(job["agent"], "chad");
            assert!(output.contains("permission"));
            lost += 1;
        } else if job["status"] == "failed" {
            assert_eq!(job["agent"], "sales");
            assert!(output.contains("no longer paired"));
            revoked += 1;
        } else {
            assert_eq!(
                output,
                if job["agent"] == "sales" {
                    "sales answered result"
                } else {
                    "answered result"
                }
            );
            completed.push(job["agent"].as_str().unwrap().to_owned());
        }
    }
    completed.sort();
    assert_eq!(completed, ["chad", "sales"]);
    assert_eq!((revoked, lost), (1, 1));
    assert_eq!(
        query(home, &["status"])["reminders"],
        json!({"enabled":0,"paused":2})
    );
    drop(server);
    let _server = serve(home);
    assert_eq!(query(home, &["jobs"]), jobs);
    for log in ["sends", "sends-sales"] {
        assert_eq!(
            fs::read_to_string(home.join(log))
                .unwrap()
                .lines()
                .filter(|s| *s == "result")
                .count(),
            1
        );
    }
    println!(
        "Each agent completed one due turn in its own thread. No recursive call, replay or use of a revoked device."
    );
}

pub(super) fn scripts() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let owner = tempfile::tempdir().unwrap();
    let root = owner.path().canonicalize().unwrap();
    for path in [home, &root] {
        fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    }
    for (agent, body) in [("chad", "echo two"), ("sales", "echo three")] {
        let dir = root.join(agent);
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        let script = dir.join("tally");
        fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(script, Permissions::from_mode(0o700)).unwrap();
    }
    let service = || start(home, cli(home).env("MEESEEKS_SCRIPTS", &root).arg("serve"));
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let server = service();
    run(home, &["submit", "runtally"]);
    run(home, &["wait", "1"]);
    run(home, &["submit", "--agent", "sales", "runtally"]);
    run(home, &["wait", "2"]);
    assert_eq!(query(home, &["status"])["reminders"]["enabled"], 2);
    drop(server);
    due_now(home);
    fs::remove_file(home.join("codex")).unwrap();
    fs::write(root.join("sales/tally"), "#!/bin/sh\necho replaced\n").unwrap();
    let server = service();
    until(|| {
        let jobs = query(home, &["jobs"]);
        let rows = jobs.as_array().unwrap();
        rows.len() == 4
            && rows.iter().all(|job| {
                matches!(
                    job["status"].as_str(),
                    Some("complete" | "failed" | "attention")
                )
            })
    });
    for id in ["3", "4"] {
        let job = query(home, &["job", id]);
        assert!(
            job["request"]
                .as_str()
                .unwrap()
                .starts_with("reminder:task:script:")
        );
        if job["agent"] == "chad" {
            assert_eq!(job["status"], "complete");
            assert_eq!(job["output"], "two\n");
        } else {
            assert_eq!(job["agent"], "sales");
            assert_eq!(job["status"], "failed");
            assert!(job["output"].as_str().unwrap().contains("changed"));
        }
    }
    assert_eq!(
        query(home, &["status"])["reminders"],
        json!({"enabled":0,"paused":1})
    );
    drop(server);
    let _restart = service();
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 4);
    for log in ["sends", "sends-sales"] {
        assert_eq!(fs::read_to_string(home.join(log)).unwrap(), "runtally\n");
    }
    println!(
        "No Codex at the deadline. The approved program ran once. A changed program stayed on hold."
    );
}

fn due_now(home: &Path) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let db = turso::Builder::new_local(home.join("core.db").to_str().unwrap())
                .build()
                .await
                .unwrap();
            db.connect()
                .unwrap()
                .execute_batch("UPDATE reminders SET due=1000;
                    UPDATE reminder_actions SET tasks=0 WHERE job=(SELECT id FROM jobs WHERE request='lost-grant');")
                .await
                .unwrap();
        });
}

pub(super) fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    let server = serve(home);
    let status = query(home, &["status"]);
    assert_eq!(status["reminders"], json!({"enabled":0,"paused":0}));
    assert_eq!(
        status["memory"],
        json!({"configured":false, "chat_queries":false})
    );
    let clients = [home.join("mac"), home.join("phone")];
    let [mac, phone] = clients.each_ref().map(|dir| dir.to_str().unwrap());
    for dir in [mac, phone] {
        run(home, &["pair", dir]);
        run(home, &["device", dir, "sync"]);
    }
    for flag in [false, true] {
        device_request(
            home,
            phone,
            json!({
                "op":"submit","request":"wrong-command","prompt":"hello","reminder":flag
            }),
            400,
        );
    }
    drop(server);

    let prompt = "/remind in 2s Check the kettle";
    let queued = query(
        home,
        &["device", phone, "queue", "--agent", "sales", prompt],
    );
    let request = queued["request"].as_str().unwrap();
    let server = serve(home);
    assert_eq!(query(home, &["device", phone, "sync"])["sent"], 1);
    let receipt = || {
        query(
            home,
            &["submit", "--agent", "sales", "--id", request, prompt],
        )
    };
    let first = receipt();
    assert_eq!(first["status"], "complete");
    assert_eq!(first["id"], 1);
    assert!(
        query(home, &["job", "1"])["output"]
            .as_str()
            .unwrap()
            .contains("Reminder 1")
    );
    drop(server);

    let server = serve(home);
    until(|| query(home, &["jobs"]).as_array().unwrap().len() == 2);
    drop(server);
    let _server = serve(home);
    assert_eq!(first, receipt());
    let mut snapshots = Vec::new();
    for device in [phone, mac] {
        assert_eq!(query(home, &["device", device, "sync"])["sent"], 0);
        let history = query(home, &["device", device, "history", "--agent", "sales"]);
        assert_eq!(history.as_array().unwrap().len(), 2);
        assert_eq!(history[0]["output"], "Reminder · Check the kettle");
        assert_eq!(query(home, &["device", device, "history"]), json!([]));
        snapshots.push(history);
    }
    assert_eq!(snapshots[0], snapshots[1]);
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 2);
    println!(
        "One offline reminder survived two restarts, a retry and sync to both clients without Codex."
    );
}

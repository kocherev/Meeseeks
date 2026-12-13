//! The ordinary restart test uses no worker. Only the explicit guest check runs scripts.
use super::*;
use meeseeks_device::{
    Agent::{self, Chad, Sales},
    computer::{Confirmation, Operation, Query},
};

struct Owner<'a> {
    home: &'a Path,
    phone: &'a str,
    revision: i64,
}

impl Owner<'_> {
    fn send(&self, request: Value) -> Value {
        send_request(self.home, self.phone, request, 200, true)
    }

    fn inspect(&self, agent: Agent, operation: Operation) -> Value {
        let query = Query {
            request: "inspect".into(),
            agent,
            operation,
        };
        let request = serde_json::to_value(query.to_request().unwrap()).unwrap();
        let confirmation: Confirmation = serde_json::from_value(self.send(request)).unwrap();
        serde_json::to_value(confirmation.verify(&query).unwrap()).unwrap()["data"].take()
    }

    fn audit(&self, agent: Agent) -> Value {
        self.inspect(agent, Operation::Audit { limit: 20 })
    }

    fn ask(&self, agent: Agent, text: &str) -> i64 {
        let version = if text == "computer-old" { 4 } else { 5 };
        let mut context = json!({"version":version,"capability_revision":self.revision});
        if agent == Chad {
            context["roster_revision"] = json!(1);
        }
        self.send(
            json!({"op":"submit","request":text,"prompt":text,"agent":agent,
            "reminder_tools":true,"agent_tools":if agent==Chad {2}else{0},"context":context}),
        )["id"]
            .as_i64()
            .unwrap()
    }

    fn complete(&self, agent: Agent, text: &str) {
        let job = self.ask(agent, text).to_string();
        let answer = run(self.home, &["wait", &job]);
        assert!(answer.contains(&format!("answered {text}")), "{answer}");
    }

    fn saved_files(&self) {
        for (agent, text) in [(Chad, "alpha"), (Sales, "beta")] {
            let saved = self.inspect(
                agent,
                Operation::Read {
                    name: "note".into(),
                },
            );
            assert_eq!(saved, json!({"name":"note","text":text}));
            assert_eq!(
                query(self.home, &["computer", "read", agent.id(), "note"]),
                saved
            );
            let status = self.inspect(agent, Operation::Status);
            assert_eq!(status["status"]["revision"], 1);
            assert_eq!(
                status["status"]["files"],
                json!([{"name":"note","bytes":text.len()}])
            );
            assert_eq!(status["status"]["last"], self.audit(agent)[0]);
        }
    }
}

fn stop(home: &Path, mut server: Server) {
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
}

pub fn check(available: bool) {
    let temp = memory::profile();
    let home = temp.path();
    // A forced exit skips Turso's temporary database cleanup. Match the
    // service's PrivateTmp lifetime without putting scratch files in the profile.
    let scratch = tempfile::tempdir().unwrap();
    let server = start(home, cli(home).env("TMPDIR", scratch.path()).arg("serve"));
    let device = home.join("phone");
    let phone = device.to_str().unwrap();
    run(home, &["pair", phone]);
    let owner = Owner {
        home,
        phone,
        revision: query(home, &["memory", "settings", "chad"])["context_revision"]
            .as_i64()
            .unwrap(),
    };
    let op = json!({"op":"computer_owner","request":"info","agent":"chad","operation":{"kind":"status"}});
    let expected = json!({"available":available,"status":{"revision":0,"files":[],"last":null}});
    assert_eq!(owner.inspect(Chad, Operation::Status), expected);
    assert_eq!(query(home, &["computer", "status", "chad"]), expected);
    device_request(home, phone, op.clone(), 426);
    send_request(
        home,
        phone,
        json!({"op":"computer_tool","thread":"thread-A","turn":"computer-old","arguments":{"action":"status"}}),
        401,
        true,
    );
    owner.complete(Chad, "computer-old");
    assert_eq!(owner.audit(Chad), json!([]));
    if !available {
        owner.complete(Chad, "computer-offline");
        assert_eq!(owner.inspect(Chad, Operation::Status), expected);
        assert_eq!(owner.audit(Chad), json!([]));
        stop(home, server);
        assert!(fs::read_dir(scratch.path()).unwrap().next().is_none());
        println!("No worker, no reservation and no fallback passed.");
        return;
    }

    owner.complete(Chad, "computer-long");
    owner.complete(Sales, "computer-sales");
    owner.complete(Chad, "computer-failed");
    owner.complete(Chad, "computer-invalid");
    owner.saved_files();
    let audit = owner.audit(Chad);
    assert_eq!(audit[0]["phase"], "uncertain");
    assert_eq!(audit[1]["phase"], "failed");
    assert_eq!(audit[1]["status"], 7);
    assert_eq!(audit[2]["phase"], "committed");
    assert_eq!(audit.as_array().unwrap().len(), 3);
    assert_eq!(owner.audit(Sales).as_array().unwrap().len(), 1);

    let second = home.join("tablet");
    let tablet = second.to_str().unwrap();
    let paired = query(home, &["pair", tablet]);
    let other = Owner {
        phone: tablet,
        ..owner
    };
    for text in ["computer-cancel", "computer-revoke", "computer-disconnect"] {
        let sender = if text == "computer-revoke" {
            &other
        } else {
            &owner
        };
        let (job, stream) = active(&server, sender, text);
        match text {
            "computer-cancel" => {
                assert_eq!(
                    owner.send(json!({"op":"cancel","id":job}))["stopping"],
                    true
                );
            }
            "computer-revoke" => {
                run(home, &["revoke", paired["id"].as_str().unwrap()]);
                send_request(home, tablet, op.clone(), 401, true);
            }
            _ => drop(stream),
        }
        until(|| owner.audit(Chad)[0]["phase"] == "cancelled");
        if text == "computer-disconnect" {
            assert_eq!(query(home, &["job", &job.to_string()])["status"], "running");
        }
        if text != "computer-cancel" {
            owner.send(json!({"op":"cancel","id":job}));
        }
        until(|| query(home, &["job", &job.to_string()])["status"] == "failed");
        until(|| !has_child(server.0.id()));
        assert_eq!(owner.audit(Chad)[0]["job"], job);
    }
    let (job, stream) = active(&server, &owner, "computer-crash");
    drop(server);
    drop(stream);
    scratch.close().unwrap();
    let restarted = serve(home);
    assert_eq!(
        query(home, &["job", &job.to_string()])["status"],
        "attention"
    );
    assert_eq!(owner.ask(Chad, "computer-crash"), job);
    owner.complete(Chad, "computer-reopen");
    let held = owner.audit(Chad);
    assert_eq!(held[0]["job"], job);
    assert_eq!(held[0]["phase"], "uncertain");
    assert_eq!(
        owner.inspect(Chad, Operation::Status)["status"]["last"],
        held[0]
    );
    assert_eq!(held.as_array().unwrap().len(), 7);
    assert_eq!(held, query(home, &["computer", "audit", "chad"]));
    owner.saved_files();

    for text in ["computer-end", "computer-role"] {
        let (job, stream) = active(&restarted, &owner, text);
        if text == "computer-end" {
            fs::write(home.join("allow-end"), b"").unwrap();
        } else {
            roster_checks::apply(
                home,
                "promote",
                1,
                json!({"action":"set_main","id":"sales"}),
            );
        }
        until(|| owner.audit(Chad)[0]["phase"] == "cancelled");
        assert_eq!(owner.audit(Chad)[0]["job"], job);
        let expected = if text == "computer-role" {
            owner.send(json!({"op":"cancel","id":job}));
            "failed"
        } else {
            "complete"
        };
        until(|| query(home, &["job", &job.to_string()])["status"] == expected);
        until(|| !has_child(restarted.0.id()));
        drop(stream);
        owner.saved_files();
    }
    stop(home, restarted);
    println!(
        "Computer grant, isolated files, long run, cancellation, revocation, lost IPC and crash recovery passed."
    );
}

// A reservation alone does not prove the guest has started the workload.
fn has_child(pid: u32) -> bool {
    let suffix = format!("-{pid}-{}.service", rustix::process::getuid().as_raw());
    fs::read_dir("/sys/fs/cgroup/system.slice")
        .unwrap()
        .any(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("meeseeks-computer@")
                && name.ends_with(&suffix)
                && fs::read_to_string(entry.path().join("pids.current"))
                    .is_ok_and(|count| count.trim().parse::<u32>().unwrap() > 1)
        })
}

fn active(server: &Server, owner: &Owner<'_>, turn: &str) -> (i64, UnixStream) {
    let job = owner.ask(Chad, turn);
    until(|| owner.home.join(turn).exists());
    let mut stream = UnixStream::connect(owner.home.join("core.sock")).unwrap();
    writeln!(stream,"{}",json!({"op":"computer_tool","thread":"thread-A","turn":turn,
        "arguments":{"action":"run","expected_revision":1,"script":"busybox sleep 6; printf late > note"}})).unwrap();
    until(|| has_child(server.0.id()));
    let pending = owner.audit(Chad);
    assert_eq!(pending[0]["job"], job);
    assert_eq!(pending[0]["phase"], "running");
    (job, stream)
}

pub(super) fn invoke(home: &Path, thread: &str, turn: &str, sales: bool) {
    let mut client = if sales {
        mcp::Client::start(
            home,
            "reminder-mcp",
            &["reminders", "memory", "history", "library", "computer"],
        )
    } else {
        mcp::Client::start(
            home,
            "owner-mcp",
            &[
                "reminders",
                "agents",
                "memory",
                "history",
                "delegate",
                "library",
                "computer",
            ],
        )
    };
    let mut call = |args: Value, success: bool| {
        let result = client.invoke("computer", thread, turn, &args);
        assert_eq!(result["isError"] == true, !success, "{result}");
        let body = result["content"][0]["text"].as_str().unwrap();
        assert!(!body.is_empty());
        if success {
            serde_json::from_str::<Value>(body).unwrap()
        } else {
            serde_json::from_str::<Value>(body).unwrap_or_else(|_| Value::String(body.to_owned()))
        }
    };
    let info = json!({"action":"status"});
    let read = json!({"action":"read","name":"note"});
    let script = |revision: i64, script: &str| json!({"action":"run","expected_revision":revision,"script":script});
    let denied = script(0, "printf forbidden > note");
    match turn {
        "computer-old" | "result" => {
            call(info, false);
            call(denied, false);
        }
        "computer-offline" => {
            assert_eq!(call(info.clone(), true)["available"], false);
            assert!(call(denied, false).is_string());
            for _ in 2..8 {
                assert_eq!(call(info.clone(), true)["available"], false);
            }
            call(info, false);
        }
        "computer-long" | "computer-sales" => {
            let status = call(info, true);
            assert_eq!(status["available"], true);
            assert_eq!(status["status"]["revision"], 0);
            assert_eq!(status["status"]["files"], json!([]));
            let forged = call(json!({"action":"read","name":"note","agent":"chad"}), false);
            assert!(!forged.to_string().contains("alpha"));
            let cmd = if sales {
                "printf beta > note; printf saved"
            } else {
                "busybox sleep 6; printf alpha > note; printf saved"
            };
            let request = script(0, cmd);
            let start = Instant::now();
            let saved = call(request.clone(), true);
            if !sales {
                assert!(start.elapsed() > Duration::from_secs(5));
            }
            assert_eq!(saved["receipt"]["phase"], "committed");
            assert_eq!(saved["receipt"]["revision"], 1);
            assert_eq!(saved["stdout"], "saved");
            let replay = call(request, true);
            assert_eq!(replay["replayed"], true);
            assert_eq!(replay["receipt"], saved["receipt"]);
            call(script(1, "printf again > note"), false);
            assert_eq!(
                call(read, true)["text"],
                if sales { "beta" } else { "alpha" }
            );
        }
        "computer-failed" => {
            let result = call(
                script(1, "printf changed > note; printf diagnostic >&2; exit 7"),
                false,
            );
            assert_eq!(result["receipt"]["status"], 7);
            assert_eq!(result["stderr"], "diagnostic");
            assert_eq!(call(read, true)["text"], "alpha");
        }
        "computer-invalid" => {
            call(script(1, "busybox mkdir invalid"), false);
        }
        "computer-reopen" => {
            assert_eq!(call(read, true)["text"], "alpha");
            // The owner can inspect prior receipts. A fresh model turn sees only its own.
            let status = call(info, true);
            assert_eq!(status["status"]["last"], Value::Null);
            assert_eq!(status["status"]["revision"], 1);
        }
        "computer-cancel"
        | "computer-revoke"
        | "computer-disconnect"
        | "computer-crash"
        | "computer-end"
        | "computer-role" => {
            assert_eq!(call(info, true)["status"]["revision"], 1);
            fs::write(home.join(turn), b"").unwrap();
        }
        _ => panic!("Unexpected computer fixture"),
    }
    client.close();
}

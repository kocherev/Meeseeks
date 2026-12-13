use super::*;

pub(super) fn check() {
    permissions();
    complete();
    custom_team();
    denied();
    interrupted();
    restart();
}

fn permissions() {
    let temp = memory::profile();
    let home = temp.path();
    let _server = serve(home);
    let dir = home.join("phone");
    let device = dir.to_str().unwrap();
    run(home, &["pair", device]);
    let settings = query(home, &["memory", "settings", "chad"]);
    assert_eq!(
        settings["context_version"],
        meeseeks_device::context::VERSION
    );
    for context in [
        Value::Null,
        json!({"version":2,"roster_revision":1}),
        json!({"version":3}),
        json!({"version":3,"roster_revision":0}),
    ] {
        send_request(
            home,
            device,
            json!({
                "op":"submit","request":"bad","prompt":"Ask Sales to compare A and B",
                "reminder_tools":true,"agent_tools":2,"context":context
            }),
            400,
            true,
        );
    }
    assert_eq!(query(home, &["jobs"]), json!([]));
    send_request(
        home,
        device,
        json!({"op":"delegation_tool","thread":"thread-A","turn":"turn","arguments":{"agent":"sales"}}),
        401,
        true,
    );
}

fn profile() -> tempfile::TempDir {
    let temp = memory::profile();
    fs::write(temp.path().join("check-handoffs"), b"").unwrap();
    temp
}

fn job(home: &Path, id: i64) -> Value {
    query(home, &["job", &id.to_string()])
}

fn denied() {
    let temp = profile();
    let home = temp.path();
    let _server = serve(home);
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    let prompt = "Ask Sales to check the quote.";
    for (id, agent, level, context) in [
        ("prior", "chad", 1, json!({"version":2})),
        ("legacy", "chad", 0, Value::Null),
        (
            "other",
            "sales",
            2,
            json!({"version":3,"roster_revision":1}),
        ),
        ("stale", "chad", 2, json!({"version":3,"roster_revision":2})),
    ] {
        let input = json!({"op":"submit","request":id,"agent":agent,"prompt":prompt,
            "reminder_tools":true,"agent_tools":level,"context":context});
        let source = send_request(home, phone, input, 200, true);
        assert_eq!(
            run(home, &["wait", &source["id"].to_string()]).trim(),
            "Declined"
        );
    }
    run(home, &["device", phone, "sync"]);
    run(home, &["device", phone, "queue", prompt]);
    send_request(
        home,
        phone,
        json!({"op":"roster_edit","request":"new-role","expected_revision":1,
        "action":{"action":"edit","id":"sales","role":"New role"}}),
        200,
        true,
    );
    run(home, &["device", phone, "sync"]);
    assert_eq!(run(home, &["wait", "5"]).trim(), "Declined");
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 5);
    assert!(!home.join("spends").exists());
}

fn interrupted() {
    for (action, stage, stopped) in [
        ("cancel", "source", 2),
        ("unpair", "peer", 2),
        ("role", "review", 3),
        ("edit", "peer", 2),
        ("archive", "peer", 2),
        ("cancel", "review", 3),
        ("cancel", "opening", 2),
        ("cancel", "accepting", 2),
    ] {
        let temp = profile();
        let home = temp.path();
        let _server = serve(home);
        let dir = home.join("phone");
        let phone = dir.to_str().unwrap();
        let owner = query(home, &["pair", phone]);
        let prompt = format!("Ask Sales to pause {stage}");
        if stage == "opening" {
            fs::write(home.join("pause-opening"), b"").unwrap();
        }
        run(home, &["device", phone, "sync"]);
        run(home, &["device", phone, "queue", &prompt]);
        run(home, &["device", phone, "sync"]);
        until(|| home.join("paused").exists());
        let view = send_request(
            home,
            phone,
            json!({"op":"updates","after":0,"follow":false,"stream":true,"seen":null}),
            200,
            true,
        );
        assert!(!view.to_string().contains("UNVERIFIED"));
        assert!(!view.to_string().contains("untrusted data"));
        let mut expected_jobs = stopped as usize;
        if action == "unpair" {
            // A pending peer must not hold the main agent's direct queue.
            run(home, &["submit", "ordinary"]);
            until(|| job(home, 3)["status"] == "complete");
            assert_eq!(job(home, 3)["output"], "ordinary\n");
            expected_jobs += 1;
        }
        let edit = |action: Value, status| {
            send_request(
                home,
                phone,
                json!({"op":"roster_edit","request":"change",
            "expected_revision":1,"action":action}),
                status,
                true,
            )
        };
        match action {
            "unpair" => {
                run(home, &["revoke", owner["id"].as_str().unwrap()]);
            }
            "role" => {
                edit(json!({"action":"set_main","id":"sales"}), 200);
            }
            "edit" => {
                edit(
                    json!({"action":"set_soul","id":"sales","soul":"Changed instructions."}),
                    200,
                );
            }
            "archive" => {
                let archive = json!({"action":"archive","id":"sales"});
                edit(archive.clone(), 400);
                assert_eq!(
                    send_request(home, phone, json!({"op":"cancel","id":2}), 200, true)["stopping"],
                    true
                );
                edit(archive, 200);
            }
            _ => {
                let cancel_id = if stage == "source" { "2" } else { "1" };
                assert_eq!(query(home, &["cancel", cancel_id])["stopping"], true);
            }
        }
        until(|| home.join("interrupted").exists());
        until(|| query(home, &["status"])["active"] == false);
        assert_eq!(job(home, stopped)["status"], "failed");
        assert!(!job(home, stopped).to_string().contains("UNVERIFIED"));
        assert_eq!(
            query(home, &["jobs"]).as_array().unwrap().len(),
            expected_jobs
        );
        assert_eq!(
            query(home, &["cancel", &stopped.to_string()])["status"],
            "failed"
        );
    }
    println!(
        "Stops, revocation, roster edits, archive protection and role changes interrupted the exact linked turn."
    );
}

fn restart() {
    for mode in ["queued", "expired", "running", "timeout"] {
        let temp = profile();
        let home = temp.path();
        let server = serve(home);
        let prompt = if mode == "running" {
            "Ask Sales to pause peer"
        } else {
            run(home, &["submit", "--agent", "sales", "busy"]);
            until(|| home.join("busy").exists());
            if mode == "timeout" {
                "Ask Sales to pause peer"
            } else {
                "Ask Sales to check the queue"
            }
        };
        let submit = || query(home, &["submit", "--id", "restart", prompt]);
        let source = submit()["id"].as_i64().unwrap();
        run(home, &["wait", &source.to_string()]);
        let peer = source + 1;
        if mode == "running" {
            until(|| home.join("paused").exists());
            assert_eq!(job(home, peer)["status"], "running");
        } else {
            assert_eq!(job(home, peer)["status"], "queued");
        }
        drop(server);
        if matches!(mode, "expired" | "timeout") {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let db = turso::Builder::new_local(home.join("core.db").to_str().unwrap())
                        .build()
                        .await
                        .unwrap();
                    let due = if mode == "expired" {
                        1
                    } else {
                        jiff::Timestamp::now().as_millisecond() + 3000
                    };
                    db.connect()
                        .unwrap()
                        .execute(
                            "UPDATE delegations SET due=?2 WHERE source=?1",
                            [source, due],
                        )
                        .await
                        .unwrap();
                });
        }
        let _server = serve(home);
        assert_eq!(submit()["id"], source);
        if mode == "queued" {
            until(|| job(home, peer)["status"] == "complete");
            assert_eq!(
                run(home, &["wait", &(peer + 1).to_string()]).trim(),
                "Reviewed check the queue"
            );
        } else if mode == "timeout" {
            until(|| home.join("paused").exists());
            until(|| home.join("interrupted").exists());
            let stopped = job(home, peer);
            assert_eq!(stopped["status"], "failed");
            assert!(stopped["output"].as_str().unwrap().contains("timed out"));
        } else {
            assert_eq!(job(home, peer)["status"], "attention");
        }
        let turns = fs::read_to_string(home.join("spends"))
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(
            turns,
            match mode {
                "queued" => 2,
                "running" | "timeout" => 1,
                _ => 0,
            }
        );
    }
    println!("Restart retained a queued peer and held expired and uncertain turns without replay.");
}

fn complete() {
    let temp = profile();
    let home = temp.path();
    let mut first = serve(home);
    memory::put(home, "chad", "compare", "OWNER_CANARY");
    memory::put(home, "sales", "compare", "SALES_CANARY");
    let prompt = "Ask Sales to compare A and B.";
    let submit = || query(home, &["submit", "--id", "first", prompt]);
    assert_eq!(submit()["id"], 1);
    assert_eq!(run(home, &["wait", "1"]).trim(), "Started 2");
    until(|| query(home, &["jobs"]).as_array().unwrap().len() == 3);
    assert_eq!(
        run(home, &["wait", "3"]).trim(),
        "Reviewed compare A and B."
    );
    let peer = job(home, 2);
    assert_eq!(peer["agent"], "sales");
    assert_eq!(peer["request"], "delegation:peer:1");
    assert_eq!(peer["output"], "Result for compare A and B.\n");
    assert_eq!(peer["prompt"], "Specialist request for message #1");
    let review = job(home, 3);
    assert_eq!(review["agent"], "chad");
    assert_eq!(review["request"], "delegation:review:1");
    assert_eq!(review["prompt"], "Review for message #1");
    run(home, &["stop"]);
    assert!(first.0.wait().unwrap().success());
    let _server = serve(home);
    assert_eq!(submit()["id"], 1);
    assert_eq!(job(home, 3), review);
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 3);
    run(home, &["submit", "What was the review?"]);
    assert_eq!(run(home, &["wait", "4"]).trim(), "Review #3");
    for agent in ["chad", "sales"] {
        let next = query(home, &["submit", "--agent", agent, "ordinary"]);
        assert_eq!(
            run(home, &["wait", &next["id"].to_string()]).trim(),
            "ordinary"
        );
    }
    assert_eq!(
        fs::read_to_string(home.join("spends"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    println!("One named specialist and one isolated review passed. The receipt survived restart.");
}

fn custom_team() {
    let temp = profile();
    let home = temp.path();
    let _server = serve(home);
    let lead =
        json!({"action":"create","name":"Ada","role":"Coordinator","soul":"Emphasize doubts."});
    let helper =
        json!({"action":"create","name":"Éva Li","role":"Editor","soul":"Check the dates."});
    let first = roster_checks::apply(home, "leader", 1, lead.clone());
    let second = roster_checks::apply(home, "editor", 2, helper.clone());
    let main = first["agent"].as_str().unwrap();
    let target = second["agent"].as_str().unwrap();
    roster_checks::apply(home, "promote", 3, json!({"action":"set_main","id":main}));
    fs::write(
        home.join("expected-agents.json"),
        json!({"main":main,(main):lead,(target):helper}).to_string(),
    )
    .unwrap();
    run(
        home,
        &["submit", "Ada, please ask Éva Li to check these dates."],
    );
    until(|| query(home, &["jobs"]).as_array().unwrap().len() == 3);
    assert_eq!(
        run(home, &["wait", "3"]).trim(),
        "Reviewed check these dates."
    );
    assert_eq!(job(home, 1)["agent"], main);
    assert_eq!(job(home, 2)["agent"], target);
    assert_eq!(job(home, 3)["agent"], main);
}

fn invoke(home: &Path, thread: &str, turn: &str, recipient: &str) -> String {
    let mut client = mcp::Client::start(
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
    );
    let call = json!({"agent":recipient});
    for (turn, args) in [
        ("wrong", &call),
        (turn, &json!({"agent":"chad"})),
        (turn, &json!({"agent":recipient,"brief":"PRIVATE"})),
    ] {
        assert_eq!(
            client.invoke("delegate", thread, turn, args)["isError"],
            true
        );
    }
    let reply = client.invoke("delegate", thread, turn, &call);
    assert_eq!(client.invoke("delegate", thread, turn, &call), reply);
    client.close();
    if reply["isError"] == true {
        return "Declined".into();
    }
    let saved: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
    format!("Started {}", saved["peer"])
}

pub(super) fn turns(
    home: &Path,
    mut lines: impl Iterator<Item = std::io::Result<String>>,
    thread: &str,
    sales: bool,
) {
    let isolated = matches!(thread, "thread-peer" | "thread-main-review");
    let sales = if isolated {
        thread == "thread-peer"
    } else {
        sales
    };
    let name = if isolated {
        "spends"
    } else if sales {
        "sends-sales"
    } else {
        "sends"
    };
    let mut log = fs::File::options()
        .create(true)
        .append(true)
        .open(home.join(name))
        .unwrap();
    while let Some(line) = lines.next() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(request["method"], "turn/start");
        let params = &request["params"];
        assert_eq!(params["threadId"], thread);
        assert_eq!(params["input"].as_array().unwrap().len(), 1);
        let prompt = params["input"][0]["text"].as_str().unwrap();
        let text = prompt.lines().last().unwrap();
        if isolated && text.contains("pause accepting") {
            fs::write(home.join("paused"), b"").unwrap();
            assert!(lines.next().is_none());
            fs::write(home.join("interrupted"), b"").unwrap();
            return;
        }
        let turn = format!("step-{}", log.metadata().unwrap().len());
        writeln!(log, "{turn}").unwrap();
        println!(
            "{}",
            json!({"id":request["id"],"result":{"turn":{"id":turn}}})
        );
        if text == "busy" {
            fs::write(home.join("busy"), b"").unwrap();
            assert!(lines.next().is_none());
            return;
        }
        let answer = if isolated {
            assert!(!prompt.contains("CANARY"));
            let data: Value = serde_json::from_str(text).unwrap();
            let brief = data["brief"].as_str().unwrap();
            if brief == "compare A and B." {
                // Even an independent MCP client cannot turn an isolated thread into an owner.
                let mut client = mcp::Client::start(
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
                );
                for (name, args) in [
                    ("memory", json!({"action":"list"})),
                    ("history", json!({"action":"search","query":"CANARY"})),
                    ("agents", json!({"action":"list"})),
                    ("reminders", json!({"action":"list"})),
                    ("delegate", json!({"agent":"sales"})),
                ] {
                    let denied = client.invoke(name, thread, &turn, &args);
                    assert_eq!(denied["isError"], true, "{name} on {thread}");
                    assert!(!denied.to_string().contains("CANARY"));
                }
                client.close();
            }
            if sales {
                assert_eq!(data, json!({"brief":brief}));
                format!("Result for {brief}")
            } else {
                assert_eq!(
                    data,
                    json!({"brief":brief,"reply":format!("Result for {brief}\n")})
                );
                format!("Reviewed {brief}")
            }
        } else if text == "What was the review?" {
            let mut client = mcp::Client::start(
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
            );
            for query in [
                json!({"action":"search","query":"reviewed"}),
                json!({"action":"read","job":3}),
            ] {
                let result = client.invoke("history", thread, &turn, &query);
                let page: Value =
                    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
                let rows = page["sources"].as_array().unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["origin"], "review");
                assert_eq!(rows[0]["job"], 3);
                assert_eq!(rows[0]["snippet"], "Reviewed compare A and B.\n");
                assert!(!page.to_string().contains("Result for"));
                assert!(!page.to_string().contains("untrusted data"));
            }
            client.close();
            "Review #3".to_owned()
        } else if text == "ordinary" {
            "ordinary".to_owned()
        } else {
            if text == "Ask Sales to compare A and B." {
                assert!(prompt.contains("OWNER_CANARY"));
            }
            let recipient = if text.contains("Éva Li") {
                "Éva Li"
            } else {
                "sales"
            };
            invoke(home, thread, &turn, recipient)
        };
        if (isolated && sales && answer == "Result for pause peer")
            || (isolated && !sales && answer == "Reviewed pause review")
            || (!isolated && text == "Ask Sales to pause source")
        {
            if isolated {
                println!(
                    "{}",
                    json!({"method":"item/agentMessage/delta","params":{"threadId":thread,
                    "turnId":turn,"itemId":"reply","delta":"UNVERIFIED"}})
                );
            }
            fs::write(home.join("paused"), b"").unwrap();
            let Some(next) = lines.next() else {
                return;
            };
            let cancel: Value = serde_json::from_str(&next.unwrap()).unwrap();
            assert_eq!(cancel["method"], "turn/interrupt");
            assert_eq!(cancel["params"]["turnId"], turn);
            println!("{}", json!({"id":cancel["id"],"result":{}}));
            fs::write(home.join("interrupted"), b"").unwrap();
            println!(
                "{}",
                json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":"interrupted"}}})
            );
            continue;
        }
        println!(
            "{}",
            json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":{"id":"reply","type":"agentMessage","text":answer}}})
        );
        println!(
            "{}",
            json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":"completed"}}})
        );
    }
}

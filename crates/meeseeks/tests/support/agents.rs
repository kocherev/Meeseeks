use super::*;

fn change(home: &Path, key: &str, revision: i64, action: Value) -> std::process::Output {
    let mut child = cli(home)
        .args(["agents", "apply", key, &revision.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &action).unwrap();
    child.wait_with_output().unwrap()
}

pub(super) fn apply(home: &Path, key: &str, revision: i64, action: Value) -> Value {
    let output = change(home, key, revision, action);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

pub(super) fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    // The pilot initializes the profile before it starts the service.
    assert!(cli(home).status().unwrap().success());
    let mut server = serve(home);
    let initial = query(home, &["agents"]);
    assert_eq!(initial["revision"], 1);
    assert_eq!(initial["main"], "chad");
    assert_eq!(initial["agents"].as_array().unwrap().len(), 1);
    assert!(
        !cli(home)
            .args(["submit", "--agent", "sales", "unavailable"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let create = json!({"action":"create","name":"Alex","role":"Sourcing","soul":"Review supplier quotes. Never contact vendors."});
    let receipt = apply(home, "alex", 1, create.clone());
    let id = receipt["agent"].as_str().unwrap();
    assert!(home.join("agents").join(id).join("workspace").is_dir());
    assert!(
        !change(home, "stale", 1, json!({"action":"set_main","id":id}))
            .status
            .success()
    );
    apply(home, "main", 2, json!({"action":"set_main","id":id}));
    let timer = query(
        home,
        &["submit", "--id", "supplier", "/remind in 1d Check quotes"],
    );
    assert_eq!(query(home, &["job", &timer["id"].to_string()])["agent"], id);
    apply(
        home,
        "change",
        3,
        json!({"action":"set_soul","id":id,"soul":"Compare all fees."}),
    );
    assert_eq!(
        query(home, &["agents", "soul", id])["text"],
        "Compare all fees."
    );
    apply(
        home,
        "undo",
        4,
        json!({"action":"undo_soul","id":id,"revision":1}),
    );
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
    let mut server = serve(home);
    assert_eq!(apply(home, "alex", 1, create.clone()), receipt);
    let after = query(home, &["agents"]);
    assert_eq!(after["agents"].as_array().unwrap().len(), 2);
    assert_eq!(after["main"], id);
    assert_eq!(
        query(home, &["agents", "soul", id]),
        json!({"agent":id,"revision":3,"text":create["soul"]})
    );
    assert_eq!(
        query(home, &["agents", "soul", id, "2"])["text"],
        "Compare all fees."
    );
    assert!(
        !change(home, "hide-main", 5, json!({"action":"archive","id":id}))
            .status
            .success()
    );
    apply(home, "choose", 5, json!({"action":"set_main","id":"chad"}));
    apply(home, "hide", 6, json!({"action":"archive","id":id}));
    assert_eq!(
        query(home, &["status"])["reminders"],
        json!({"enabled":0,"paused":1})
    );
    for unknown in [id, "a000000000000000000000000"] {
        assert!(
            !cli(home)
                .args(["submit", "--agent", unknown, "must not run"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 1);
    apply(home, "restore", 7, json!({"action":"restore","id":id}));
    assert_eq!(query(home, &["status"])["reminders"]["paused"], 1);
    assert_eq!(query(home, &["job", &timer["id"].to_string()])["agent"], id);

    apply(home, "successor", 8, json!({"action":"set_main","id":id}));
    apply(
        home,
        "hide-chad",
        9,
        json!({"action":"archive","id":"chad"}),
    );
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
    fs::write(home.join("instructions.md"), "New local instructions").unwrap();
    let mut server = serve(home);
    assert_eq!(query(home, &["agents"])["main"], id);
    apply(
        home,
        "restore-chad",
        10,
        json!({"action":"restore","id":"chad"}),
    );
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
    let _server = serve(home);
    assert_eq!(
        query(home, &["agents", "soul", "chad"])["text"],
        "New local instructions"
    );
}

pub(super) fn chat() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let mut server = serve(home);
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    let paired = query(home, &["pair", phone]);
    let say = |text: &str| {
        let job = query(home, &["submit", text]);
        run(home, &["wait", &job["id"].to_string()]);
        job
    };
    assert_eq!(say(CREATE)["id"], 1);
    let roster = query(home, &["agents"]);
    assert_eq!(roster["revision"], 2);
    assert_eq!(roster["agents"].as_array().unwrap().len(), 2);
    let id = roster["agents"][1]["id"].as_str().unwrap();
    device_request(
        home,
        phone,
        json!({"op":"updates","after":0,"follow":false}),
        426,
    );
    device_request(
        home,
        phone,
        json!({"op":"agent_tool","thread":"thread-A","turn":"team-create","arguments":{"action":"list"}}),
        401,
    );
    run(home, &["device", phone, "sync"]);
    assert_eq!(say(PROPOSE)["id"], 2);
    say("team-unasked");
    assert_eq!(query(home, &["agents", "soul", "chad"])["revision"], 1);
    say("Approve Soul 2");
    assert_eq!(run(home, &["soul", "chad"]), "Be concise.");
    let prepare = |main: &str| {
        fs::write(home.join("expected-agents.json"),
        json!({"main":main,"chad":{"name":"Chad","soul":"Be concise."},(id):{"name":"Alex","soul":"Compare quotes."}}).to_string()).unwrap()
    };
    prepare("chad");
    fs::write(home.join("refresh-chad"), b"").unwrap();
    say("after-soul");
    assert!(!home.join("refresh-chad").exists());
    let alex = query(home, &["submit", "--agent", id, "team-denied"]);
    run(home, &["wait", &alex["id"].to_string()]);
    run(home, &["device", phone, "queue", "team-revoked"]);
    run(home, &["device", phone, "sync"]);
    until(|| home.join("team-revoked").exists());
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    fs::write(home.join("revoked-done"), b"").unwrap();
    run(home, &["wait", "7"]);

    let pending = query(home, &["submit", "team-moving"]);
    until(|| home.join("team-moving").exists());
    apply(home, "move", 3, json!({"action":"set_main","id":id}));
    prepare(id);
    fs::write(home.join("moving-done"), b"").unwrap();
    run(home, &["wait", &pending["id"].to_string()]);
    fs::write(home.join(format!("refresh-{id}")), b"").unwrap();
    assert_eq!(say("team-list")["agent"], id);
    assert!(!home.join(format!("refresh-{id}")).exists());
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
    let _server = serve(home);
    assert_eq!(say("team-list")["agent"], id);
    fs::write(home.join("refresh-chad"), b"").unwrap();
    let job = query(home, &["submit", "--agent", "chad", "team-denied"]);
    run(home, &["wait", &job["id"].to_string()]);
    assert!(!home.join("refresh-chad").exists());
    assert_eq!(query(home, &["agents"])["revision"], 4);
    println!(
        "Creation, duplicate call, separate Soul approval, policy refresh, revocation and main transfer passed."
    );
}

pub(super) const CREATE: &str = "Create Alex to compare supplier quotes.";
pub(super) const PROPOSE: &str = "Update your Soul to be concise.";
pub(super) const STARTER: &str =
    "Create Alex to compare supplier quotes with the Quote Comparison skill in Pricing.";

pub(super) fn starter() {
    let temp = memory::profile();
    let home = temp.path();
    let server = serve(home);
    let job = query(home, &["submit", STARTER]);
    let answer = run(home, &["wait", &job["id"].to_string()]);
    assert!(answer.contains("answered team-starter"), "{answer}");
    drop(server);
    let _restart = serve(home);
    let roster = query(home, &["agents"]);
    assert_eq!(roster["revision"], 2);
    let alex = &roster["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "Alex")
        .unwrap()["id"];
    let skills = &query(home, &["skills", "list"])["snapshot"];
    assert_eq!(skills["revision"], 1);
    assert_eq!(
        skills["assignments"],
        json!([{"agent":alex,"id":"quote-comparison","version":"1.0.0","group":"Pricing","enabled":true}])
    );
    let audit = query(home, &["skills", "audit"]);
    assert_eq!(audit.as_array().unwrap().len(), 1);
    assert_eq!(audit[0]["actor"], "chad");
    assert_eq!(audit[0]["agent"], *alex);
    println!(
        "One owner request created Alex with Quote Comparison in Pricing. A repeated call and restart preserved one assignment."
    );
}

pub(super) fn invoke(home: &Path, thread: &str, turn: &str) {
    if let Some(suffix @ ("revoked" | "moving")) = turn.strip_prefix("team-") {
        fs::write(home.join(turn), b"").unwrap();
        until(|| home.join(format!("{suffix}-done")).exists());
    }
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
    let args = match turn {
        "team-starter" => {
            let parse = |reply: Value| -> Value {
                assert_ne!(reply["isError"], true, "{reply}");
                serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
            };
            let roster = parse(client.invoke("agents", thread, turn, &json!({"action":"list"})));
            let library =
                parse(client.invoke("library", thread, turn, &json!({"action":"catalog"})));
            let skill = library["catalog"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == "quote-comparison")
                .unwrap();
            json!({"action":"create","expected_revision":roster["revision"],"name":"Alex","role":"Sourcing",
                "soul":"Compare supplied quotes.","initial_skill":{"id":skill["id"],"version":skill["version"],
                    "expected_revision":library["revision"],"group":"Pricing"}})
        }
        "team-create" => {
            json!({"action":"create","expected_revision":1,"name":"Alex","role":"Sourcing","soul":"Compare quotes."})
        }
        "team-propose" => {
            json!({"action":"set_soul","expected_revision":2,"id":"chad","soul":"Be concise."})
        }
        "team-approve" | "team-unasked" => json!({"action":"approve_soul","proposal":2}),
        _ => json!({"action":"list"}),
    };
    assert_eq!(
        client.invoke("agents", thread, "wrong", &args)["isError"],
        true
    );
    assert_eq!(
        client.invoke("agents", "unknown", turn, &args)["isError"],
        true
    );
    let result = client.invoke("agents", thread, turn, &args);
    if matches!(
        turn,
        "team-denied" | "team-revoked" | "team-moving" | "team-unasked"
    ) {
        assert_eq!(result["isError"], true);
    } else {
        assert_ne!(result["isError"], true, "{result}");
        let value: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        if turn == "team-propose" {
            assert_eq!(value["saved"], false);
            assert_eq!(value["approval"], "Approve Soul 2");
        } else if turn == "team-list" {
            assert_eq!(value["revision"], 4);
        } else {
            assert_eq!(value["saved"], true);
            if turn == "team-starter" {
                assert_eq!(value["initial_skill"]["agent"], value["receipt"]["agent"]);
                assert_eq!(value["initial_skill"]["group"], "Pricing");
                assert_eq!(
                    client.invoke("library", thread, turn, &json!({"action":"catalog"}))["isError"],
                    true
                );
            } else {
                assert!(value.get("initial_skill").is_none());
            }
        }
        assert_eq!(client.invoke("agents", thread, turn, &args), result);
    }
    client.close();
}

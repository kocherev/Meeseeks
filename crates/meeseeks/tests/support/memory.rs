use super::*;

pub(super) fn put(home: &Path, scope: &str, key: &str, text: &str) {
    let mut cmd = cli(home)
        .args(["memory", "set", scope, key])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(cmd.stdin.take().unwrap(), "{text}").unwrap();
    let output = cmd.wait_with_output().unwrap();
    assert!(output.status.success());
    let saved: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(saved["revision"], 1);
    assert!(!saved.to_string().contains(text));
}

pub(super) fn profile() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    legacy(home);
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    temp
}

pub(super) fn check() {
    let temp = profile();
    let home = temp.path();
    let server = serve(home);
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    put(home, "chad", "review", "CHAD_CANARY");
    put(home, "sales", "review", "SALES_CANARY");
    put(home, "company", "market", "SHARED_CANARY");
    put(home, "company", "florida", "BATCH_CANARY");
    assert_eq!(
        query(home, &["memory", "recall", "chad", "market-review"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(query(home, &["jobs"]), json!([]));
    for body in [
        json!({"op":"memory_list","scope":"chad"}),
        json!({"op":"memory_set","scope":"chad","key":"review","version":1,"text":"unapproved"}),
        json!({"op":"memory_recall","agent":"sales","question":"review"}),
    ] {
        device_request(home, phone, body, 401);
    }
    drop(server);
    let mut server = serve(home);
    for (agent, allowed, blocked) in [
        ("chad", "CHAD_CANARY", "SALES_CANARY"),
        ("sales", "SALES_CANARY", "CHAD_CANARY"),
    ] {
        let receipt = query(home, &["submit", "--agent", agent, "market-review"]);
        let id = receipt["id"].to_string();
        assert!(run(home, &["wait", &id]).contains("answered facts"));
        let input = fs::read_to_string(home.join(format!("context-{agent}"))).unwrap();
        assert!(input.contains(allowed) && input.contains("SHARED_CANARY"));
        assert!(!input.contains(blocked));
        assert_eq!(query(home, &["job", &id])["prompt"], "market-review");
    }
    let legacy =
        json!({"op":"submit","qualification":true,"request":"retired","prompt":"/qualify demo"});
    let held = device_request(home, phone, legacy.clone(), 200);
    assert_eq!(held["status"], "failed");
    assert_eq!(device_request(home, phone, legacy, 200)["id"], held["id"]);
    device_request(home, phone, json!({"op":"report","id":3}), 401);
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 3);
    assert_eq!(fs::read_to_string(home.join("sends")).unwrap(), "facts\n");
    assert_eq!(
        fs::read_to_string(home.join("sends-sales")).unwrap(),
        "facts\n"
    );
    run(home, &["device", phone, "sync"]);
    for agent in ["chad", "sales"] {
        assert!(!run(home, &["device", phone, "history", "--agent", agent]).contains("CANARY"));
    }
    assert_eq!(
        query(home, &["memory", "retire", "chad", "review", "1"])["revision"],
        2
    );
    assert_eq!(
        query(home, &["memory", "list", "chad"])[0]["text"],
        Value::Null
    );
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!(
        "Scoped notes survived restart. Device administration was denied. A retired command never reached either agent."
    );
}

pub(super) fn offline_questions() {
    let temp = profile();
    let home = temp.path();
    let server = serve(home);
    let clients = [home.join("mac"), home.join("phone")];
    let [mac, phone] = clients.each_ref().map(|dir| dir.to_str().unwrap());
    for dir in [mac, phone] {
        run(home, &["pair", dir]);
        run(home, &["device", dir, "sync"]);
    }
    put(home, "company", "market", "Our target market is Florida.");
    put(home, "chad", "review", "CHAD_CANARY");
    put(home, "sales", "review", "STALE_CANARY");
    drop(server);

    let question = "/recall market-review";
    let ask = |dir: &str, agent: &str| {
        query(home, &["device", dir, "queue", "--agent", agent, question])["request"].clone()
    };
    let from_mac = ask(mac, "chad");
    let from_phone = ask(phone, "sales");
    let server = serve(home);
    run(home, &["memory", "retire", "sales", "review", "1"]);
    put(home, "company", "review", "CURRENT_CANARY");
    let mut accepted = Vec::new();
    for (dir, agent, request, allowed, blocked) in [
        (mac, "chad", &from_mac, "CHAD_CANARY", "CURRENT_CANARY"),
        (phone, "sales", &from_phone, "CURRENT_CANARY", "CHAD_CANARY"),
    ] {
        assert_eq!(query(home, &["device", dir, "sync"])["sent"], 1);
        let jobs = query(home, &["jobs"]);
        assert_eq!(&jobs[0]["request"], request);
        let id = jobs[0]["id"].to_string();
        assert!(run(home, &["wait", &id]).contains("Checked local notes only."));
        let input = fs::read_to_string(home.join(format!("context-{agent}"))).unwrap();
        assert!(input.contains(allowed) && input.contains("Our target market is Florida."));
        assert!(!input.contains("STALE_CANARY") && !input.contains(blocked));
        let job = query(home, &["job", &id]);
        assert_eq!(job["agent"], agent);
        assert_eq!(job["prompt"], question);
        assert_eq!(job["status"], "complete");
        assert_eq!(
            job["output"],
            "Our target market is Florida.\ncompany · market · v1\n\nChecked local notes only."
        );
        assert!(!job.to_string().contains("CANARY"));
        accepted.push((agent, job));
    }
    drop(server);

    let _server = serve(home);
    for dir in [phone, mac] {
        assert_eq!(
            query(home, &["device", dir, "sync"]),
            json!({"cursor":6,"sent":0})
        );
        for (agent, job) in &accepted {
            let history = query(home, &["device", dir, "history", "--agent", agent]);
            assert_eq!(history, json!([job]));
        }
    }
    for log in ["sends", "sends-sales"] {
        assert_eq!(fs::read_to_string(home.join(log)).unwrap(), "selection\n");
    }
    println!(
        "Both devices replayed the same two note searches. Each used current facts and ran once."
    );
}

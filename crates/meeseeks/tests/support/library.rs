use super::*;

pub(super) fn check() {
    after_read();
    import();
    owner();
    chat();
    interrupt_lookup();
}

fn owner() {
    let temp = memory::profile();
    let home = temp.path();
    let server = serve(home);
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    let paired = query(home, &["pair", phone]);
    let read = json!({"op":"library_owner","request":"list","operation":{"kind":"skills"}});
    let send = |body, code| send_request(home, phone, body, code, true);
    device_request(home, phone, read.clone(), 426);
    let library = send(read.clone(), 200);
    assert_eq!(library["request"], "list");
    assert_eq!(library["response"]["kind"], "skills");
    let data = &library["response"]["data"];
    assert_eq!(data["catalog"].as_array().unwrap().len(), 3);
    assert_eq!(
        data["snapshot"],
        json!({"revision":0,"installed":[],"assignments":[]})
    );
    let settings = || {
        query(home, &["memory", "settings", "chad"])["context_revision"]
            .as_i64()
            .unwrap()
    };
    let before = settings();
    let change = json!({"op":"library_owner","request":"add","operation":{"kind":"skill","expected_revision":0,
        "change":{"action":"add","agent":"sales","id":"quote-comparison","version":"1.0.0","group":"Pricing"}}});
    let reply = send(change.clone(), 200);
    assert_eq!(reply["response"]["data"]["revision"], 1);
    assert_eq!(reply["response"]["data"]["agent"], "sales");
    assert!(reply["response"]["data"]["actor"].is_null());
    assert_eq!(settings(), before + 1);
    let mut stale = change.clone();
    stale["request"] = json!("another");
    send(stale, 409);
    let mut bad = read.clone();
    bad["request"] = json!("bad/request");
    send(bad, 400);
    send(
        json!({"op":"library_owner","request":"feeds","operation":{"kind":"connections"}}),
        200,
    );
    send(
        json!({"op":"library_owner","request":"fake","operation":{"kind":"connection","expected_revision":0,
        "change":{"agent":"sales","id":"prices","enabled":true}}}),
        400,
    );
    assert_eq!(query(home, &["jobs"]), json!([]));
    drop(server);
    let _restart = serve(home);
    assert_eq!(send(change, 200), reply);
    assert_eq!(settings(), before + 1);
    let data = &send(read.clone(), 200)["response"]["data"];
    assert_eq!(
        data["snapshot"]["assignments"],
        json!([{"agent":"sales","id":"quote-comparison","version":"1.0.0","group":"Pricing","enabled":true}])
    );
    assert!(data["snapshot"]["installed"][0].get("content").is_none());
    let audit = send(
        json!({"op":"library_owner","request":"log","operation":{"kind":"skill_audit","limit":1}}),
        200,
    );
    assert_eq!(
        audit["response"]["data"],
        json!([reply["response"]["data"]])
    );
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    send(read, 401);
    assert_eq!(query(home, &["jobs"]), json!([]));
}

pub(super) const ADD: &str = "Install the quote-comparison skill for Sales in the Pricing group.";
pub(super) const REMOVE: &str = "Remove quote comparison from Sales.";
pub(super) const DISABLE: &str = "Disable the prices connection for Sales.";

fn chat() {
    let temp = memory::profile();
    let home = temp.path();
    let files = tempfile::tempdir().unwrap();
    let canonical = files.path().canonicalize().unwrap();
    let path = canonical.as_path();
    fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    let publish = |name: &str, data: Value| {
        let stage = path.join("new");
        fs::write(&stage, data.to_string()).unwrap();
        fs::set_permissions(&stage, Permissions::from_mode(0o600)).unwrap();
        fs::rename(&stage, path.join(name)).unwrap();
    };
    publish(
        "approvals.json",
        json!({"revision":1,"feeds":[
        {"id":"prices","label":"Prices","agents":["sales"],"source":"file"}]}),
    );
    publish(
        "prices.json",
        json!({"as_of_ms":1760000000000_i64,"records":[
        {"key":"A1","title":"Blue","value":"USD 26 per box"},
        {"key":"B2","title":"Green","value":"STALE_CANARY"}]}),
    );
    let _server = start(
        home,
        cli(home).env("MEESEEKS_CONNECTIONS", path).arg("serve"),
    );
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    let send = |args, code| send_request(home, phone, args, code, true);
    send(
        json!({"op":"library_tool","thread":"thread-A","turn":"a","arguments":{"action":"list"}}),
        401,
    );
    send(
        json!({"op":"import_skill","request":"fake","expected_revision":0,"package":{}}),
        401,
    );
    let revision = || {
        query(home, &["memory", "settings", "sales"])["context_revision"]
            .as_i64()
            .unwrap()
    };
    let ask = |agent: &str, prompt: &str, version: i64, pin: i64| {
        let main = agent == "chad";
        let mut grant = json!({"version":version});
        if version >= 4 {
            grant["capability_revision"] = json!(pin);
        }
        if main {
            grant["roster_revision"] = json!(1);
        }
        let job = send(
            json!({"op":"submit","request":meeseeks_device::fingerprint(prompt),"agent":agent,
            "prompt":prompt,"reminder_tools":true,"agent_tools":if main{2}else{0},"context":grant}),
            200,
        );
        let output = run(home, &["wait", &job["id"].to_string()]);
        assert!(output.contains("answered"), "{output}");
    };
    let old = revision();
    ask("chad", ADD, 4, old);
    assert_eq!(revision(), old + 1);
    ask("chad", "library-main", 4, revision());
    ask("sales", "library-old", 3, 0);
    ask("sales", "library-stale", 4, old);
    ask("sales", "library-fresh", 4, revision());
    ask("chad", "library-change", 4, revision());
    let before = revision();
    ask("chad", DISABLE, 4, before);
    assert_eq!(revision(), before + 1);
    fs::write(home.join("new-sales"), b"").unwrap();
    ask("sales", "library-revoked", 4, before);
    ask("sales", "library-no-feed", 4, revision());
    ask("chad", REMOVE, 4, revision());
    ask("sales", "library-empty", 4, revision());
    let snapshot = send(
        json!({"op":"library_owner","request":"confirm","operation":{"kind":"skills"}}),
        200,
    );
    let skills = &snapshot["response"]["data"]["snapshot"];
    assert_eq!(skills["revision"], 2);
    assert_eq!(skills["installed"].as_array().unwrap().len(), 1);
    assert_eq!(skills["assignments"], json!([]));
    let log = send(
        json!({"op":"library_owner","request":"audit","operation":{"kind":"skill_audit","limit":5}}),
        200,
    );
    let changes = log["response"]["data"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert!(
        changes
            .iter()
            .all(|r| r["actor"] == "chad" && r["agent"] == "sales")
    );
    let current = revision();
    publish("approvals.json", json!({"revision":2,"feeds":[]}));
    ask("sales", "library-policy", 4, current);
    assert!(revision() > current);
    println!(
        "The main agent assigned a reviewed skill to Sales. Stale and revoked requests returned no data."
    );
}

pub(super) fn invoke(home: &Path, thread: &str, turn: &str, prompt: &str, sales: bool) {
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
    let mut call = |args: &Value| client.invoke("library", thread, turn, args);
    let parse = |result: Value| -> Value {
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let deny = |result: Value| {
        assert_eq!(result["isError"], true, "{result}");
        for forbidden in ["STALE_CANARY", "USD 26", "Compare the supplied quotes"] {
            assert!(!result.to_string().contains(forbidden));
        }
    };
    let list = json!({"action":"list"});
    let read = json!({"action":"read","id":"quote-comparison","version":"1.0.0"});
    let lookup = json!({"action":"lookup","id":"prices","query":"A1"});
    let catalog = json!({"action":"catalog"});
    let add = json!({"action":"skill","expected_revision":0,
        "change":{"action":"add","agent":"sales","id":"quote-comparison","version":"1.0.0","group":"Pricing"}});
    match prompt {
        ADD => {
            let data = parse(call(&catalog));
            assert_eq!(data["revision"], 0);
            assert_eq!(data["catalog"].as_array().unwrap().len(), 3);
            let mut wrong = add.clone();
            wrong["change"]["agent"] = json!("chad");
            deny(call(&wrong));
            let receipt = parse(call(&add));
            assert_eq!(receipt["agent"], "sales");
            assert_eq!(receipt["actor"], "chad");
            assert_eq!(receipt["revision"], 1);
            deny(call(&wrong));
            deny(call(&catalog));
            assert_eq!(parse(call(&add)), receipt);
            deny(call(
                &json!({"action":"connection","expected_revision":1,"change":{"agent":"sales","id":"prices","enabled":false}}),
            ));
        }
        "library-main" => {
            let data = parse(call(&list));
            assert_eq!(data["skills"], json!([]));
            assert_eq!(data["feeds"], json!([]));
            deny(call(&read));
            deny(call(&lookup));
            let rows = parse(call(&json!({"action":"assignments","agent":"sales"})));
            assert_eq!(rows["assignments"][0]["group"], "Pricing");
            assert_eq!(rows["revision"], 1);
        }
        "library-old" | "library-stale" | "library-revoked" | "library-policy" => {
            deny(call(&list));
            deny(call(&lookup));
        }
        "library-hold" => {
            let doc = parse(call(&read));
            assert!(
                doc["content"]
                    .as_str()
                    .unwrap()
                    .contains("Compare the supplied quotes")
            );
            fs::write(home.join("read-finished"), b"").unwrap();
            until(|| home.join("allow-completion").exists());
        }
        "library-resume" => {
            assert_eq!(thread, "thread-new-sales");
            deny(call(&read));
        }
        "library-bridge" => {
            deny(call(&lookup));
            fs::write(home.join("lookup-denied"), b"").unwrap();
        }
        "library-fresh" => {
            deny(call(&catalog));
            deny(call(&json!({"action":"list","agent":"chad"})));
            let data = parse(call(&list));
            assert_eq!(data["skills"][0]["group"], "Pricing");
            assert_eq!(data["feeds"][0]["id"], "prices");
            assert!(data["skills"][0].get("content").is_none());
            let doc = parse(call(&read));
            assert!(
                doc["content"]
                    .as_str()
                    .unwrap()
                    .contains("Compare the supplied quotes")
            );
            let price = parse(call(&lookup));
            assert_eq!(price["records"][0]["value"], "USD 26 per box");
            assert_eq!(price["records"].as_array().unwrap().len(), 1);
            assert_eq!(price["as_of_ms"], 1760000000000_i64);
            deny(call(
                &json!({"action":"read","id":"quote-comparison","version":"2.0.0"}),
            ));
            deny(call(&add));
        }
        "library-change" => {
            let mut change = add.clone();
            change["expected_revision"] = json!(1);
            change["change"]["group"] = json!("Other");
            deny(call(&change));
            deny(call(&json!({"action":"list","scope":"company"})));
            deny(call(
                &json!({"action":"import","url":"http://example.invalid/"}),
            ));
        }
        DISABLE => {
            let data = parse(call(&json!({"action":"connections","agent":"sales"})));
            assert_eq!(data["approvals"][0]["enabled"], true);
            let disable = json!({"action":"connection","expected_revision":data["revision"],
                "change":{"agent":"sales","id":"prices","enabled":false}});
            let receipt = parse(call(&disable));
            assert_eq!(receipt["enabled"], false);
            let mut enable = disable.clone();
            enable["change"]["enabled"] = json!(true);
            deny(call(&enable));
            deny(call(&list));
            assert_eq!(parse(call(&disable)), receipt);
        }
        REMOVE => {
            let response = parse(call(&json!({"action":"skill","expected_revision":1,
                "change":{"action":"remove","id":"quote-comparison","agent":"sales"}})));
            assert_eq!(response["revision"], 2);
        }
        "library-no-feed" => {
            let data = parse(call(&list));
            assert!(data["skills"].as_array().is_some_and(|v| v.len() == 1));
            assert_eq!(data["feeds"], json!([]));
            deny(call(&lookup));
        }
        "library-empty" => {
            assert_eq!(parse(call(&list))["skills"], json!([]));
            deny(call(&read));
        }
        _ => panic!("Unexpected library turn"),
    }
    client.close();
}

fn interrupt_lookup() {
    use std::os::unix::net::UnixListener;
    let temp = memory::profile();
    let home = temp.path();
    let files = tempfile::tempdir().unwrap();
    let path = files.path().canonicalize().unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
    let config = path.join("approvals.json");
    fs::write(
        &config,
        json!({"revision":1,"feeds":[{
            "id":"prices","label":"Prices","agents":["sales"],"source":"bridge"
        }]})
        .to_string(),
    )
    .unwrap();
    fs::set_permissions(&config, Permissions::from_mode(0o600)).unwrap();
    let socket = path.join("prices.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    fs::set_permissions(socket, Permissions::from_mode(0o600)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let _server = start(
        home,
        cli(home).env("MEESEEKS_CONNECTIONS", &path).arg("serve"),
    );
    let dir = home.join("tablet");
    let tablet = dir.to_str().unwrap();
    run(home, &["pair", tablet]);
    let send = |body| send_request(home, tablet, body, 200, true);
    let revision = query(home, &["memory", "settings", "sales"])["context_revision"].clone();
    let job = send(
        json!({"op":"submit","request":"pending","agent":"sales","prompt":"library-bridge",
        "reminder_tools":true,"context":{"version":4,"capability_revision":revision}}),
    );
    let mut received = None;
    until(|| {
        received = listener.accept().ok();
        received.is_some()
    });
    let (mut stream, _) = received.unwrap();
    let stop = send(json!({"op":"library_owner","request":"deny","operation":{
        "kind":"connection","expected_revision":1,
        "change":{"agent":"sales","id":"prices","enabled":false}}}));
    assert_eq!(stop["response"]["data"]["enabled"], false);
    // This write succeeds only if approval could change while the bridge was still open.
    writeln!(
        stream,
        "{}",
        json!({"as_of_ms":1760000000000_i64,"records":[
        {"key":"A1","title":"Price","value":"STALE_CANARY"}]})
    )
    .unwrap();
    drop(stream);
    run(home, &["wait", &job["id"].to_string()]);
    assert!(home.join("lookup-denied").exists());
}

fn import() {
    let temp = memory::profile();
    let home = temp.path();
    let server = serve(home);
    let phone = home.join("phone");
    let device = phone.to_str().unwrap();
    run(home, &["pair", device]);
    let content = "---\nname: delivery\ndescription: Check the shipping costs.\nlicense: MIT\n---\nFlag missing dates and fees.\n";
    let package = json!({"id":"delivery","version":"1.0.0","source":"local:delivery","license":"MIT",
        "access":[],"digest":meeseeks_device::fingerprint(content),"content":content});
    send_request(
        home,
        device,
        json!({"op":"import_skill","request":"stage","expected_revision":0,"package":package}),
        401,
        true,
    );
    assert_eq!(query(home, &["skills", "list"])["snapshot"]["revision"], 0);
    let import = |spec: &Value| {
        let mut child = cli(home)
            .args(["skills", "import", "stage", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{spec}").unwrap();
        child.wait_with_output().unwrap()
    };
    let receipt = import(&package);
    assert!(
        receipt.status.success(),
        "{}",
        String::from_utf8_lossy(&receipt.stderr)
    );
    let mut changed = package.clone();
    changed["version"] = json!("1.0.1");
    assert!(!import(&changed).status.success());
    drop(server);
    let _server = serve(home);
    let again = import(&package);
    assert!(again.status.success());
    assert_eq!(again.stdout, receipt.stdout);
    let snapshot = &query(home, &["skills", "list"])["snapshot"];
    assert_eq!(snapshot["installed"][0]["digest"], package["digest"]);
    assert_eq!(snapshot["assignments"], json!([]));
    assert_eq!(
        query(home, &["skills", "audit"]).as_array().unwrap().len(),
        1
    );
}

fn after_read() {
    let temp = memory::profile();
    let home = temp.path();
    let server = serve(home);
    let dir = home.join("owner");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    let edit = |id, rev, change| {
        send_request(
            home,
            phone,
            json!({
                "op":"library_owner","request":id,"operation":{"kind":"skill","expected_revision":rev,"change":change}
            }),
            200,
            true,
        )
    };
    edit(
        "install",
        0,
        json!({"action":"add","agent":"sales","id":"quote-comparison","version":"1.0.0","group":"General"}),
    );
    let ask = |prompt| {
        query(home, &["submit", "--agent", "sales", prompt])["id"]
            .as_i64()
            .unwrap()
    };
    let job = ask("library-hold");
    until(|| home.join("read-finished").exists());
    edit(
        "disable",
        1,
        json!({"action":"set_enabled","agent":"sales","id":"quote-comparison","enabled":false}),
    );
    fs::write(home.join("allow-completion"), b"").unwrap();
    let id = job.to_string();
    let _ = cli(home).args(["wait", &id]).output().unwrap();
    let saved = query(home, &["job", &id]);
    assert_eq!(saved["status"], "failed", "{saved}");
    assert!(!saved.to_string().contains("HIDDEN_SKILL_OUTPUT"));
    drop(server);
    fs::write(home.join("new-sales"), b"").unwrap();
    let _server = serve(home);
    let last = ask("library-resume");
    run(home, &["wait", &last.to_string()]);
    assert!(home.join("sales-rotated").exists());
}

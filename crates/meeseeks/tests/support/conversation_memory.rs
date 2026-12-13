use super::*;

const EURO: &str = "We now quote in euros for Acme.";
const POUNDS: &str = "Actually, we now quote in pounds for Acme.";
const SHARE: &str = "Share the Acme currency memory with Sales.";
const REVOKE: &str = "Stop sharing the Acme currency memory with Sales.";
const FORGET: &str = "Forget the Acme currency.";
const OFF: &str = "I prefer short meetings.";
const QUOTE: &str = "What if we quoted in euros?";
const FAKE: &str = "I prefer long meetings.";
const MANUAL: &str = "Remember that I prefer tea.";

pub(super) fn check() {
    let temp = memory::profile();
    let home = temp.path();
    fs::write(home.join("test-memory"), "").unwrap();
    let mut server = serve(home);
    let say = |text: &str| {
        let job = query(home, &["submit", text]);
        run(home, &["wait", &job["id"].to_string()]);
        job["id"].clone()
    };
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    let paired = query(home, &["pair", phone]);
    let list = |id| query(home, &["memory", "visible", id])["entries"].clone();
    let policy = |revision, enabled| json!({"op":"memory_owner","agent":"chad","arguments":{"action":"capture","enabled":enabled,"expected_revision":revision}});
    device_request(home, phone, policy(0, true), 426);
    let call = |args, status| send_request(home, phone, args, status, true);
    call(
        json!({"op":"memory_tool","thread":"thread-A","turn":OFF,"arguments":{"action":"list"}}),
        401,
    );
    assert_eq!(
        query(home, &["memory", "settings", "chad"])["capture"],
        json!({"revision":0,"enabled":false})
    );
    run(home, &["device", phone, "sync"]);
    run(home, &["device", phone, "queue", OFF]);
    assert_eq!(call(policy(0, true), 200)["revision"], 1);
    assert_eq!(call(policy(0, true), 200)["revision"], 1);
    call(policy(0, false), 409);
    run(home, &["device", phone, "sync"]);
    let first = query(home, &["jobs"])[0]["id"].to_string();
    run(home, &["wait", &first]);
    say(QUOTE);
    say(FAKE);
    assert_eq!(list("chad"), json!([]));
    let job = say(EURO);
    let entry = query(home, &["memory", "history", "chad", "acme-currency"])["entries"][0].clone();
    assert_eq!(entry["job"], job);
    assert_eq!(entry["excerpt"], EURO);
    assert_eq!(entry["reason"], "business_rule");
    assert_eq!(entry["note"]["text"], EURO);
    assert_eq!(list("sales"), json!([]));
    say(SHARE);
    assert_eq!(list("sales")[0]["text"], EURO);
    assert_eq!(
        query(home, &["memory", "history", "sales", "acme-currency"])["entries"],
        json!([])
    );
    say(REVOKE);
    assert_eq!(list("sales"), json!([]));
    say(POUNDS);
    assert!(list("chad")[0]["text"].as_str().unwrap().contains("pounds"));
    run(home, &["stop"]);
    assert!(server.0.wait().unwrap().success());
    let _server = serve(home);
    assert_eq!(list("chad")[0]["revision"], 4);
    assert_eq!(list("sales"), json!([]));
    say(FORGET);
    assert_eq!(list("chad"), json!([]));
    let history = query(home, &["memory", "history", "chad", "acme-currency"]);
    assert_eq!(history["entries"].as_array().unwrap().len(), 5);
    assert!(!history.to_string().contains("euros") && !history.to_string().contains("pounds"));
    assert_eq!(call(policy(1, false), 200)["revision"], 2);
    fs::write(home.join("new-context"), b"").unwrap();
    say(MANUAL);
    assert!(home.join("new-started").exists());
    assert_eq!(list("chad")[0]["text"], "I prefer tea.");
    conflicting_edits(home, phone);
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    call(policy(2, true), 401);
    println!(
        "Owner memory, offline consent, source, recipient, revocation, restart, correction and forget passed."
    );
}

fn conflicting_edits(home: &Path, phone: &str) {
    let dir = home.join("desktop");
    let desktop = dir.to_str().unwrap();
    run(home, &["pair", desktop]);
    let read = |device| {
        let request = json!({"op":"memory_owner","agent":"chad","arguments":{"action":"history","key":"drink"}});
        send_request(home, device, request, 200, true)["entries"].clone()
    };
    let change = |request, expected, text| {
        json!({
            "op":"memory_owner", "agent":"chad", "request":request, "arguments":{
                "action":"correct","key":"drink","expected_revision":expected,"text":text
            }
        })
    };
    let jobs = query(home, &["jobs"]);
    let original = read(phone);
    assert_eq!(original, read(desktop));
    assert_eq!(original[0]["note"]["revision"], 1);
    // Keep the phone disconnected until the other device has changed the fact.
    let pending = change("phone-first", 1, "I prefer water.");
    let edit = change("desktop-first", 1, "I prefer coffee.");
    let receipt = send_request(home, desktop, edit.clone(), 200, true);
    assert_eq!(receipt["receipt"]["revision"], 2);
    send_request(home, phone, pending, 409, true);
    let refreshed = read(phone);
    assert_eq!(refreshed.as_array().unwrap().len(), 2);
    assert_eq!(refreshed[0]["note"]["text"], "I prefer coffee.");
    assert_eq!(refreshed, read(desktop));
    let reviewed = change("phone-reviewed", 2, "I prefer green tea.");
    let result = send_request(home, phone, reviewed, 200, true);
    assert_eq!(result["receipt"]["revision"], 3);
    assert_eq!(send_request(home, desktop, edit, 200, true), receipt);
    let history = read(desktop);
    assert_eq!(history, read(phone));
    assert_eq!(history.as_array().unwrap().len(), 3);
    assert_eq!(history[0]["note"]["text"], "I prefer green tea.");
    assert_eq!(query(home, &["jobs"]), jobs);
    println!(
        "A stale edit returned 409. Both paired clients kept the reviewed correction after a lost reply."
    );
}

pub(super) fn invoke(home: &Path, thread: &str, turn: &str, original: &str) {
    let prompt = original.lines().last().unwrap();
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
    let mut args = match prompt {
        EURO | QUOTE | OFF | FAKE | POUNDS | MANUAL => {
            let requested = matches!(prompt, FAKE | MANUAL);
            let text = prompt.strip_prefix("Remember that ").unwrap_or(prompt);
            json!({"action":if prompt==POUNDS{"correct"}else{"save"},
                "expected_revision":if prompt==POUNDS{3}else{0},
                "key":if prompt==MANUAL{"drink"}else{"acme-currency"},
                "reason":if requested{"requested"}else if prompt==OFF{"preference"}else{"business_rule"},
                "text":text,"excerpt":text})
        }
        SHARE => json!({"action":"share","expected_revision":1,"recipient":"sales"}),
        REVOKE => json!({"action":"unshare","expected_revision":2,"recipient":"sales"}),
        FORGET => json!({"action":"forget","expected_revision":4}),
        _ => panic!("Unexpected test prompt {turn}"),
    };
    if args["key"].is_null() {
        args["key"] = json!("acme-currency");
    }
    assert_eq!(
        client.invoke("memory", thread, "unrelated", &args)["isError"],
        true
    );
    if prompt == SHARE {
        let mut invalid = args.clone();
        invalid["recipient"] = json!("chad");
        assert_eq!(
            client.invoke("memory", thread, turn, &invalid)["isError"],
            true
        );
    }
    let result = client.invoke("memory", thread, turn, &args);
    assert_eq!(
        result["isError"] == true,
        matches!(prompt, OFF | QUOTE | FAKE),
        "{result}"
    );
    assert_eq!(client.invoke("memory", thread, turn, &args), result);
    client.close();
}

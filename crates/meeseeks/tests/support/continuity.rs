use super::*;

const SEED: &str = "VELA-indigo-tide";
const CHECK: &str = "history-check";
const OLD: &str = "history-old";
const REVOKED: &str = "history-revoked";

pub(super) fn check() {
    let tmp = memory::profile();
    let home = tmp.path();
    let mut first = serve(home);
    let phone = home.join("phone");
    let device = phone.to_str().unwrap();
    let paired = query(home, &["pair", device]);
    let ask = |agent: &str, prompt: &str| {
        let job = query(home, &["submit", "--agent", agent, prompt]);
        run(home, &["wait", &job["id"].to_string()]);
        job["id"].clone()
    };
    assert_eq!(ask("chad", SEED), 1);
    assert_eq!(ask("sales", "VELA-Private-sales"), 2);
    run(home, &["stop"]);
    assert!(first.0.wait().unwrap().success());
    let _server = serve(home);
    let request = |body, expected| send_request(home, device, body, expected, true);
    request(
        json!({"op":"history_tool","thread":"thread-A","turn":CHECK,
        "arguments":{"action":"search","query":"VELA"}}),
        401,
    );
    let submit = |version, prompt| {
        request(
            json!({"op":"submit","prompt":prompt,"request":prompt,
        "reminder_tools":true,"context":{"version":version}}),
            200,
        )
    };
    assert_eq!(ask("chad", CHECK), 3);
    let old = submit(1, OLD);
    run(home, &["wait", &old["id"].to_string()]);
    assert_eq!(submit(2, OLD)["id"], old["id"]);
    let job = submit(2, REVOKED);
    until(|| home.join("history-pending").exists());
    run(home, &["revoke", paired["id"].as_str().unwrap()]);
    fs::write(home.join("history-continue"), b"").unwrap();
    run(home, &["wait", &job["id"].to_string()]);
    assert!(home.join("history-denied").exists());
    println!(
        "History retrieved the original message after restart. Cross-agent, stale, oversized and revoked requests failed closed."
    );
}

pub(super) fn invoke(home: &Path, thread: &str, turn: &str) {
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
    let search = json!({"action":"search","query":"VELA"});
    let denied = |result: Value| {
        assert_eq!(result["isError"], true, "{result}");
        assert!(!result.to_string().contains("indigo"));
    };
    if turn == REVOKED {
        fs::write(home.join("history-pending"), b"").unwrap();
        until(|| home.join("history-continue").exists());
    }
    if matches!(turn, REVOKED | OLD) {
        denied(client.invoke("history", thread, turn, &search));
        if turn == REVOKED {
            fs::write(home.join("history-denied"), b"").unwrap();
        }
        client.close();
        return;
    }
    denied(client.invoke("history", thread, "wrong", &search));
    for invalid in [
        json!({"action":"search","query":"VELA","agent":"sales"}),
        json!({"action":"read","job":1,"before":4}),
        json!({"action":"search","query":"VELA","limit":9}),
        json!({"action":"search","query":"  "}),
    ] {
        denied(client.invoke("history", thread, turn, &invalid));
    }
    let parse = |value: Value| -> Value {
        assert_ne!(value["isError"], true, "{value}");
        serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let result = parse(client.invoke("history", thread, turn, &search));
    let rows = result["sources"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["agent"], "chad");
    assert_eq!(rows[0]["job"], 1);
    assert_eq!(rows[0]["origin"], "owner_prompt");
    assert_eq!(rows[0]["snippet"], SEED);
    assert!(rows[0]["created_at"].as_i64().unwrap() > 0);
    assert_eq!(rows[1]["origin"], "agent_reply");
    assert!(!result.to_string().contains("Private"));
    for job in [1, 2, 3] {
        let read =
            parse(client.invoke("history", thread, turn, &json!({"action":"read","job":job})));
        assert_eq!(
            read["sources"],
            if job == 1 {
                result["sources"].clone()
            } else {
                json!([])
            }
        );
    }
    denied(client.invoke("history", thread, turn, &search));
    client.close();
}

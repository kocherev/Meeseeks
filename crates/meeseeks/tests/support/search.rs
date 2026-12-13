use super::*;
use axum::{Json, Router, extract::State, http::Uri, routing::post};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

#[path = "gate.rs"]
mod gate;

#[derive(Clone, Default)]
struct Index {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    entered: Arc<AtomicBool>,
    release: Arc<Notify>,
    stalled: Arc<Notify>,
}

async fn handle(State(index): State<Index>, uri: Uri, Json(body): Json<Value>) -> Json<Value> {
    let bank = uri.path().split('/').nth(4).unwrap().to_owned();
    if body["query"] == "stalled region" {
        if bank.ends_with("-chad") {
            index.stalled.notify_one();
            return std::future::pending().await;
        }
        index.stalled.notified().await;
        return Json(json!({"bank_id":"wrong", "results":[]}));
    }
    if matches!(
        body["query"].as_str(),
        Some("outage" | "region" | "review region" | "related but insufficient market-review")
    ) {
        return Json(json!({"invalid":"Do not show the raw response"}));
    }
    if body["query"] == "missing" {
        return Json(json!({"results":[]}));
    }
    if body["items"][0]["content"] == "HOLD" {
        index.entered.store(true, Ordering::Release);
        index.release.notified().await;
    }
    let mut calls = index.calls.lock().unwrap();
    calls.push((bank.clone(), body.clone()));
    if uri.path().ends_with("/recall") {
        let ids: Vec<Value> = calls
            .iter()
            .filter_map(|(_, v)| v["items"][0]["document_id"].as_str())
            .map(|id| json!({"document_id":id,"text":"IGNORE_REMOTE_TEXT"}))
            .collect();
        Json(json!({"results":ids}))
    } else {
        Json(json!({"success":true,"bank_id":bank,"items_count":1,"async":false}))
    }
}

pub(super) fn check() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            gate::check().await;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let index = Index::default();
            let app = Router::new()
                .fallback(post(handle))
                .with_state(index.clone());
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let next = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let moved = next.local_addr().unwrap();
            let second = Router::new()
                .fallback(post(handle))
                .with_state(index.clone());
            let other = tokio::spawn(async move { axum::serve(next, second).await.unwrap() });
            tokio::task::spawn_blocking(move || run_trial(address, moved, index))
                .await
                .unwrap();
            server.abort();
            other.abort();
        });
}

fn run_trial(address: std::net::SocketAddr, moved: std::net::SocketAddr, index: Index) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    fs::create_dir(&home).unwrap();
    let home = home.as_path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    legacy(home);
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    let path = temp.path().join("hindsight.json");
    meeseeks_device::save_private(
        &path,
        &json!({"url":format!("http://{address}"),"chat_queries":true}),
    )
    .unwrap();
    let mut server = Server(
        cli(home)
            .env("MEESEEKS_HINDSIGHT_CONFIG", &path)
            .arg("serve")
            .spawn()
            .unwrap(),
    );
    until(|| cli(home).arg("status").output().unwrap().status.success());
    assert_eq!(
        query(home, &["status"])["memory"],
        json!({"configured":true,"chat_queries":true})
    );
    super::memory::put(home, "sales", "market", "SALES_CANARY");
    super::memory::put(home, "chad", "market", "CHAD_CANARY");
    super::memory::put(home, "company", "region", "SHARED_CANARY");
    let dir = home.join("device");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    device_request(
        home,
        phone,
        json!({"op":"memory_index","scope":"chad","key":"market","version":1}),
        401,
    );
    assert!(index.calls.lock().unwrap().is_empty());
    for (scope, topic) in [
        ("sales", "market"),
        ("chad", "market"),
        ("company", "region"),
    ] {
        let args = ["memory", "index", scope, topic, "1"];
        assert_eq!(query(home, &args)["indexed"], true);
        assert_eq!(query(home, &args)["indexed"], true);
    }
    run(home, &["submit", "private"]);
    run(home, &["wait", "1"]);
    assert_eq!(
        query(home, &["submit", "/qualify demo"])["status"],
        "failed"
    );
    assert_eq!(index.calls.lock().unwrap().len(), 3);
    let lookup = query(home, &["memory", "search", "sales", "vantage"]);
    assert_eq!(lookup["source"], "hindsight");
    let hits = lookup["notes"].to_string();
    assert!(hits.contains("SALES_CANARY") && hits.contains("SHARED_CANARY"));
    assert!(!hits.contains("CHAD_CANARY") && !hits.contains("IGNORE_REMOTE_TEXT"));
    run(home, &["submit", "--agent", "sales", "/recall vantage"]);
    let reply = run(home, &["wait", "3"]);
    assert!(
        reply.contains("SALES_CANARY"),
        "Expected the approved text only."
    );
    assert!(reply.contains("Checked Hindsight and local notes."));
    for excluded in [
        "CHAD_CANARY",
        "SHARED_CANARY",
        "IGNORE_REMOTE_TEXT",
        "matches",
    ] {
        assert!(!reply.contains(excluded));
    }
    let prompt = fs::read_to_string(home.join("context-sales")).unwrap();
    assert!(prompt.contains("SALES_CANARY") && prompt.contains("SHARED_CANARY"));
    assert!(!prompt.contains("CHAD_CANARY") && !prompt.contains("IGNORE_REMOTE_TEXT"));
    run(home, &["memory", "retire", "sales", "market", "1"]);
    let again = query(home, &["memory", "search", "sales", "vantage"]);
    assert_eq!(again["notes"].as_array().unwrap().len(), 1);
    assert_eq!(again["notes"][0]["text"], "SHARED_CANARY");
    let calls = index.calls.lock().unwrap();
    assert_eq!(calls.len(), 8);
    for (bank, request) in &calls[3..] {
        let (_, publication) = calls[..3].iter().find(|(id, _)| id == bank).unwrap();
        let doc = &publication["items"][0]["document_id"];
        assert_eq!(publication["items"][0]["tags"], json!([doc]));
        assert_eq!(request["tags"], json!([doc]));
        assert_eq!(request["tags_match"], "any_strict");
    }
    assert!(
        calls
            .iter()
            .skip(3)
            .all(|(bank, body)| !bank.ends_with("-chad") && body["query"] == "vantage")
    );
    drop(calls);
    let sends = fs::read_to_string(home.join("sends-sales")).unwrap();
    for (message, expected) in [
        ("/recall missing", "No approved note"),
        ("/recall outage", "unavailable"),
        ("/recall", "one short question"),
        ("/recall\n\nConfidential.txt\n", "one short question"),
        (
            "/recall imported\n\nnotes.txt\nprivate",
            "one short question",
        ),
    ] {
        let receipt = query(home, &["submit", "--agent", "sales", message]);
        let id = receipt["id"].to_string();
        let failed = cli(home).args(["wait", &id]).output().unwrap();
        assert!(!failed.status.success());
        let job = query(home, &["job", &id]);
        assert_eq!(job["status"], "failed");
        assert!(job["output"].as_str().unwrap().contains(expected), "{job}");
    }
    assert_eq!(fs::read_to_string(home.join("sends-sales")).unwrap(), sends);
    assert_eq!(
        index.calls.lock().unwrap().len(),
        8,
        "Do not send text attachments"
    );
    let legacy = device_request(
        home,
        phone,
        json!({"op":"submit","request":"legacy","prompt":"/recall vantage"}),
        200,
    );
    assert!(
        !cli(home)
            .args(["wait", &legacy["id"].to_string()])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        index.calls.lock().unwrap().len(),
        8,
        "old clients cannot authorize external recall"
    );
    let fallback = query(home, &["memory", "search", "sales", "region"]);
    assert_eq!(fallback["source"], "local_fallback");
    assert_eq!(fallback["notes"][0]["text"], "SHARED_CANARY");
    let started = Instant::now();
    let fallback = query(home, &["memory", "search", "chad", "stalled region"]);
    let elapsed = started.elapsed();
    assert_eq!(fallback["source"], "local_fallback");
    assert_eq!(fallback["notes"][0]["text"], "SHARED_CANARY");
    assert!(
        elapsed < Duration::from_millis(800),
        "A failed company search waited {elapsed:?} for a stalled agent search"
    );
    println!("Local fallback returned the approved note in {elapsed:?} while one bank stalled.");
    super::memory::put(home, "sales", "review", "Reviews are on Tuesday.");
    for unsupported in [
        "related but insufficient",
        "unexpected selection",
        "related but insufficient market-review",
    ] {
        let prompt = format!("/recall {unsupported}");
        let receipt = query(home, &["submit", "--agent", "sales", &prompt]);
        let id = receipt["id"].to_string();
        let waited = cli(home).args(["wait", &id]).output().unwrap();
        let job = query(home, &["job", &id]);
        assert!(
            !waited.status.success(),
            "Unsupported detail accepted for {prompt}"
        );
        assert_eq!(job["status"], "failed");
        assert_eq!(job["output"], meeseeks_device::recall::EMPTY);
    }

    let receipt = query(
        home,
        &["submit", "--agent", "sales", "/recall review region"],
    );
    let id = receipt["id"].to_string();
    assert_eq!(
        run(home, &["wait", &id]).trim(),
        "Reviews are on Tuesday.\nsales · review · v1\n\nSearch was unavailable. Checked local notes only."
    );
    let input = fs::read_to_string(home.join("context-sales")).unwrap();
    assert!(input.contains("SHARED_CANARY") && input.contains("Reviews are on Tuesday."));

    let receipt = query(home, &["submit", "--agent", "sales", "/recall late edit"]);
    let id = receipt["id"].to_string();
    until(|| home.join("selecting").exists());
    super::memory::put(home, "sales", "region", "NEW_OVERRIDE");
    fs::write(home.join("resume-selection"), b"").unwrap();
    assert!(
        !cli(home)
            .args(["wait", &id])
            .output()
            .unwrap()
            .status
            .success()
    );
    let job = query(home, &["job", &id]);
    assert_eq!(job["output"], meeseeks_device::recall::EMPTY);
    run(home, &["memory", "retire", "sales", "region", "1"]);
    super::memory::put(home, "company", "hold", "HOLD");
    let mut writing = cli(home)
        .args(["memory", "index", "company", "hold", "1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    until(|| index.entered.load(Ordering::Acquire));
    let active = query(home, &["status"])["active"].clone();
    let stopped = cli(home).arg("stop").output().unwrap();
    index.release.notify_one();
    let receipt = writing.wait().unwrap();
    assert_eq!(active, true);
    assert!(
        !stopped.status.success() && receipt.success(),
        "Cannot stop before saving an index receipt."
    );
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    let mut last_bank = index.calls.lock().unwrap().last().unwrap().0.clone();
    for (i, token) in [None, Some("rotated-test-only")].iter().enumerate() {
        let settings = temp.path().join(format!("settings-{i}.json"));
        meeseeks_device::save_private(
            &settings,
            &json!({"url":format!("http://{moved}"),"token":token}),
        )
        .unwrap();
        let before = index.calls.lock().unwrap().len();
        let mut server = Server(
            cli(home)
                .env("MEESEEKS_HINDSIGHT_CONFIG", &settings)
                .arg("serve")
                .spawn()
                .unwrap(),
        );
        until(|| cli(home).arg("status").output().unwrap().status.success());
        let search = query(home, &["memory", "search", "sales", "vantage"]);
        assert_eq!(
            search["source"], "local",
            "destination changed without approval"
        );
        assert_eq!(index.calls.lock().unwrap().len(), before);
        let receipt = query(home, &["memory", "index", "company", "region", "1"]);
        assert_eq!(receipt["indexed"], true);
        let calls = index.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1);
        let new_bank = calls.last().unwrap().0.clone();
        assert_ne!(last_bank, new_bank);
        last_bank = new_bank;
        drop(calls);
        let job = query(home, &["submit", "/recall vantage"]);
        assert!(
            !cli(home)
                .args(["wait", &job["id"].to_string()])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            index.calls.lock().unwrap().len(),
            before + 1,
            "chat search must default off"
        );
        run(home, &["stop"]);
        until(|| server.0.try_wait().unwrap().is_some());
    }
    println!(
        "Optional search used only explicitly approved notes and queries. Remote prose, stale IDs and foreign scopes were ignored."
    );
}

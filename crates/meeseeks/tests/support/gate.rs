use super::*;
use axum::{
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const BANK: &str = "m-c5756af9-e98c-4416-982f-a20647c8cf65-sales";
const DOC: &str = "6655c4c3-aead-4666-9aa5-a4c22886e9b8";

fn post_request(path: &str, body: impl std::fmt::Display) -> String {
    let body = body.to_string();
    format!(
        "POST {path} HTTP/1.1\r\nHost: caller\r\nAuthorization: Bearer caller\r\nX-Caller: private\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

async fn send(path: &Path, input: &str, status: u16) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
        .env("MEESEEKS_HOME", "")
        .env("SSH_ORIGINAL_COMMAND", "ignored")
        .args(["memory", "gate"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // A full-duplex SSH client waits for the reply without closing the write side.
    let mut writer = child.stdin.take().unwrap();
    writer.write_all(input.as_bytes()).await.unwrap();
    let output = timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response = String::from_utf8(output.stdout).unwrap();
    assert!(
        response.starts_with(&format!("HTTP/1.1 {status} ")),
        "{response}"
    );
    assert_eq!(response.matches("HTTP/1.1").count(), 1);
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    if status == 200 {
        serde_json::from_str(body).unwrap()
    } else {
        assert!(body.is_empty());
        Value::Null
    }
}

pub(super) async fn check() {
    let index = Index::default();
    let app = Router::new()
        .fallback(post(|headers: HeaderMap, state, uri, body| async move {
            assert!(!headers.contains_key("x-caller"));
            assert!(!headers.contains_key("x-meeseeks-documents"));
            if headers["authorization"] != "Bearer fixture-only" {
                return (StatusCode::UNAUTHORIZED, "private upstream error").into_response();
            }
            handle(state, uri, body).await.into_response()
        }))
        .with_state(index.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gate.json");
    let config = json!({"url":url, "token":"fixture-only","banks":[BANK]});
    meeseeks_device::save_private(&file, &config).unwrap();
    let path = format!("/v1/default/banks/{BANK}/memories");
    let note = json!({"items":[{"content":"Approved","document_id":DOC,"update_mode":"replace"}],"async":false});
    let query = json!({"query":"Explicit","budget":"low","max_tokens":256,"trace":false,"include":{"entities":null}});
    let write = post_request(&path, &note);
    let search = post_request(&format!("{path}/recall"), &query);
    let with_tags = |request: &str, ids: &str| {
        request.replace(
            "Host: caller",
            &format!("Host: caller\r\nX-Meeseeks-Documents: {ids}"),
        )
    };
    for malformed in [
        String::new(),
        DOC.to_uppercase(),
        format!("{DOC},"),
        format!("{DOC}, {DOC}"),
        format!("{DOC},not-an-id"),
        format!("{DOC},{DOC}"),
        format!("{DOC}\r\nX-Meeseeks-Documents: {DOC}"),
        (1..=65)
            .map(|i| format!("6655c4c3-aead-4666-9aa5-a4c22886{i:04}"))
            .collect::<Vec<_>>()
            .join(","),
    ] {
        send(&file, &with_tags(&search, &malformed), 400).await;
    }
    send(&file, &with_tags(&write, DOC), 400).await;
    assert!(index.calls.lock().unwrap().is_empty());
    assert_eq!(
        send(&file, &format!("{write}{write}"), 200).await,
        json!({"bank_id":BANK,"success":true,"items_count":1,"async":false,"tagged_document":DOC})
    );
    assert_eq!(
        send(&file, &search, 200).await,
        json!({"results":[{"document_id":DOC}]})
    );
    // Older Core installations send the same private request. The gate can look
    // past older versions while still returning only IDs.
    let mut upstream = query.clone();
    upstream["max_tokens"] = json!(1024);
    let mut indexed = note.clone();
    indexed["items"][0]["tags"] = json!([DOC]);
    assert_eq!(
        *index.calls.lock().unwrap(),
        [
            (BANK.to_owned(), indexed),
            (BANK.to_owned(), upstream.clone())
        ]
    );
    assert_eq!(
        send(&file, &with_tags(&search, DOC), 200).await,
        json!({"results":[{"document_id":DOC}]})
    );
    upstream["tags"] = json!([DOC]);
    upstream["tags_match"] = json!("any_strict");
    assert_eq!(index.calls.lock().unwrap().last().unwrap().1, upstream);
    let full = (1..=64)
        .map(|i| format!("6655c4c3-aead-4666-9aa5-a4c22886{i:04}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut longest = query.clone();
    longest["query"] = json!("\"".repeat(512));
    let request = post_request(&format!("{path}/recall"), &longest);
    assert_eq!(
        send(&file, &with_tags(&request, &full), 200).await,
        json!({"results":[]})
    );
    let padded = post_request(
        &format!("{path}/recall"),
        format!("{}{longest}", " ".repeat(800)),
    );
    send(&file, &with_tags(&padded, &full), 400).await;

    send(&file, &write.replace("-sales", "-chad"), 403).await;
    let mut invalid = note.clone();
    invalid["items"][0]["content"] = json!("a".repeat(513));
    let mut extra = query.clone();
    extra["include"]["chunks"] = json!(true);
    for bad in [
        write.replace("POST ", "PUT "),
        write.replace("memories ", "memories?admin "),
        write.replace("POST /", "POST http://caller/"),
        write.replace("replace", "invalid"),
        write.replace("6655c4c3", "x655c4c3"),
        post_request(&path, &invalid),
        search.replace("Explicit", "        "),
        post_request(&format!("{path}/recall"), &extra),
        post_request(&path, format!("{}{note}", " ".repeat(4096))),
        search.replace("/recall ", "/reflect "),
        search.replace("256", "999"),
    ] {
        send(&file, &bad, 400).await;
    }
    send(&file, &write[..write.len() - 1], 408).await;
    let mut outage = query;
    outage["query"] = json!("outage");
    send(
        &file,
        &post_request(&format!("{path}/recall"), &outage),
        502,
    )
    .await;
    for (key, value) in [
        ("url", json!("http://localhost:8888")),
        ("url", json!("unix:///run/meeseeks-memory.sock")),
        ("banks", json!([BANK, BANK])),
        ("banks", json!([BANK, "bad"])),
        ("banks", json!([])),
        ("token", json!(" ")),
        ("token", Value::Null),
    ] {
        let mut bad = config.clone();
        bad[key] = value;
        fs::write(&file, bad.to_string()).unwrap();
        send(&file, &search, 503).await;
    }
    fs::write(&file, config.to_string().replace("fixture-only", "wrong")).unwrap();
    send(&file, &search, 502).await;
    fs::write(&file, config.to_string()).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
    send(&file, &search, 503).await;
    let calls = index.calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[3].1["tags"].as_array().unwrap().len(), 64);
    assert_eq!(calls[3].1["tags_match"], "any_strict");
    server.abort();
}

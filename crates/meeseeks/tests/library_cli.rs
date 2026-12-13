#![cfg(unix)]

use anyhow::{Result, ensure};
use meeseeks_device::{REQUEST_LIMIT, fingerprint};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
    process::Command,
    time::timeout,
};

// Intercept the same-user socket so the real binary cannot reach a running profile.
async fn run(
    args: &[&str],
    input: &str,
    reply: impl Fn(&Value) -> Value,
) -> Result<(Output, Vec<Value>)> {
    let home = tempfile::tempdir()?;
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700))?;
    let socket = UnixListener::bind(home.path().join("core.sock"))?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_meeseeks"))
        .env_clear()
        .env("MEESEEKS_HOME", home.path())
        .env("PATH", home.path())
        .args(args)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let output = async {
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .await;
        child.wait_with_output().await
    };
    tokio::pin!(output);
    let mut calls = Vec::new();
    timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                result = &mut output => return Ok((result?, calls)),
                stream = socket.accept() => {
                    let (mut stream, _) = stream?;
                    let mut line = String::new();
                    BufReader::new(&mut stream).read_line(&mut line).await?;
                    let request: Value = serde_json::from_str(&line)?;
                    let response = reply(&request);
                    calls.push(request);
                    stream.write_all(format!("{response}\n").as_bytes()).await?;
                }
            }
        }
    })
    .await?
}

fn data(output: Output) -> Result<Value> {
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    ensure!(output.stderr.is_empty());
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn owner(request: &Value, kind: &str, data: &Value) -> Value {
    json!({"Ok":{"request":request["request"],"response":{"kind":kind,"data":data}}})
}

#[tokio::test]
async fn lists_and_audits_print_only_the_requested_data() -> Result<()> {
    for (args, operation, expected) in [
        (
            vec!["skills", "list"],
            json!({"kind":"skills"}),
            json!({"catalog":[],"snapshot":{"revision":7,"installed":[],"assignments":[]}}),
        ),
        (
            vec!["connections", "list"],
            json!({"kind":"connections"}),
            json!({"revision":5,"approval_revision":2,"approvals":[{"agent":"sales","id":"prices","enabled":true,"label":"Prices"}]}),
        ),
        (
            vec!["skills", "audit"],
            json!({"kind":"skill_audit","limit":20}),
            json!([]),
        ),
        (
            vec!["connections", "audit", "100"],
            json!({"kind":"connection_audit","limit":100}),
            json!([]),
        ),
    ] {
        let (output, calls) = run(&args, "", |r| {
            owner(r, operation["kind"].as_str().unwrap(), &expected)
        })
        .await?;
        assert_eq!(data(output)?, expected);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["op"], "library_owner");
        assert_eq!(calls[0]["operation"], operation);
        assert!(calls[0]["request"].as_str().is_some_and(|v| !v.is_empty()));
    }
    Ok(())
}

#[tokio::test]
async fn submit_only_pins_capabilities_for_current_positive_settings() -> Result<()> {
    for (version, revision, agent, expected) in [
        (4, json!(13), "chad", json!(13)),
        (4, json!(13), "sales", json!(13)),
        (4, json!(0), "sales", Value::Null),
        (4, json!(-1), "chad", Value::Null),
        (4, Value::Null, "chad", Value::Null),
        (3, json!(13), "sales", Value::Null),
    ] {
        let args = [
            "submit",
            "--agent",
            agent,
            "--id",
            "chat.42",
            "Compare quotes",
        ];
        let (output, calls) = run(&args, "", |request| match request["op"].as_str().unwrap() {
            "roster" => json!({"Ok":{"revision":8,"main":"chad","agents":[
                {"id":"chad","name":"Chad","role":"Main","archived":false,"soul_revision":1},
                {"id":"sales","name":"Sales","role":"Research","archived":false,"soul_revision":1}
            ]}}),
            "memory_owner" => json!({"Ok":{
                "agent":agent,"context_version":version,"context_revision":revision,
                "capture":{"enabled":true,"revision":2}
            }}),
            "submit" => json!({"Ok":{"id":42}}),
            _ => panic!("Unexpected request"),
        })
        .await?;
        assert_eq!(data(output)?, json!({"id":42}));
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1]["agent"], agent);
        let grant = &calls[2]["context"];
        assert_eq!(grant["capability_revision"], expected);
        assert_eq!(grant["capture_revision"], 2);
        assert_eq!(
            grant["roster_revision"],
            if agent == "chad" {
                json!(8)
            } else {
                Value::Null
            }
        );
    }
    Ok(())
}

#[tokio::test]
async fn apply_checks_the_request_and_target_before_printing_a_receipt() -> Result<()> {
    for (area, kind, change, receipt) in [
        (
            "skills",
            "skill",
            json!({"action":"add","id":"decision-brief","version":"1.0.0","agent":"sales","group":"Reports"}),
            json!({"revision":8,"actor":null,"action":"add","id":"decision-brief","version":"1.0.0",
                "agent":"sales","group":"Reports","enabled":true,"digest":"a".repeat(64),"at_ms":20}),
        ),
        (
            "connections",
            "connection",
            json!({"id":"prices","agent":"sales","enabled":false}),
            json!({"revision":8,"approval_revision":3,"actor":null,"id":"prices","agent":"sales","enabled":false,"at_ms":20}),
        ),
    ] {
        let args = [area, "apply", "r.7", "7"];
        let input = change.to_string();
        let (output, calls) = run(&args, &input, |r| owner(r, kind, &receipt)).await?;
        assert_eq!(data(output)?, receipt);
        assert_eq!(
            calls,
            vec![json!({"op":"library_owner","request":"r.7","operation":{
                "kind":kind,"expected_revision":7,"change":change
            }})]
        );
        for (path, value) in [
            ("/Ok/request", json!("other")),
            ("/Ok/response/data/agent", json!("chad")),
            ("/Ok/response/data/revision", json!(7)),
        ] {
            let (output, calls) = run(&args, &input, |r| {
                let mut bad = owner(r, kind, &receipt);
                *bad.pointer_mut(path).unwrap() = value.clone();
                bad
            })
            .await?;
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
            assert_eq!(calls.len(), 1);
        }
    }
    Ok(())
}

const PRIVATE: &str = "synthetic-private-marker";

fn package() -> Value {
    let content = format!(
        "---\nname: shipping\ndescription: Check delivery windows.\nlicense: MIT\n---\nCompare dates. {PRIVATE}\n"
    );
    json!({"id":"shipping","version":"1.0.0","source":"local:logistics","license":"MIT",
        "access":["lookup.prices"],"digest":fingerprint(&content),"content":content})
}

fn rejected(output: Output) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains(PRIVATE));
}

#[tokio::test]
async fn imports_use_the_local_route_and_print_only_a_verified_receipt() -> Result<()> {
    let args = ["skills", "import", "admit.2", "2"];
    let package = package();
    let receipt = json!({"revision":3,"actor":null,"action":"import","agent":null,
        "id":"shipping","version":"1.0.0","digest":package["digest"],"group":null,"enabled":null,"at_ms":70});
    let input = package.to_string();
    let mut extra = receipt.clone();
    extra["content"] = json!(PRIVATE);
    let (output, calls) = run(&args, &input, |_| json!({"Ok":extra})).await?;
    assert_eq!(data(output)?, receipt);
    assert_eq!(
        calls,
        vec![
            json!({"op":"import_skill","request":"admit.2","expected_revision":2,"package":package})
        ]
    );
    let mut mismatch = receipt;
    mismatch["digest"] = json!(PRIVATE);
    for bad in [
        json!({"Ok":mismatch}),
        json!({"Ok":{"action":PRIVATE}}),
        json!({"Err":PRIVATE}),
    ] {
        let (output, calls) = run(&args, &input, |_| bad.clone()).await?;
        rejected(output);
        assert_eq!(calls.len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn invalid_or_oversized_inputs_never_contact_core_or_print_private_fields() -> Result<()> {
    let mut altered = package();
    altered["content"] = json!(PRIVATE);
    let mut unreviewed = package();
    unreviewed["license"] = json!(PRIVATE);
    let mut extra = package();
    extra[PRIVATE] = json!(true);
    let import = vec!["skills", "import", "review.1", "0"];
    let apply = vec!["skills", "apply", "assign.1", "0"];
    for (args, input) in [
        (import.clone(), altered.to_string()),
        (import.clone(), unreviewed.to_string()),
        (import.clone(), extra.to_string()),
        (
            import.clone(),
            format!("{}{}", package(), " ".repeat(REQUEST_LIMIT)),
        ),
        (import, format!("{} {{}}", package())),
        (
            vec!["skills", "import", "bad/id", "1"],
            package().to_string(),
        ),
        (
            vec!["skills", "import", "review.1", "-1"],
            package().to_string(),
        ),
        (
            vec!["connections", "import", "r", "1"],
            package().to_string(),
        ),
        (vec!["skills", "audit", "0"], String::new()),
        (vec!["connections", "audit", "101"], String::new()),
        (
            vec!["connections", "apply", "r", "1"],
            json!({"agent":"sales","enabled":true,"id":"prices","path":PRIVATE}).to_string(),
        ),
        (apply.clone(), json!({"action":PRIVATE}).to_string()),
        (
            apply,
            format!(
                "{{\"action\":\"install\",\"id\":\"brief\",\"version\":\"1.0.0\"}}{}",
                " ".repeat(REQUEST_LIMIT)
            ),
        ),
    ] {
        let (output, calls) = run(&args, &input, |_| json!({"Err":PRIVATE})).await?;
        rejected(output);
        assert!(calls.is_empty(), "{args:?}");
    }
    Ok(())
}

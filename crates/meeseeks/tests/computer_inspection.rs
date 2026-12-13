use anyhow::Result;
use meeseeks_computer::{
    Files, MAX_FILE_BYTES, MAX_FILES, MAX_NAME_BYTES, MAX_TOTAL_BYTES, valid_name, validate_files,
};
use meeseeks_device::{
    Agent,
    computer::{Confirmation, FileInfo, Operation, Query, Response, Status},
};

#[test]
fn inspection_agrees_with_worker_file_limits() {
    let check = |operation| Query {
        request: "inspect".into(),
        agent: Agent::Sales,
        operation,
    };
    let valid = |name: String| {
        assert_eq!(
            check(Operation::Read { name: name.clone() })
                .to_request()
                .is_ok(),
            valid_name(&name),
            "{name:?}"
        );
    };
    for byte in 0..=127u8 {
        let ch = char::from(byte);
        valid(format!("{ch}a"));
        valid(format!("a{ch}"));
    }
    valid("a".repeat(MAX_NAME_BYTES));
    valid("a".repeat(MAX_NAME_BYTES + 1));

    let confirm = |response| Confirmation {
        request: "inspect".into(),
        agent: Agent::Sales,
        response,
    };
    for (count, size) in [
        (1, MAX_FILE_BYTES),
        (1, MAX_FILE_BYTES + 1),
        (MAX_FILES, 1),
        (MAX_FILES + 1, 1),
        (MAX_FILES, MAX_TOTAL_BYTES / MAX_FILES),
        (MAX_FILES, MAX_TOTAL_BYTES / MAX_FILES + 1),
    ] {
        let files: Files = (0..count)
            .map(|n| (format!("file{n}"), "a".repeat(size)))
            .collect();
        let status = Status {
            revision: 1,
            files: files
                .iter()
                .map(|(name, text)| FileInfo {
                    name: name.clone(),
                    bytes: text.len(),
                })
                .collect(),
            last: None,
        };
        let reply = confirm(Response::Status {
            available: false,
            status,
        });
        assert_eq!(
            reply.verify(&check(Operation::Status)).is_ok(),
            validate_files(&files).is_ok()
        );
        if count == 1 {
            let reply = confirm(Response::File {
                name: "file0".into(),
                text: files["file0"].clone(),
            });
            assert_eq!(
                reply
                    .verify(&check(Operation::Read {
                        name: "file0".into()
                    }))
                    .is_ok(),
                validate_files(&files).is_ok()
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_prints_only_the_requested_agents_verified_data() -> Result<()> {
    use serde_json::{Value, json};
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::UnixListener,
        process::Command,
        time::timeout,
    };
    let home = tempfile::tempdir()?;
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700))?;
    let socket = UnixListener::bind(home.path().join("core.sock"))?;
    let command = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_meeseeks"));
        cmd.env_clear()
            .env("MEESEEKS_HOME", home.path())
            .arg("computer")
            .args(args)
            .kill_on_drop(true);
        cmd
    };
    for (args, operation, kind, data) in [
        (
            vec!["status", "sales"],
            json!({"kind":"status"}),
            "status",
            json!({"available":false,"status":{"revision":0,"files":[],"last":null}}),
        ),
        (
            vec!["read", "sales", "report.csv"],
            json!({"kind":"read","name":"report.csv"}),
            "file",
            json!({"name":"report.csv","text":"A,4\n"}),
        ),
        (
            vec!["audit", "sales"],
            json!({"kind":"audit","limit":20}),
            "audit",
            json!([]),
        ),
        (
            vec!["audit", "sales", "1"],
            json!({"kind":"audit","limit":1}),
            "audit",
            json!([]),
        ),
    ] {
        for agent in ["sales", "chad"] {
            let mut child = command(&args);
            let serve = async {
                let (mut stream, _) = socket.accept().await?;
                let mut line = String::new();
                BufReader::new(&mut stream).read_line(&mut line).await?;
                let call: Value = serde_json::from_str(&line)?;
                assert_eq!(call["op"], "computer_owner");
                assert_eq!(call["agent"], "sales");
                assert_eq!(call["operation"], operation);
                let reply = json!({"Ok":{"request":call["request"],"agent":agent,
                    "response":{"kind":kind,"data":data}}});
                stream.write_all(format!("{reply}\n").as_bytes()).await?;
                Ok::<_, anyhow::Error>(())
            };
            let (output, served) = timeout(Duration::from_secs(8), async {
                tokio::join!(child.output(), serve)
            })
            .await?;
            served?;
            let output = output?;
            if agent == "sales" {
                assert!(output.status.success());
                assert_eq!(serde_json::from_slice::<Value>(&output.stdout)?, data);
            } else {
                assert!(!output.status.success());
                assert!(output.stdout.is_empty());
                assert!(!String::from_utf8_lossy(&output.stderr).contains("A,4"));
            }
        }
    }
    for args in [
        vec!["run", "sales"],
        vec!["read", "sales", "../file"],
        vec!["audit", "sales", "0"],
    ] {
        let mut child = command(&args);
        let output = tokio::select! {
            result = child.output() => result?,
            _ = socket.accept() => panic!("Invalid inspection reached Core."),
        };
        assert!(!output.status.success() && output.stdout.is_empty());
    }
    Ok(())
}

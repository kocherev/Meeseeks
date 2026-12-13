use std::env;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::tempdir;

#[cfg(unix)]
#[path = "support/service.rs"]
mod service;

fn binary() -> std::path::PathBuf {
    // Both the recovery drill and a guest restart test stage sibling binaries.
    let me = env::current_exe().unwrap().canonicalize().unwrap();
    if matches!(me.file_name().unwrap().to_str(), Some("codex" | "restart")) {
        me.with_file_name("meeseeks")
    } else {
        env!("CARGO_BIN_EXE_meeseeks").into()
    }
}

fn main() {
    #[cfg(unix)]
    match env::args().nth(1).as_deref() {
        Some("--verify-computer") => return service::computer::check(true),
        Some("--verify-no-computer") => return service::computer::check(false),
        _ => (),
    }
    if env::args().nth(1).as_deref() == Some("login") {
        check_home();
        return;
    }
    if env::args().nth(1).as_deref() == Some("app-server") {
        return server();
    }
    let home = tempdir().unwrap();
    let home = home.path();
    let runtime = home.join(format!("codex{}", env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(env::current_exe().unwrap(), &runtime).unwrap();
        assert!(
            Command::new(binary())
                .env("MEESEEKS_HOME", home)
                .env("PATH", home)
                .env("CODEX_HOME", home.join("personal"))
                .env("CODEX_SQLITE_HOME", home.join("desktop"))
                .arg("login")
                .status()
                .unwrap()
                .success(),
            "Isolated login failed"
        );
    }
    #[cfg(not(unix))]
    std::fs::copy(env::current_exe().unwrap(), runtime).unwrap();

    #[cfg(unix)]
    service::check();
    let run = |case: &str, message: &str, success: bool| {
        let mut child = Command::new(binary())
            .env("MEESEEKS_HOME", home)
            .env("PATH", home)
            .env("SCENARIO", case)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{message}\n/status\n/exit").unwrap();
        #[cfg(unix)]
        if case == "interrupt" {
            use std::io::Read;
            // The server waits for turn/interrupt before completing the first reply.
            let mut prefix = [0; 7];
            child
                .stdout
                .as_mut()
                .unwrap()
                .read_exact(&mut prefix)
                .unwrap();
            assert_eq!(&prefix, b"Working");
            assert!(
                Command::new("kill")
                    .args(["-INT", &child.id().to_string()])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let result = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        let text = format!("{stdout}{}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(result.status.success(), success, "{case}: {text}");
        assert!(!text.contains("PRIVATE"), "{case}: {text}");
        assert!(
            !stdout.contains("tokens in") && !stdout.contains("compaction"),
            "{case}: {text}"
        );
        text
    };

    assert!(run("signed-out", "Hello", false).contains("meeseeks login"));
    assert!(run("unsafe", "Hello", false).contains("read-only"));
    let first = run("start", "Remember plum", true);
    assert_eq!(first.matches("Got it.").count(), 1, "{first}");
    assert!(first.contains("thread-A"), "{first}");
    assert_eq!(
        first
            .matches("Reported turn · 42 tokens in (12 cached) · 3 out · 1 compaction")
            .count(),
        1,
        "{first}"
    );
    std::fs::write(home.join("instructions.md"), "Keep it brief.").unwrap();
    assert!(run("missing", "Recall", false).contains("Could not resume"));
    assert!(run("mismatch", "Recall", false).contains("different thread"));
    assert!(run("external", "Recall", false).contains("external tools"));
    assert!(run("disconnect", "Recall", false).contains("disconnected"));
    assert!(run("failed", "Recall", false).contains("usage limit"));
    let recovered = run("lost-events", "Recall\nContinue", true);
    assert_eq!(recovered.matches("plum").count(), 1, "{recovered}");
    assert!(
        recovered.contains("Turn usage unavailable · 1 compaction"),
        "{recovered}"
    );
    assert!(
        recovered.contains("Continuing") && !recovered.contains("Reported turn"),
        "{recovered}"
    );
    #[cfg(unix)]
    {
        let text = run("interrupt", "Wait\nContinue", true);
        assert!(
            text.contains("interrupted") && text.contains("Continuing"),
            "{text}"
        );
    }
    let resumed = run("resume", "Recall", true);
    assert!(resumed.contains("plum"));
    assert!(
        resumed
            .contains("Turn usage unavailable · last reported · 42 tokens in (12 cached) · 3 out")
            && !resumed.contains("10042"),
        "{resumed}"
    );
    println!("Restart, failed recovery, account and policy checks passed.");
}

fn check_home() {
    let home = std::path::PathBuf::from(env::var_os("MEESEEKS_HOME").unwrap())
        .canonicalize()
        .unwrap()
        .join("runtime");
    assert!(home.is_dir());
    for key in ["CODEX_HOME", "CODEX_SQLITE_HOME"] {
        assert_eq!(env::var_os(key).unwrap(), home.as_os_str());
    }
}

fn server() {
    check_home();
    assert!(env::args().any(|arg| arg == "features.sleep_tool=false"));
    let case = env::var("SCENARIO").unwrap();
    let mut input = io::stdin().lock().lines();
    let mut next = || serde_json::from_str::<Value>(&input.next().unwrap().unwrap()).unwrap();
    let mut request = |method: &str, result: Value| {
        let msg = next();
        assert_eq!(msg["method"], method);
        if !msg["id"].is_null() {
            println!("{}", json!({"id":msg["id"],"result":result}));
        }
        msg["params"].clone()
    };
    request("initialize", json!({}));
    request("initialized", Value::Null);
    let account = (case != "signed-out").then(|| json!({"type":"chatgpt","email":"PRIVATE"}));
    request(
        "account/read",
        json!({"account":account,"requiresOpenaiAuth":true}),
    );
    if case == "signed-out" {
        return;
    }
    request(
        "config/read",
        json!({"config":{"mcp_servers":{"demo":{}},"plugins":{"test":{}}}}),
    );

    assert!(env::var_os("MEESEEKS_HINDSIGHT_CONFIG").is_none());
    let opening = next();
    let params = &opening["params"];
    assert_eq!(params["cwd"], env::current_dir().unwrap().to_str().unwrap());
    assert_eq!(
        Path::new(params["cwd"].as_str().unwrap())
            .file_name()
            .unwrap(),
        "workspace"
    );
    assert_eq!(params["config"]["mcp_servers"]["demo"]["enabled"], false);
    assert_eq!(params["config"]["plugins"]["test"]["enabled"], false);
    assert_eq!(params["sandbox"], "read-only");
    assert_eq!(params["approvalPolicy"], "never");
    let home = std::path::PathBuf::from(env::var_os("MEESEEKS_HOME").unwrap())
        .canonicalize()
        .unwrap();
    let sales =
        case == "service" && env::current_dir().unwrap() == home.join("agents/sales/workspace");
    let path = env::current_dir().unwrap();
    let key = if path == home.join("workspace") {
        "chad"
    } else {
        path.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
    };
    let custom = key != "chad" && key != "sales";
    let expected: Value = std::fs::read(home.join("expected-agents.json"))
        .ok()
        .map(|data| serde_json::from_slice(&data).unwrap())
        .unwrap_or_default();
    let expected_main = expected["main"].as_str().unwrap_or("chad") == key;
    let custom_thread = format!("thread-{key}");
    let log = if key == "chad" {
        "sends".into()
    } else {
        format!("sends-{key}")
    };
    let ephemeral = params["ephemeral"] == true;
    let isolated = ephemeral && home.join("check-handoffs").exists();
    let after_forget = home.join("new-context").exists() && key == "chad";
    let after_library = home.join("new-sales").exists() && sales;
    let thread = if isolated {
        if expected_main {
            "thread-main-review"
        } else {
            "thread-peer"
        }
    } else if after_library {
        "thread-new-sales"
    } else if after_forget {
        "thread-new"
    } else if ephemeral {
        "thread-review"
    } else if custom {
        custom_thread.as_str()
    } else if sales {
        "thread-sales"
    } else {
        "thread-A"
    };
    if case == "service" {
        if custom || sales {
            assert!(key.parse::<meeseeks_device::Agent>().is_ok());
            assert_eq!(path, home.join("agents").join(key).join("workspace"));
        } else {
            assert_eq!(path, home.join("workspace"));
        }
        if ephemeral {
            assert_eq!(opening["method"], "thread/start");
            assert!(params["threadId"].is_null());
            assert!(
                !params["developerInstructions"]
                    .as_str()
                    .unwrap()
                    .contains("Private chat canary")
            );
        } else if after_library && !home.join("sales-rotated").exists() {
            assert_eq!(opening["method"], "thread/start");
            assert!(params["threadId"].is_null());
            std::fs::write(home.join("sales-rotated"), b"").unwrap();
        } else if after_forget && !home.join("new-started").exists() {
            assert_eq!(opening["method"], "thread/start");
            assert!(params["threadId"].is_null());
            std::fs::write(home.join("new-started"), b"").unwrap();
        } else if std::fs::read_to_string(home.join(&log))
            .is_ok_and(|log| log.is_empty() || log.lines().any(|s| s != "selection"))
        {
            assert_eq!(opening["method"], "thread/resume");
            assert_eq!(params["threadId"], thread);
        } else {
            assert_eq!(opening["method"], "thread/start");
        }
    } else if matches!(case.as_str(), "start" | "unsafe") {
        assert_eq!(opening["method"], "thread/start");
    } else {
        assert_eq!(opening["method"], "thread/resume");
        assert_eq!(params["threadId"], "thread-A");
        assert!(
            params["developerInstructions"]
                .as_str()
                .unwrap()
                .contains("Keep it brief.")
        );
    }
    let instructions = params["developerInstructions"].as_str().unwrap();
    if isolated {
        assert!(instructions.contains("isolated assignment"));
        assert!(!instructions.contains("mcp__meeseeks"));
        assert!(!instructions.contains("CANARY"));
    }
    let name = expected[key]["name"]
        .as_str()
        .unwrap_or(if sales { "Sales" } else { "Chad" });
    assert!(instructions.starts_with(&format!("You are {name},")));
    if let Some(soul) = expected[key]["soul"].as_str() {
        assert!(instructions.contains(soul));
    }
    if isolated && let Some(role) = expected[key]["role"].as_str() {
        assert!(instructions.contains(role));
    }
    if isolated && home.join("pause-opening").exists() {
        std::fs::write(home.join("paused"), b"").unwrap();
        assert!(input.next().is_none());
        std::fs::write(home.join("interrupted"), b"").unwrap();
        return;
    }
    if case == "missing" {
        println!(
            "{}",
            json!({"id":opening["id"],"error":{"code":-32600,"message":"PRIVATE"}})
        );
        return;
    }
    let id = if case == "mismatch" {
        "thread-B"
    } else {
        thread
    };
    let sandbox = if case == "unsafe" {
        "workspaceWrite"
    } else {
        "readOnly"
    };
    println!(
        "{}",
        json!({"id":opening["id"],"result":{
            "thread":{"id":id,"ephemeral":ephemeral},"model":"test","modelProvider":"openai",
            "cwd":params["cwd"],"sandbox":{"type":sandbox},"approvalPolicy":"never"
        }})
    );
    if matches!(case.as_str(), "mismatch" | "unsafe") {
        return;
    }
    let check = next();
    assert_eq!(check["method"], "mcpServerStatus/list");
    assert_eq!(check["params"]["threadId"], id);
    if case == "external" {
        println!(
            "{}",
            json!({"id":check["id"],"result":{"data":[{"runtimeStatus":"connected"}]}})
        );
        return;
    }
    let mut servers = vec![json!({"runtimeStatus":"disabled"})];
    let tools = &params["config"]["mcp_servers"]["meeseeks"];
    if case == "service" && !ephemeral {
        assert_eq!(
            Path::new(tools["command"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            binary().canonicalize().unwrap()
        );
        assert_eq!(tools["env"]["MEESEEKS_HOME"], home.to_str().unwrap());
        assert_eq!(tools["required"], true);
        let mut allowed = json!({"reminders":{"name":"reminders"},"memory":{"name":"memory"},"history":{"name":"history"},"library":{"name":"library"},"computer":{"name":"computer"}});
        assert!(instructions.contains("mcp__meeseeks__memory"));
        assert!(instructions.contains("mcp__meeseeks__history"));
        assert!(instructions.contains("mcp__meeseeks__library"));
        assert!(instructions.contains("mcp__meeseeks__computer"));
        assert_eq!(
            instructions.contains("mcp__meeseeks__agents"),
            expected_main
        );
        if expected_main {
            assert_eq!(
                tools["tools"],
                json!({"reminders":{"approval_mode":"approve"},"agents":{"approval_mode":"approve"},"memory":{"approval_mode":"approve"},"history":{"approval_mode":"approve"},"library":{"approval_mode":"approve"},"delegate":{"approval_mode":"approve"},"computer":{"approval_mode":"approve"}})
            );
            assert_eq!(tools["args"], json!(["owner-mcp"]));
            assert_eq!(
                tools["enabled_tools"],
                json!([
                    "reminders",
                    "agents",
                    "memory",
                    "history",
                    "delegate",
                    "library",
                    "computer"
                ])
            );
            allowed["agents"] = json!({"name":"agents"});
            allowed["delegate"] = json!({"name":"delegate"});
            assert!(instructions.contains("mcp__meeseeks__delegate"));
        } else {
            assert_eq!(
                tools["tools"],
                json!({"reminders":{"approval_mode":"approve"},"memory":{"approval_mode":"approve"},"history":{"approval_mode":"approve"},"library":{"approval_mode":"approve"},"computer":{"approval_mode":"approve"}})
            );
            assert_eq!(tools["args"], json!(["reminder-mcp"]));
            assert!(!instructions.contains("mcp__meeseeks__delegate"));
            assert_eq!(
                tools["enabled_tools"],
                json!(["reminders", "memory", "history", "library", "computer"])
            );
        }
        servers.push(json!({"name":"meeseeks","runtimeStatus":"connected","tools":allowed}));
    } else {
        assert!(tools.is_null());
    }
    println!("{}", json!({"id":check["id"],"result":{"data":servers}}));
    #[cfg(unix)]
    if case == "service" {
        let refresh = home.join(format!("refresh-{key}"));
        if home.join("upgrade").exists() || refresh.exists() {
            let update = next();
            assert_eq!(update["method"], "thread/inject_items");
            assert_eq!(update["params"]["threadId"], id);
            let item = &update["params"]["items"][0];
            assert_eq!(item["role"], "developer");
            assert!(
                item["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("mcp__meeseeks__reminders")
            );
            assert!(
                item["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .ends_with(instructions)
            );
            std::fs::remove_file(if refresh.exists() {
                refresh
            } else {
                home.join("upgrade")
            })
            .unwrap();
            println!("{}", json!({"id":update["id"],"result":{}}));
        }
        return service::turns(input, thread, sales);
    }
    if case == "disconnect" {
        let update = next();
        assert_eq!(update["method"], "thread/inject_items");
        assert!(
            update["params"]["items"][0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("Keep it brief.")
        );
        println!("{}", json!({"id":update["id"],"result":{}}));
    }
    let turn = next();
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["threadId"], id);
    println!(
        "{}",
        json!({"id":turn["id"],"result":{"turn":{"id":"turn-1"}}})
    );
    if case == "disconnect" {
        return;
    }
    println!(
        "{}",
        json!({"id":"approve","method":"item/commandExecution/requestApproval","params":{}})
    );
    let refusal = next();
    assert_eq!(refusal["id"], "approve");
    assert_eq!(refusal["result"]["decision"], "decline");

    let emit = |method: &str, mut params: Value| {
        if params["threadId"].is_null() {
            params["threadId"] = json!(id);
        }
        println!("{}", json!({"method":method,"params":params}));
    };
    let tokens = |input, cached, output| {
        json!({
            "inputTokens":input,"cachedInputTokens":cached,
            "outputTokens":output,"totalTokens":input+output
        })
    };
    if case == "lost-events" {
        // Only the persisted turn contains the answer. Bound the test if the client never checks.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(12));
            std::process::exit(1);
        });
        emit(
            "item/started",
            json!({"turnId":"turn-1","item":{"type":"reasoning","id":"r"}}),
        );
        // The last snapshot before a stream gap may omit the call that produced the answer.
        emit(
            "thread/tokenUsage/updated",
            json!({"turnId":"turn-1","tokenUsage":{"total":tokens(30, 9, 2)}}),
        );
        let query = next();
        assert_eq!(query["method"], "thread/turns/list");
        assert_eq!(query["params"]["threadId"], id);
        assert_eq!(query["params"]["limit"], 1);
        assert_eq!(query["params"]["itemsView"], "full");
        println!(
            "{}",
            json!({"id":query["id"],"result":{"data":[{
                "id":"turn-1","status":"completed","items":[
                    {"type":"userMessage","text":"PRIVATE"},
                    {"type":"contextCompaction","id":"PRIVATE"},
                    {"type":"agentMessage","id":"answer","text":"plum"}
                ]
            }]}})
        );
    }
    if case == "failed" {
        emit(
            "turn/completed",
            json!({"turn":{"id":"turn-1","status":"failed",
            "error":{"codexErrorInfo":"usageLimitExceeded","message":"PRIVATE"}}}),
        );
        return;
    }
    if case == "interrupt" {
        emit(
            "item/agentMessage/delta",
            json!({"turnId":"turn-1","itemId":"a","delta":"Working"}),
        );
        let stop = next();
        assert_eq!(stop["method"], "turn/interrupt");
        assert_eq!(stop["params"], json!({"turnId":"turn-1","threadId":id}));
        println!("{}", json!({"id":stop["id"],"result":{}}));
        emit(
            "turn/completed",
            json!({"turn":{"id":"turn-1","status":"interrupted"}}),
        );
    }
    if case == "interrupt" || case == "lost-events" {
        let follow_up = next();
        assert_eq!(follow_up["method"], "turn/start");
        assert_eq!(follow_up["params"]["threadId"], id);
        assert_eq!(follow_up["params"]["input"][0]["text"], "Continue");
        emit(
            "item/agentMessage/delta",
            json!({"turnId":"turn-2","itemId":"b","delta":"Continuing"}),
        );
        println!(
            "{}",
            json!({"id":follow_up["id"],"result":{"turn":{"id":"turn-2"}}})
        );
        emit(
            "thread/tokenUsage/updated",
            json!({"turnId":"turn-2","tokenUsage":{"total":tokens(100, 39, 6)}}),
        );
        emit(
            "turn/completed",
            json!({"turn":{"id":"turn-2","status":"completed"}}),
        );
        return;
    }
    emit(
        "item/agentMessage/delta",
        json!({"turnId":"stale","itemId":"bad","delta":"PRIVATE"}),
    );
    let reply = if case == "start" {
        for chunk in ["Got ", "it."] {
            emit(
                "item/agentMessage/delta",
                json!({"turnId":"turn-1","itemId":"a","delta":chunk}),
            );
        }
        "Got it."
    } else {
        assert_eq!(turn["params"]["input"][0]["text"], "Recall");
        "plum"
    };
    emit(
        "item/completed",
        json!({"turnId":"turn-1","item":{"type":"agentMessage","id":"a","text":reply}}),
    );
    let usage = |total: Value, last: Value| {
        emit(
            "thread/tokenUsage/updated",
            json!({"turnId":"turn-1","tokenUsage":{"total":total,"last":last}}),
        );
    };
    let mut items = vec![];
    if case == "start" {
        usage(tokens(30, 9, 2), tokens(30, 9, 2));
        usage(tokens(42, 12, 3), tokens(12, 3, 1));
        // Codex can send a context-size estimate after compaction with unchanged totals.
        usage(
            tokens(42, 12, 3),
            json!({"inputTokens":0,"cachedInputTokens":0,"outputTokens":0,"totalTokens":28}),
        );
        let compact = json!({"type":"contextCompaction","id":"PRIVATE"});
        for _ in 0..2 {
            emit("item/completed", json!({"turnId":"turn-1","item":compact}));
        }
        items.push(json!({"type":"contextCompaction","id":"reconstructed"}));
        for (thread, turn) in [(id, "stale"), ("other", "turn-1")] {
            emit(
                "item/completed",
                json!({
                    "threadId":thread,"turnId":turn,"item":{"type":"contextCompaction","id":"other"}
                }),
            );
            emit(
                "thread/tokenUsage/updated",
                json!({
                    "threadId":thread,"turnId":turn,"tokenUsage":{"total":tokens(99, 22, 5)}
                }),
            );
        }
    } else {
        usage(tokens(10042, 5012, 300), tokens(42, 12, 3));
    }
    emit(
        "turn/completed",
        json!({"turn":{"id":"turn-1","status":"completed","items":items}}),
    );
}

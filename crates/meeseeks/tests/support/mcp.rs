//! Exercise the private stdio bridge with the same host metadata as an accepted Codex turn.
use super::*;
use std::io::{BufRead, BufReader, Lines};
use std::process::{ChildStdin, ChildStdout};

pub(super) struct Client {
    child: Child,
    input: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    seq: i64,
}

impl Client {
    pub fn start(home: &Path, mode: &str, expected: &[&str]) -> Self {
        let mut child = cli(home)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            input: child.stdin.take().unwrap(),
            lines: BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
            seq: 0,
        };
        client.call("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
        client.call("notifications/initialized", json!({}));
        let info = client.call("tools/list", json!({}));
        let names: Vec<_> = info["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected);
        if let Some(index) = names.iter().position(|name| *name == "agents") {
            let starter = &info["tools"][index]["inputSchema"]["properties"]["initial_skill"];
            assert_eq!(starter["type"], "object");
            assert_eq!(starter["additionalProperties"], false);
            assert_eq!(
                starter["required"],
                json!(["id", "version", "expected_revision"])
            );
        }
        client
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.seq += 1;
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if method != "notifications/initialized" {
            msg["id"] = json!(self.seq);
        }
        writeln!(self.input, "{msg}").unwrap();
        if msg["id"].is_null() {
            return Value::Null;
        }
        let response: Value = serde_json::from_str(&self.lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], self.seq);
        assert!(response["error"].is_null(), "{response}");
        response["result"].clone()
    }

    pub fn invoke(&mut self, name: &str, thread: &str, turn: &str, args: &Value) -> Value {
        self.call("tools/call",json!({"name":name,"arguments":args,
            "_meta":{"threadId":thread,"x-codex-turn-metadata":{"thread_id":thread,"turn_id":turn}}
        }))
    }

    pub fn close(mut self) {
        drop(self.input);
        assert!(self.child.wait().unwrap().success());
    }
}

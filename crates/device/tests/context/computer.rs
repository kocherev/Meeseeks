use super::Server;
use anyhow::Result;
use meeseeks_device::{
    Agent, Request,
    computer::{Confirmation, Operation, Query, Response},
    session::{Command, OwnerError, Session},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::timeout};

fn query(operation: Operation) -> Query {
    Query {
        request: "check.7".into(),
        agent: Agent::Sales,
        operation,
    }
}
fn read() -> Query {
    query(Operation::Read {
        name: "report.csv".into(),
    })
}
fn confirmation(kind: &str, data: Value) -> Value {
    json!({"request":"check.7","agent":"sales","response":{"kind":kind,"data":data}})
}
fn receipt() -> Value {
    json!({"agent":"sales","job":24,"revision":3,"phase":"committed","status":0,"at_ms":10})
}

#[test]
fn owner_can_inspect_but_never_run_or_supply_a_path() -> Result<()> {
    let wire = json!({"op":"computer_owner","request":"check.7","agent":"sales","operation":{"kind":"status"}});
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<Request>(wire.clone())?)?,
        wire
    );
    for operation in [
        json!({"kind":"run","script":"sample"}),
        json!({"kind":"status","script":"sample"}),
        json!({"kind":"audit","limit":1,"agent":"chad"}),
        json!({"kind":"read","name":"report.csv","path":"other"}),
    ] {
        let mut invalid = wire.clone();
        invalid["operation"] = operation;
        assert!(serde_json::from_value::<Request>(invalid).is_err());
    }
    for name in [
        "",
        "../file",
        "/path",
        "a/b",
        "a\\b",
        "é",
        "a\0b",
        &"a".repeat(65),
    ] {
        assert!(
            query(Operation::Read { name: name.into() })
                .to_request()
                .is_err()
        );
    }
    for limit in [0, 1, 100, 101] {
        assert_eq!(
            query(Operation::Audit { limit }).to_request().is_ok(),
            (1..=100).contains(&limit)
        );
    }
    for key in ["", "bad/id", &"k".repeat(111)] {
        assert!(Operation::Status.validate(key).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn paired_reads_reject_stale_other_agent_and_malformed_replies() -> Result<()> {
    let mut server = Server::start().await?;
    let device = server.device().await?;
    let answer = confirmation("file", json!({"name":"report.csv","text":"A,4\n"}));
    server.reply.lock().unwrap()["computer"] = answer.clone();
    assert_eq!(
        device.computer(&read()).await?,
        Response::File {
            name: "report.csv".into(),
            text: "A,4\n".into()
        }
    );
    let wire = server.calls.recv().await.unwrap();
    assert_eq!(
        wire,
        json!({"op":"computer_owner","request":"check.7","agent":"sales",
        "operation":{"kind":"read","name":"report.csv"}})
    );
    for (pointer, wrong) in [
        ("/request", json!("old")),
        ("/agent", json!("chad")),
        ("/response/data/name", json!("other")),
        ("/response/data/text", json!("a\0b")),
        ("/response/data/text", json!("a".repeat(8193))),
    ] {
        let mut altered = answer.clone();
        *altered.pointer_mut(pointer).unwrap() = wrong;
        server.reply.lock().unwrap()["computer"] = altered;
        assert!(device.computer(&read()).await.is_err(), "{pointer}");
    }
    assert!(device.computer(&query(Operation::Status)).await.is_err());
    assert!(server.submissions().is_empty());
    assert_eq!(device.cursor().await?, 0);
    Ok(())
}

#[test]
fn status_and_audit_match_the_agent_in_every_receipt() -> Result<()> {
    let verify =
        |operation, wire| serde_json::from_value::<Confirmation>(wire)?.verify(&query(operation));
    let status = confirmation(
        "status",
        json!({"available":false,"status":{
            "revision":3,"files":[{"name":"report.csv","bytes":4}],"last":receipt()
        }}),
    );
    assert!(matches!(
        verify(Operation::Status, status.clone())?,
        Response::Status {
            available: false,
            ..
        }
    ));
    for (path, value) in [
        ("/response/data/status/last/agent", json!("chad")),
        ("/response/data/status/last/status", json!(1)),
        ("/response/data/status/files/0/bytes", json!(usize::MAX)),
        ("/response/data/status/files/0/name", json!("../file")),
        ("/response/data/status/revision", json!(-1)),
    ] {
        let mut bad = status.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(verify(Operation::Status, bad).is_err(), "{path}");
    }
    let mut failed = receipt();
    failed["job"] = json!(25);
    failed["phase"] = json!("failed");
    failed["status"] = json!(1);
    // A failed attempt retains the last committed file revision.
    let audit = confirmation("audit", json!([failed, receipt()]));
    verify(Operation::Audit { limit: 2 }, audit.clone())?;
    assert!(verify(Operation::Audit { limit: 1 }, audit.clone()).is_err());
    let mut bad = audit;
    bad["response"]["data"][1]["agent"] = json!("chad");
    assert!(verify(Operation::Audit { limit: 2 }, bad).is_err());
    Ok(())
}

async fn next_reply(
    rx: &mut mpsc::UnboundedReceiver<meeseeks_device::session::Snapshot>,
) -> meeseeks_device::computer::Reply {
    loop {
        if let Some(reply) = rx.recv().await.unwrap().computer {
            return reply;
        }
    }
}

#[tokio::test]
async fn inspection_requires_online_support_and_never_caches_file_contents() -> Result<()> {
    let mut server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = json!(4);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(server.home.path().into(), move |view| {
        let _ = tx.send(view);
    });
    timeout(Duration::from_secs(10), async {
        while !rx.recv().await.unwrap().connected {}
        session.send(Command::Computer(read())).unwrap();
        let reply = next_reply(&mut rx).await;
        assert_eq!(reply.request, "check.7");
        assert_eq!(reply.agent, Agent::Sales);
        assert_eq!(reply.result, Err(OwnerError::Unavailable));
        while let Ok(call) = server.calls.try_recv() {
            assert_eq!(call["op"], "updates");
        }

        let marker = "private ephemeral text";
        {
            let mut state = server.reply.lock().unwrap();
            state["context"]["version"] = json!(5);
            state["context"]["revision"] = json!(4);
            state["computer"] = confirmation("file", json!({"name":"report.csv","text":marker}));
        }
        session.send(Command::Retry).unwrap();
        while !rx.recv().await.unwrap().supports_computer() {}
        let mut unknown = read();
        unknown.agent = Agent::generate();
        session.send(Command::Computer(unknown)).unwrap();
        let reply = next_reply(&mut rx).await;
        assert_eq!(reply.result, Err(OwnerError::Unavailable));
        session.send(Command::Computer(read())).unwrap();
        let reply = next_reply(&mut rx).await;
        assert_eq!(reply.request, "check.7");
        assert_eq!(reply.agent, Agent::Sales);
        assert_eq!(
            reply.result,
            Ok(Response::File {
                name: "report.csv".into(),
                text: marker.into()
            })
        );
        session.send(Command::Select(Agent::Sales)).unwrap();
        loop {
            let view = rx.recv().await.unwrap();
            assert!(view.computer.is_none());
            assert!(view.jobs.is_empty());
            if view.agent == Agent::Sales {
                break;
            }
        }

        {
            let mut state = server.reply.lock().unwrap();
            state["computer"] = Value::Null;
            state["hold"] = json!("updates");
        }
        session.send(Command::Computer(read())).unwrap();
        let lost = next_reply(&mut rx).await;
        assert_eq!(lost.result, Err(OwnerError::Unconfirmed));
        session.send(Command::Computer(read())).unwrap();
        let offline = next_reply(&mut rx).await;
        assert_eq!(offline.result, Err(OwnerError::Unavailable));
        let mut requests = 0;
        while let Ok(call) = server.calls.try_recv() {
            if call["op"] != "updates" {
                assert_eq!(call["op"], "computer_owner");
                assert_eq!(call["agent"], "sales");
                requests += 1;
            }
        }
        assert_eq!(requests, 2);
        for entry in std::fs::read_dir(server.home.path().join("device")).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let bytes = std::fs::read(path).unwrap();
                assert!(
                    !bytes
                        .windows(marker.len())
                        .any(|window| window == marker.as_bytes())
                );
            }
        }
    })
    .await?;
    Ok(())
}

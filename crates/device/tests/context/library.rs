use super::{Server, page};
use anyhow::Result;
use meeseeks_device::{
    Agent, Request, connections,
    library::{Operation, Query, Response},
    session::{Command, OwnerError, Session},
    skills,
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::timeout};

fn assign() -> Query {
    Query {
        request: "assign.7".into(),
        operation: Operation::Skill {
            expected_revision: 6,
            change: skills::Action::Add {
                agent: Agent::Sales,
                id: "table-check".into(),
                version: "1.0.0".into(),
                group: "Review".into(),
            },
        },
    }
}

fn assigned() -> Value {
    json!({"request":"assign.7","response":{"kind":"skill","data":{
        "revision":7,"actor":null,"action":"add","agent":"sales","id":"table-check",
        "version":"1.0.0","digest":"e".repeat(64),"group":"Review","enabled":false,"at_ms":20
    }}})
}

#[tokio::test]
async fn owner_changes_require_the_original_request_and_scoped_receipt() -> Result<()> {
    let mut server = Server::start().await?;
    let device = server.device().await?;
    server.reply.lock().unwrap()["library"] = assigned();
    let query = assign();
    let Response::Skill(receipt) = device.library(&query).await? else {
        panic!("missing receipt")
    };
    assert_eq!(receipt.agent, Some(Agent::Sales));
    let wire = server.calls.recv().await.unwrap();
    assert_eq!(
        wire,
        json!({"op":"library_owner","request":"assign.7","operation":{
            "kind":"skill","expected_revision":6,"change":{"action":"add","agent":"sales",
            "id":"table-check","version":"1.0.0","group":"Review"}
        }})
    );
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<Request>(wire.clone())?)?,
        wire
    );
    for (pointer, stale) in [
        ("/request", json!("assign.6")),
        ("/response/kind", json!("connection")),
        ("/response/data/actor", json!("chad")),
        ("/response/data/agent", json!("chad")),
        ("/response/data/revision", json!(6)),
        ("/response/data/action", json!("assign")),
        ("/response/data/id", json!("another")),
        ("/response/data/version", json!("2.0.0")),
        ("/response/data/group", json!("another")),
    ] {
        let mut other = assigned();
        *other.pointer_mut(pointer).unwrap() = stale;
        server.reply.lock().unwrap()["library"] = other;
        assert!(device.library(&query).await.is_err(), "{pointer}");
    }
    assert!(server.submissions().is_empty());
    Ok(())
}

#[test]
fn owner_envelope_denies_unknown_fields_and_checks_request_limits() {
    for request in ["", " ", "é", ".bad/", "two words", &"a".repeat(111)] {
        assert!(Operation::Skills.validate(request).is_err());
    }
    assert!(Operation::Connections.validate(&"a".repeat(110)).is_ok());
    for op in [Operation::Skills, Operation::Connections] {
        let wire = serde_json::to_value(&op).unwrap();
        assert_eq!(serde_json::from_value::<Operation>(wire).unwrap(), op);
    }
    for limit in [0, 1, 100, 101] {
        for op in [
            Operation::SkillAudit { limit },
            Operation::ConnectionAudit { limit },
        ] {
            assert_eq!(op.validate("A-a.b_1").is_ok(), (1..=100).contains(&limit));
        }
    }
    for revision in [-1, i64::MAX] {
        let mut query = assign();
        let Operation::Skill {
            expected_revision, ..
        } = &mut query.operation
        else {
            unreachable!()
        };
        *expected_revision = revision;
        assert!(query.operation.validate("overflow").is_err());
    }
    for extra in [
        json!({"kind":"skills","actor":"chad"}),
        json!({"kind":"connections","agent":"sales"}),
        json!({"kind":"connection","expected_revision":1,"change":{
            "agent":"sales","id":"prices","enabled":true,"path":"secret"}}),
        json!({"kind":"skill","expected_revision":1,"change":{
            "action":"import","id":"table-check","content":"untrusted"}}),
    ] {
        assert!(
            serde_json::from_value::<Request>(
                json!({"op":"library_owner","request":"test","operation":extra})
            )
            .is_err(),
            "{extra}"
        );
    }
}

fn disable() -> Query {
    Query {
        request: "disable.5".into(),
        operation: Operation::Connection {
            expected_revision: 4,
            change: connections::Action {
                agent: Agent::Sales,
                id: "prices".into(),
                enabled: false,
            },
        },
    }
}

fn disabled() -> Value {
    json!({"request":"disable.5","response":{"kind":"connection","data":{
        "revision":5,"approval_revision":3,"actor":null,"agent":"sales","id":"prices",
        "enabled":false,"at_ms":20
    }}})
}

#[tokio::test]
async fn connection_receipts_match_the_feed_agent_and_requested_state() -> Result<()> {
    let mut server = Server::start().await?;
    let device = server.device().await?;
    server.reply.lock().unwrap()["library"] = disabled();
    let Response::Connection(receipt) = device.library(&disable()).await? else {
        panic!("missing receipt")
    };
    assert_eq!(receipt.approval_revision, 3);
    assert_eq!(
        server.calls.recv().await.unwrap(),
        json!({"op":"library_owner","request":"disable.5",
            "operation":{"kind":"connection","expected_revision":4,"change":{
                "agent":"sales","id":"prices","enabled":false
            }}
        })
    );
    for (field, wrong) in [
        ("agent", json!("chad")),
        ("id", json!("stock")),
        ("enabled", json!(true)),
        ("actor", json!("chad")),
        ("revision", json!(6)),
        ("approval_revision", json!(0)),
    ] {
        let mut other = disabled();
        other["response"]["data"][field] = wrong;
        server.reply.lock().unwrap()["library"] = other;
        assert!(device.library(&disable()).await.is_err(), "{field}");
    }
    Ok(())
}

#[tokio::test]
async fn read_replies_are_typed_correlated_and_bounded() -> Result<()> {
    let server = Server::start().await?;
    let device = server.device().await?;
    let read = |operation| Query {
        request: "read".into(),
        operation,
    };
    let skills = json!({"kind":"skills","data":{
        "catalog":[{"id":"table-check","version":"1.0.0","description":"Compare tables",
            "source":"meeseeks","license":"LicenseRef-Meeseeks","access":[],"digest":"e".repeat(64)}],
        "snapshot":{"revision":0,"installed":[],"assignments":[]}}});
    let feeds = json!({"kind":"connections","data":{"revision":2,"approval_revision":3,
        "approvals":[{"agent":"sales","id":"prices","label":"Prices","enabled":true}]}});
    let skill = assigned()["response"]["data"].clone();
    let connection = disabled()["response"]["data"].clone();
    for (op, wire) in [
        (Operation::Skills, skills),
        (Operation::Connections, feeds),
        (
            Operation::SkillAudit { limit: 1 },
            json!({"kind":"skill_audit","data":[skill]}),
        ),
        (
            Operation::ConnectionAudit { limit: 1 },
            json!({"kind":"connection_audit","data":[connection]}),
        ),
    ] {
        let query = read(op);
        server.reply.lock().unwrap()["library"] = json!({"request":"read","response":wire});
        let response = device.library(&query).await?;
        assert_eq!(serde_json::to_value(response)?, wire);
        assert_eq!(
            device.library(&read(Operation::Skills)).await.is_ok(),
            matches!(query.operation, Operation::Skills)
        );
        server.reply.lock().unwrap()["library"]["request"] = json!("old-read");
        assert!(device.library(&query).await.is_err());
        if wire["data"].is_array() {
            let duplicate = json!([wire["data"][0], wire["data"][0]]);
            let mut excess = json!({"request":"read","response":wire});
            excess["response"]["data"] = duplicate;
            server.reply.lock().unwrap()["library"] = excess;
            assert!(device.library(&query).await.is_err());
        }
    }
    Ok(())
}

async fn next_reply(
    rx: &mut mpsc::UnboundedReceiver<meeseeks_device::session::Snapshot>,
) -> meeseeks_device::library::Reply {
    loop {
        if let Some(reply) = rx.recv().await.unwrap().library {
            return reply;
        }
    }
}

async fn next_change(server: &mut Server) -> Value {
    loop {
        let request = server.calls.recv().await.unwrap();
        if request["op"] != "updates" {
            assert_eq!(request["op"], "library_owner");
            return request;
        }
    }
}

#[tokio::test]
async fn version_gate_and_interrupted_owner_call_keep_pending_changes_out_of_chat() -> Result<()> {
    let mut server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = json!(3);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(server.home.path().into(), move |snapshot| {
        let _ = tx.send(snapshot);
    });
    timeout(Duration::from_secs(10), async {
        loop {
            let view = rx.recv().await.unwrap();
            assert!(!view.supports_library());
            if view.connected {
                break;
            }
        }
        session.send(Command::Library(assign())).unwrap();
        let reply = next_reply(&mut rx).await;
        assert_eq!(reply.request, "assign.7");
        assert_eq!(reply.result, Err(OwnerError::Unavailable));
        while let Ok(call) = server.calls.try_recv() {
            assert_eq!(call["op"], "updates");
        }

        let mut state = page();
        state["context"]["version"] = json!(4);
        state["context"]["revision"] = json!(4);
        state["hold"] = json!("library_owner");
        state["library"] = assigned();
        *server.reply.lock().unwrap() = state;
        session.send(Command::Retry).unwrap();
        while !rx.recv().await.unwrap().supports_library() {}
        session.send(Command::Library(assign())).unwrap();
        let original = next_change(&mut server).await;
        server.reply.lock().unwrap()["hold"] = Value::Null;
        session.send(Command::Library(disable())).unwrap();
        let busy = next_reply(&mut rx).await;
        assert_eq!(busy.request, "disable.5");
        assert_eq!(busy.result, Err(OwnerError::Busy));
        assert_eq!(next_change(&mut server).await, original);
        let success = next_reply(&mut rx).await;
        assert_eq!(success.request, "assign.7");
        assert!(matches!(success.result, Ok(Response::Skill(_))));
        session.send(Command::Select(Agent::Sales)).unwrap();
        loop {
            let view = rx.recv().await.unwrap();
            assert!(view.library.is_none());
            assert!(view.jobs.is_empty());
            if view.agent == Agent::Sales {
                break;
            }
        }
    })
    .await?;
    assert!(server.submissions().is_empty());
    Ok(())
}

#[tokio::test]
async fn skill_controls_distinguish_library_editions_from_individual_assignments() -> Result<()> {
    let server = Server::start().await?;
    let device = server.device().await?;
    let agent = Agent::generate();
    for change in [
        json!({"action":"install","version":"1.0.0"}),
        json!({"action":"uninstall","version":"1.0.0"}),
        json!({"action":"assign","agent":agent,"group":"Review","version":"1.0.0"}),
        json!({"action":"set_enabled","agent":agent,"enabled":false}),
        json!({"action":"remove","agent":agent}),
    ] {
        let mut wire = change;
        wire["id"] = json!("table-check");
        let mut reply = assigned();
        let receipt = &mut reply["response"]["data"];
        receipt["action"] = wire["action"].clone();
        receipt["agent"] = wire["agent"].clone();
        if receipt["agent"].is_null() {
            receipt["group"] = Value::Null;
            receipt["enabled"] = Value::Null;
        } else if receipt["action"] == "remove" {
            receipt["enabled"] = Value::Null;
        }
        let mut query = assign();
        query.operation = Operation::Skill {
            expected_revision: 6,
            change: serde_json::from_value(wire)?,
        };
        server.reply.lock().unwrap()["library"] = reply.clone();
        device.library(&query).await?;
        reply["response"]["data"]["agent"] = json!("chad");
        server.reply.lock().unwrap()["library"] = reply;
        assert!(device.library(&query).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn unconfirmed_and_conflicting_changes_only_retry_by_owner_request() -> Result<()> {
    let mut server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = json!(5);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(server.home.path().into(), move |snapshot| {
        let _ = tx.send(snapshot);
    });
    timeout(Duration::from_secs(10), async {
        while !rx.recv().await.unwrap().supports_library() {}
        server.reply.lock().unwrap()["hold"] = json!("updates");
        session.send(Command::Library(disable())).unwrap();
        let first = next_change(&mut server).await;
        let lost = next_reply(&mut rx).await;
        assert_eq!(lost.request, "disable.5");
        assert_eq!(lost.result, Err(OwnerError::Unconfirmed));
        session.send(Command::Library(assign())).unwrap();
        let offline = next_reply(&mut rx).await;
        assert_eq!(offline.request, "assign.7");
        assert_eq!(offline.result, Err(OwnerError::Unavailable));
        server.reply.lock().unwrap()["hold"] = Value::Null;
        session.send(Command::Retry).unwrap();
        while !rx.recv().await.unwrap().supports_library() {}
        while let Ok(call) = server.calls.try_recv() {
            assert_eq!(call["op"], "updates");
        }

        server.reply.lock().unwrap()["library"] = disabled();
        session.send(Command::Library(disable())).unwrap();
        assert_eq!(next_change(&mut server).await, first);
        let replay = next_reply(&mut rx).await;
        assert_eq!(replay.request, "disable.5");
        assert!(matches!(replay.result, Ok(Response::Connection(_))));

        server.reply.lock().unwrap()["conflict"] = json!(true);
        session.send(Command::Library(assign())).unwrap();
        let conflict = next_reply(&mut rx).await;
        assert_eq!(conflict.request, "assign.7");
        assert_eq!(conflict.result, Err(OwnerError::Conflict));
    })
    .await?;
    assert!(server.submissions().is_empty());
    Ok(())
}

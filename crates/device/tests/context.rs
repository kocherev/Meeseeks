use anyhow::Result;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use meeseeks_device::{
    Agent, Device, Request, Updates,
    context::{Grant, Policy, Settings},
    pairing,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

#[path = "context/computer.rs"]
mod computer;
#[path = "context/library.rs"]
mod library;

#[test]
fn only_owner_text_can_receive_a_supported_context_grant() -> Result<()> {
    let id = Agent::generate();
    let mut settings = Settings {
        version: 7,
        revision: 3,
        agents: vec![Policy {
            agent: id,
            enabled: true,
            revision: 2,
        }],
    };
    assert!(settings.grant(Agent::Chad).is_none());
    let grant = settings.grant(id).unwrap();
    assert_eq!(
        grant,
        Grant {
            version: 5,
            roster_revision: None,
            capability_revision: Some(3),
            capture_revision: Some(2)
        }
    );
    for (prompt, image, allowed) in [
        ("My preferred time is noon", None, true),
        ("notes.md\nMy preferred time is noon", None, false),
        ("/recall time", None, false),
        ("/remind in 1h Lunch", None, false),
        ("What is in this?", Some("picture".to_owned()), false),
    ] {
        let request =
            Request::submission(id, "test".into(), prompt.into(), image).with_context(grant);
        let wire = serde_json::to_value(request)?;
        assert_eq!(wire.get("context").is_some(), allowed);
        assert!(wire.get("agent_tools").is_none());
    }
    settings.agents[0].enabled = false;
    assert_eq!(
        settings.grant(id),
        Some(Grant {
            version: 5,
            roster_revision: None,
            capability_revision: Some(3),
            capture_revision: None
        })
    );
    settings.agents[0].enabled = true;
    settings.revision = 0;
    assert!(settings.grant(id).unwrap().capture_revision.is_none());
    settings.version = 0;
    assert!(settings.grant(id).is_none());
    Ok(())
}

#[test]
fn old_wire_shapes_grant_no_memory_and_owner_calls_stay_distinct() -> Result<()> {
    let updates: Updates = serde_json::from_value(json!({"changes":[],"more":false}))?;
    assert_eq!(updates.context, None);
    let restored = |wire: Value| -> Result<Value> {
        Ok(serde_json::to_value(serde_json::from_value::<Request>(
            wire,
        )?)?)
    };
    assert!(
        restored(json!({"op":"submit","request":"old","prompt":"Hi"}))?
            .get("context")
            .is_none()
    );
    assert!(
        restored(json!({"op":"updates","after":0,"follow":true}))?
            .get("context_revision")
            .is_none()
    );
    for wire in [
        json!({"op":"memory_tool","thread":"thread","turn":"turn","arguments":{}}),
        json!({"op":"history_tool","thread":"thread","turn":"turn","arguments":{"action":"read","job":3}}),
        json!({"op":"delegation_tool","thread":"thread","turn":"turn","arguments":{"agent":"sales"}}),
        json!({"op":"memory_owner","agent":"chad","request":"test","arguments":{}}),
    ] {
        assert_eq!(restored(wire.clone())?, wire);
    }
    Ok(())
}

fn page() -> Value {
    json!({"changes":[],"more":false,
        "roster":{"main":"chad","revision":2,"agents":[
            {"id":"chad","name":"Chad","role":"Main","archived":false,"soul_revision":1},
            {"id":"sales","name":"Sales","role":"Research","archived":false,"soul_revision":1}
        ]},
        "context":{"version":1,"revision":3,"agents":[
            {"agent":"chad","enabled":true,"revision":1},
            {"agent":"sales","enabled":false,"revision":0}
        ]}
    })
}

struct Server {
    home: tempfile::TempDir,
    reply: Arc<Mutex<Value>>,
    calls: mpsc::UnboundedReceiver<Value>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn start() -> Result<Self> {
        use std::sync::atomic::{AtomicI64, Ordering};
        let home = tempfile::tempdir()?;
        pairing::local(&home.path().join("device"), home.path())?;
        let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
        let reply = Arc::new(Mutex::new(page()));
        let state = reply.clone();
        let seq = Arc::new(AtomicI64::new(1));
        let (tx, calls) = mpsc::unbounded_channel();
        let handle = move |headers: HeaderMap, Json(body): Json<Value>| {
            let mut response = state.lock().unwrap().clone();
            let mut status = StatusCode::OK;
            let wait = (body["follow"] == true
                && response["context"]["revision"] == body["context_revision"])
                || body["op"] == response["hold"];
            if headers.get("x-meeseeks-context").is_none_or(|v| v != "1") {
                status = StatusCode::BAD_REQUEST;
            } else if response["revoked"] == true {
                status = StatusCode::UNAUTHORIZED;
            } else if response.get("context").is_none() && body.get("context_revision").is_some() {
                status = StatusCode::UNPROCESSABLE_ENTITY;
            } else if let Some(key) = body["op"].as_str().and_then(|op| op.strip_suffix("_owner")) {
                if response["conflict"] == true {
                    status = StatusCode::CONFLICT;
                }
                response = response[key].take();
            } else if body["op"] == "submit" {
                if response["reject"] == true {
                    status = StatusCode::UNPROCESSABLE_ENTITY;
                }
                response = json!({
                    "id":seq.fetch_add(1, Ordering::Relaxed),
                    "request":body["request"],
                    "agent":body.get("agent").cloned().unwrap_or(json!("chad"))
                });
            }
            let _ = tx.send(body);
            async move {
                if wait && status == StatusCode::OK {
                    return std::future::pending().await;
                }
                (status, Json(response))
            }
        };
        let api = Router::new().route("/v1/request", post(handle));
        let task = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
        Ok(Self {
            home,
            reply,
            calls,
            task,
        })
    }

    async fn device(&self) -> Result<Device> {
        Device::open(&self.home.path().join("device")).await
    }

    async fn cache(&self) -> Result<turso::Connection> {
        let path = self.home.path().join("device/cache.db");
        Ok(turso::Builder::new_local(path.to_str().unwrap())
            .build()
            .await?
            .connect()?)
    }

    async fn cache_version(&self) -> Result<i64> {
        let db = self.cache().await?;
        let row = db
            .query("PRAGMA user_version", ())
            .await?
            .next()
            .await?
            .unwrap();
        Ok(row.get(0)?)
    }

    fn submissions(&mut self) -> Vec<Value> {
        let mut requests = vec![];
        while let Ok(request) = self.calls.try_recv() {
            if request["op"] == "submit" {
                requests.push(request);
            }
        }
        requests
    }
}

#[tokio::test]
async fn disabled_initial_policies_survive_reopening_and_follow_the_next_roster() -> Result<()> {
    let mut server = Server::start().await?;
    let mut first = page();
    first["context"]["revision"] = json!(0);
    first["context"]["agents"][0] = json!({"agent":"chad","enabled":false,"revision":0});
    *server.reply.lock().unwrap() = first;
    server.device().await?.sync(false).await?;
    let device = server.device().await?;
    let settings = device.context().await?.unwrap();
    assert_eq!(settings.revision, 0);
    assert_eq!(settings.grant(Agent::Chad).unwrap().version, 1);
    assert_eq!(settings.grant(Agent::Chad).unwrap().capture_revision, None);
    let id = Agent::generate();
    let mut next = page();
    next["roster"]["revision"] = json!(3);
    next["roster"]["agents"][1]["archived"] = json!(true);
    next["roster"]["agents"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":id,"name":"Editor","role":"Writing","archived":false,"soul_revision":1}));
    next["context"]["version"] = json!(4);
    next["context"]["revision"] = json!(5);
    next["context"]["agents"]
        .as_array_mut()
        .unwrap()
        .push(json!({"agent":id,"enabled":true,"revision":1}));
    *server.reply.lock().unwrap() = next;
    device.sync(false).await?;
    assert_eq!(server.calls.try_recv()?["op"], "updates");
    assert_eq!(server.calls.try_recv()?["context_revision"], 0);
    assert!(
        device
            .enqueue_for(Agent::Sales, "Blocked", None)
            .await
            .is_err()
    );
    device.enqueue_for(id, "Keep this preference", None).await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(sent[0]["agent"], json!(id));
    assert_eq!(
        sent[0]["context"],
        json!({"version":4,"capture_revision":1,"capability_revision":5})
    );
    assert!(sent[0].get("agent_tools").is_none());
    Ok(())
}

#[tokio::test]
async fn an_offline_turn_never_gains_another_agents_or_a_later_capture_grant() -> Result<()> {
    let mut server = Server::start().await?;
    {
        let device = server.device().await?;
        device.queue("Before sync").await?;
        device.sync(false).await?;
        let early = server.submissions();
        assert_eq!(early.len(), 1);
        assert!(early[0].get("context").is_none());
        device.queue("Originally enabled").await?;
        device
            .enqueue_for(Agent::Sales, "Originally disabled", None)
            .await?;
        device.queue("notes.md\nAn imported document").await?;
    }
    let device = server.device().await?;
    let mut updated = page();
    updated["context"]["revision"] = json!(5);
    updated["context"]["agents"][0] = json!({"agent":"chad","enabled":false,"revision":2});
    updated["context"]["agents"][1] = json!({"agent":"sales","enabled":true,"revision":1});
    *server.reply.lock().unwrap() = updated;
    assert_eq!(device.sync(false).await?["sent"], 3);
    assert_eq!(server.calls.try_recv()?["context_revision"], 3);
    let sent = server.submissions();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[0]["context"],
        json!({"version":1,"capture_revision":1})
    );
    assert_eq!(sent[0]["agent_tools"], 1);
    assert_eq!(sent[1]["context"], json!({"version":1}));
    assert!(sent[1].get("agent_tools").is_none());
    assert!(sent[2].get("context").is_none());
    device
        .enqueue_for(Agent::Sales, "New preference", None)
        .await?;
    device.queue("New private request").await?;
    device.sync(false).await?;
    let fresh = server.submissions();
    assert_eq!(fresh[0]["context"]["capture_revision"], 1);
    assert!(fresh[0].get("agent_tools").is_none());
    assert_eq!(fresh[1]["context"], json!({"version":1}));
    Ok(())
}

#[tokio::test]
async fn only_fresh_main_chat_receives_a_grant_tied_to_the_roster_seen_at_enqueue() -> Result<()> {
    let mut server = Server::start().await?;
    let page_at = |version, revision| {
        let mut next = page();
        next["context"]["version"] = json!(version);
        next["context"]["revision"] = json!(revision + 1);
        next["roster"]["revision"] = json!(revision);
        next
    };
    *server.reply.lock().unwrap() = page_at(2, 2);
    {
        let device = server.device().await?;
        device.sync(false).await?;
        device.queue("Ask Sales to check A").await?;
    }
    *server.reply.lock().unwrap() = page_at(3, 2);
    {
        let device = server.device().await?;
        assert_eq!(device.sync(false).await?["sent"], 1);
        let sent = server.submissions();
        assert_eq!(sent[0]["agent_tools"], 1);
        assert_eq!(
            sent[0]["context"],
            json!({"version":2,"capture_revision":1})
        );
        device.queue("Ask Sales to check B").await?;
        device
            .enqueue_for(Agent::Sales, "Ask Chad to check C", None)
            .await?;
        device.queue("data.md\nAsk Sales to check D").await?;
    }
    // A rollback blocks protected work, even when the old service supports memory.
    *server.reply.lock().unwrap() = page_at(2, 2);
    {
        let device = server.device().await?;
        assert_eq!(device.sync(false).await?["sent"], 1);
        let sent = server.submissions();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].get("context").is_none());
        assert!(sent[0].get("agent_tools").is_none());
    }
    let mut changed = page_at(4, 3);
    changed["roster"]["main"] = json!("sales");
    *server.reply.lock().unwrap() = changed;
    let device = server.device().await?;
    assert_eq!(device.sync(false).await?["sent"], 2);
    let sent = server.submissions();
    assert_eq!(sent[0]["agent_tools"], 2);
    assert_eq!(
        sent[0]["context"],
        json!({"version":3,"capture_revision":1,"roster_revision":2})
    );
    assert_eq!(sent[1]["context"], json!({"version":3}));
    assert!(sent[1].get("agent_tools").is_none());
    device.queue("Ask Chad to check E").await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    let fresh = server.submissions();
    assert_eq!(fresh[0]["agent"], "sales");
    assert_eq!(fresh[0]["agent_tools"], 2);
    assert_eq!(
        fresh[0]["context"],
        json!({"version":4,"roster_revision":3,"capability_revision":4})
    );
    device.queue("Look up the approved price").await?;
    drop(device);
    *server.reply.lock().unwrap() = page_at(3, 4);
    {
        let device = server.device().await?;
        assert_eq!(device.sync(false).await?["sent"], 0);
        assert!(server.submissions().is_empty());
    }
    *server.reply.lock().unwrap() = page_at(4, 5);
    let device = server.device().await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(sent[0]["context"], fresh[0]["context"]);
    Ok(())
}

#[tokio::test]
async fn rollback_never_replays_an_owner_memory_request_as_ordinary_text() -> Result<()> {
    let mut server = Server::start().await?;
    let device = server.device().await?;
    device.sync(false).await?;
    let original = device.queue("Forget that").await?;
    server.reply.lock().unwrap()["reject"] = json!(true);
    assert!(device.sync(false).await.is_err());
    let attempts = server.submissions();
    assert_eq!(attempts.len(), 1);
    assert!(attempts[0].get("context").is_some());
    let mut legacy = page();
    legacy.as_object_mut().unwrap().remove("context");
    *server.reply.lock().unwrap() = legacy;
    assert_eq!(device.sync(false).await?["sent"], 0);
    let mut first = server.calls.try_recv()?;
    assert_eq!(
        first.as_object_mut().unwrap().remove("context_revision"),
        Some(json!(3))
    );
    assert_eq!(server.calls.try_recv()?, first);
    assert!(server.submissions().is_empty());
    assert_eq!(device.timeline(1).await?[0].request, original["request"]);
    drop(device);
    let device = server.device().await?;
    assert!(device.context().await?.is_none());
    let mut stale = page();
    stale["context"]["revision"] = json!(2);
    stale["context"]["agents"][0] = json!({"agent":"chad","enabled":false,"revision":0});
    *server.reply.lock().unwrap() = stale;
    assert!(device.sync(false).await.is_err());
    assert!(server.submissions().is_empty());
    server
        .reply
        .lock()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("context");
    device.queue("brief.md\nUnrelated import").await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    assert_eq!(
        server.submissions()[0]["prompt"],
        "brief.md\nUnrelated import"
    );
    *server.reply.lock().unwrap() = page();
    assert_eq!(device.sync(false).await?["sent"], 1);
    assert_eq!(server.submissions(), attempts);
    Ok(())
}

#[tokio::test]
async fn v3_and_v4_upgrades_keep_drafts_without_expanding_grants() -> Result<()> {
    for version in [3, 4] {
        let mut server = Server::start().await?;
        {
            let db = server.cache().await?;
            db.execute_batch(
                "CREATE TABLE outbox(id INTEGER PRIMARY KEY, request TEXT UNIQUE, prompt TEXT,
                     job INTEGER, agent TEXT, recall INTEGER, reminder INTEGER);
                 CREATE TABLE settings(id INTEGER PRIMARY KEY, draft TEXT, alerts INTEGER);
                 CREATE TABLE agents(agent TEXT PRIMARY KEY, draft TEXT, known INTEGER);
                 CREATE TABLE inbox(seq INTEGER PRIMARY KEY, job INTEGER,
                     status TEXT, result TEXT, agent TEXT);
                 INSERT INTO settings VALUES(1,'',0);
                 INSERT INTO agents VALUES('chad','draft ☕',1),('sales','later',1);
                 INSERT INTO outbox VALUES(1,'old','Before consent',NULL,'chad',0,3);
                 INSERT INTO outbox VALUES(2,'other','No tools',NULL,'sales',0,0);
                 PRAGMA user_version=3;",
            )
            .await?;
            if version == 4 {
                db.execute_batch(
                    "ALTER TABLE settings ADD COLUMN roster TEXT;
                     ALTER TABLE outbox ADD COLUMN agent_tools INTEGER NOT NULL DEFAULT 0;
                     UPDATE outbox SET agent_tools=1 WHERE agent='chad';
                     PRAGMA user_version=4;",
                )
                .await?;
                db.execute(
                    "UPDATE settings SET roster=?1",
                    [page()["roster"].to_string()],
                )
                .await?;
            }
        }
        {
            let device = server.device().await?;
            assert!(device.context().await?.is_none());
            assert_eq!(device.known_agents().await?, Agent::ALL);
            for (agent, draft, request) in [
                (Agent::Chad, "draft ☕", "old"),
                (Agent::Sales, "later", "other"),
            ] {
                assert_eq!(device.read_draft(agent).await?, draft);
                let timeline = device.timeline_for(agent, 1).await?;
                assert_eq!(timeline[0].request, request);
                assert_eq!(timeline[0].status, "local");
            }
        }
        assert_eq!(server.cache_version().await?, 7);
        let device = server.device().await?;
        assert_eq!(device.sync(false).await?["sent"], 2);
        let sent = server.submissions();
        assert_eq!(sent.len(), 2);
        let mut chad = json!({"op":"submit","request":"old","prompt":"Before consent",
                              "reminder_tools":true,"task_tools":true,"script_tools":true});
        if version == 4 {
            chad["agent_tools"] = json!(1);
        }
        assert_eq!(sent[0], chad);
        assert_eq!(
            sent[1],
            json!({"op":"submit","agent":"sales","request":"other","prompt":"No tools"})
        );
        assert_eq!(device.read_draft(Agent::Chad).await?, "draft ☕");
        assert_eq!(device.read_draft(Agent::Sales).await?, "later");
        assert_eq!(device.context().await?.unwrap().revision, 3);
    }
    Ok(())
}

#[tokio::test]
async fn v5_upgrade_preserves_drafts_and_only_grants_library_access_to_new_work() -> Result<()> {
    upgrade_with_grant(
        5,
        "Before the library",
        "Use my library",
        json!({"version":3,"capture_revision":1,"roster_revision":2}),
        4,
    )
    .await
}

#[tokio::test]
async fn v6_upgrade_keeps_library_messages_and_drafts_without_granting_a_computer() -> Result<()> {
    upgrade_with_grant(
        6,
        "Check the price",
        "Use my computer",
        json!({"version":4,"capture_revision":1,"roster_revision":2,"capability_revision":3}),
        5,
    )
    .await
}

async fn upgrade_with_grant(
    cache_version: i64,
    prompt: &str,
    next_prompt: &str,
    original: Value,
    next_version: u8,
) -> Result<()> {
    let mut server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = original["version"].clone();
    let device = server.device().await?;
    device.sync(false).await?;
    let queued = device.queue(prompt).await?;
    device.draft_for(Agent::Sales, "Next quote ☕").await?;
    drop(device);

    // These cache versions share the schema. Check the saved wire format before migration.
    {
        let db = server.cache().await?;
        let row = db
            .query("SELECT context_grant FROM outbox", ())
            .await?
            .next()
            .await?
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&row.get::<String>(0)?)?,
            original
        );
        db.execute_batch(&format!("PRAGMA user_version={cache_version};"))
            .await?;
    }
    assert_eq!(server.cache_version().await?, cache_version);
    server.reply.lock().unwrap()["context"]["version"] = json!(next_version);
    let device = server.device().await?;
    assert_eq!(device.read_draft(Agent::Sales).await?, "Next quote ☕");
    assert_eq!(
        original["version"],
        device.context().await?.unwrap().version
    );
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["request"], queued["request"]);
    assert_eq!(sent[0]["prompt"], prompt);
    assert_eq!(sent[0]["agent_tools"], 2);
    assert_eq!(sent[0]["context"], original);
    let fresh = device.queue(next_prompt).await?;
    drop(device);
    assert_eq!(server.cache_version().await?, 7);
    server.reply.lock().unwrap()["context"]["version"] = original["version"].clone();
    let device = server.device().await?;
    assert_eq!(device.sync(false).await?["sent"], 0);
    assert!(server.submissions().is_empty());
    server.reply.lock().unwrap()["context"]["version"] = json!(next_version);
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["request"], fresh["request"]);
    assert_eq!(
        sent[0]["context"],
        json!({"version":next_version,"capture_revision":1,"roster_revision":2,"capability_revision":3})
    );
    assert_eq!(device.read_draft(Agent::Sales).await?, "Next quote ☕");
    Ok(())
}

#[tokio::test]
async fn session_refreshes_consent_and_recovers_after_a_stale_reply() -> Result<()> {
    use meeseeks_device::session::{Command, Session};
    let mut server = Server::start().await?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(server.home.path().into(), move |snapshot| {
        let _ = tx.send(snapshot);
    });
    timeout(Duration::from_secs(10), async {
        let opened = rx.recv().await.unwrap();
        assert!(opened.paired && opened.context.is_none());
        let synced = rx.recv().await.unwrap();
        assert_eq!(synced.context.unwrap().revision, 3);
        assert!(
            server
                .calls
                .recv()
                .await
                .unwrap()
                .get("context_revision")
                .is_none()
        );
        let follow = server.calls.recv().await.unwrap();
        assert_eq!(follow["follow"], true);
        assert_eq!(follow["context_revision"], 3);
        let mut next = page();
        next["context"]["revision"] = json!(4);
        next["context"]["agents"][0] = json!({"agent":"chad","enabled":false,"revision":2});
        *server.reply.lock().unwrap() = next.clone();
        session.send(Command::PathChanged).unwrap();
        let updated = rx.recv().await.unwrap();
        assert_eq!(updated.agent, Agent::Chad);
        assert_eq!(updated.context.unwrap().revision, 4);
        *server.reply.lock().unwrap() = page();
        session.send(Command::PathChanged).unwrap();
        let offline = rx.recv().await.unwrap();
        assert!(offline.paired && !offline.connected);
        assert_eq!(offline.context.unwrap().revision, 4);
        *server.reply.lock().unwrap() = next;
        let recovered = rx.recv().await.unwrap();
        assert!(recovered.connected && recovered.paired);
        assert_eq!(recovered.context.unwrap().revision, 4);
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn revocation_recovers_the_original_grant_with_the_unsent_message() -> Result<()> {
    for grant in [
        json!({"version":1,"capture_revision":1}),
        json!({"version":4,"capture_revision":1,"roster_revision":2,"capability_revision":3}),
        json!({"version":5,"capture_revision":1,"roster_revision":2,"capability_revision":3}),
    ] {
        recover_unsent(grant).await?;
    }
    Ok(())
}

async fn recover_unsent(grant: Value) -> Result<()> {
    use meeseeks_device::session::{Notice, Session};
    let server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = grant["version"].clone();
    let queued;
    {
        let device = server.device().await?;
        device.sync(false).await?;
        queued = device.queue("A private request").await?;
    }
    *server.reply.lock().unwrap() = json!({"revoked": true});
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _session = Session::start(server.home.path().into(), move |snapshot| {
        let _ = tx.send(snapshot);
    });
    timeout(Duration::from_secs(10), async {
        assert_eq!(rx.recv().await.unwrap().context.unwrap().revision, 3);
        let revoked = rx.recv().await.unwrap();
        assert_eq!(
            revoked.notice,
            Some(Notice::AccessRemoved { recovered: true })
        );
        assert!(revoked.context.is_none());
    })
    .await?;
    let recovery = std::fs::read_dir(server.home.path())?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("unsent-"))
        .unwrap()
        .path();
    let saved: Value = serde_json::from_slice(&std::fs::read(recovery.join("message-1.json"))?)?;
    assert_eq!(saved["request"], queued["request"]);
    assert_eq!(saved["context"], grant);
    Ok(())
}

#[tokio::test]
async fn invalid_policy_pages_leave_the_last_confirmed_snapshot_intact() -> Result<()> {
    let server = Server::start().await?;
    let device = server.device().await?;
    device.sync(false).await?;
    let initial = device.context().await?.unwrap();
    for bad in 0..7 {
        let mut next = page();
        match bad {
            0 => next["context"]["revision"] = json!(2),
            1 => next["context"]["agents"][0]["enabled"] = json!(false),
            2 => next["context"]["agents"][0]["agent"] = json!("sales"),
            3 => next["context"]["agents"][1]["enabled"] = json!(true),
            4 => next["roster"] = Value::Null,
            5 => {
                next["context"]["revision"] = json!(5);
                next["context"]["agents"][0] = json!({"agent":"chad","enabled":false,"revision":0});
            }
            _ => {
                next["roster"]["revision"] = json!(3);
                next["roster"]["main"] = json!("sales");
                next["context"]["agents"].as_array_mut().unwrap().pop();
            }
        }
        *server.reply.lock().unwrap() = next;
        assert!(device.sync(false).await.is_err(), "invalid page {bad}");
        assert_eq!(device.context().await?.as_ref(), Some(&initial));
        assert_eq!(device.main_agent().await?, Agent::Chad);
    }
    Ok(())
}

#[tokio::test]
async fn memory_controls_use_the_owner_api_and_never_deliver_a_receipt_for_another_agent()
-> Result<()> {
    use meeseeks_device::memory::{Action, Operation, Query, Response};
    let mut server = Server::start().await?;
    let device = server.device().await?;
    let mut state = page();
    let operation = Operation::Change {
        key: "currency".into(),
        expected_revision: 2,
        action: Action::Share {
            recipient: Agent::Sales,
        },
    };
    let query = Query {
        agent: Agent::Chad,
        request: "share-2".into(),
        operation,
    };
    state["memory"] = json!({"saved":true,"automatic":false,"receipt":{"scope":"chad","key":"currency","id":"d3","revision":3}});
    *server.reply.lock().unwrap() = state.clone();
    let Response::Changed(receipt) = device.memory(&query).await? else {
        panic!("Missing receipt")
    };
    assert_eq!(receipt.revision, 3);
    let wire = server.calls.recv().await.unwrap();
    assert_eq!(
        wire,
        json!({"op":"memory_owner","agent":"chad","request":"share-2",
        "arguments":{"action":"share","key":"currency","expected_revision":2,"recipient":"sales"}})
    );
    for (field, value) in [
        ("scope", json!("sales")),
        ("key", json!("another")),
        ("revision", json!(5)),
    ] {
        let mut stale = state.clone();
        stale["memory"]["receipt"][field] = value;
        *server.reply.lock().unwrap() = stale;
        assert!(device.memory(&query).await.is_err());
    }
    assert_eq!(device.cursor().await?, 0);
    assert!(server.submissions().is_empty());
    Ok(())
}

#[tokio::test]
async fn memory_pages_are_ephemeral_and_a_conflict_preserves_the_owner_request() -> Result<()> {
    use meeseeks_device::{
        memory::{Operation, Query, Response},
        session::{Command, OwnerError, Session},
    };
    let server = Server::start().await?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(server.home.path().into(), move |snapshot| {
        let _ = tx.send(snapshot);
    });
    timeout(Duration::from_secs(10),async {
        while rx.recv().await.unwrap().context.is_none(){}
        server.reply.lock().unwrap()["memory"]=json!({"entries":[{"scope":"chad","key":"label","revision":1,"text":"blue","id":"one"}],"next":null});
        let read = || Command::Memory(Query {agent:Agent::Chad,request:"read".into(),operation:Operation::List{query:None,offset:0}});
        session.send(read()).unwrap();
        let reply = loop {if let Some(r)=rx.recv().await.unwrap().memory { break r; }};
        let Response::List(page)=reply.result.unwrap() else {panic!("Missing page")};
        assert_eq!(page.entries[0].text.as_deref(),Some("blue"));
        session.send(Command::Select(Agent::Sales)).unwrap();
        loop {
            let view=rx.recv().await.unwrap();
            assert!(view.memory.is_none());
            if view.agent==Agent::Sales {break;}
        }
        server.reply.lock().unwrap()["conflict"]=json!(true);
        session.send(Command::Memory(Query {agent:Agent::Chad,request:"off".into(),
            operation:Operation::Capture{expected_revision:1,enabled:false}})).unwrap();
        let reply=loop {if let Some(r)=rx.recv().await.unwrap().memory {break r;}};
        assert_eq!(reply.request,"off");
        assert_eq!(reply.agent,Agent::Chad);
        assert!(matches!(reply.result,Err(OwnerError::Conflict)));
    }).await?;
    Ok(())
}

#[tokio::test]
async fn queued_library_access_cannot_become_a_computer_grant() -> Result<()> {
    let mut server = Server::start().await?;
    server.reply.lock().unwrap()["context"]["version"] = json!(4);
    let device = server.device().await?;
    device.sync(false).await?;
    device.queue("Check the price").await?;
    drop(device);
    server.reply.lock().unwrap()["context"]["version"] = json!(5);
    let device = server.device().await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(sent[0]["context"]["version"], 4);
    assert_eq!(sent[0]["context"]["capability_revision"], 3);
    device
        .enqueue_for(Agent::Sales, "Use your computer", None)
        .await?;
    assert_eq!(device.sync(false).await?["sent"], 1);
    let sent = server.submissions();
    assert_eq!(
        sent[0]["context"],
        json!({"version":5,"capability_revision":3})
    );
    assert!(sent[0].get("agent_tools").is_none());
    Ok(())
}

use anyhow::Result;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use meeseeks_device::{
    Agent, Device, pairing,
    roster::{Action, AgentProfile, Roster},
    session::{Command, RosterError, Session, Snapshot},
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

fn pair() -> Result<(tempfile::TempDir, std::path::PathBuf)> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    Ok((home, dir))
}

fn roster(id: Agent) -> Roster {
    Roster {
        revision: 2,
        main: id,
        agents: vec![
            AgentProfile {
                id: Agent::Chad,
                name: "Chad".into(),
                role: "Chief of Staff".into(),
                archived: false,
                soul_revision: 1,
            },
            AgentProfile {
                id,
                name: "Scout".into(),
                role: "Research".into(),
                archived: false,
                soul_revision: 1,
            },
        ],
    }
}

#[tokio::test]
async fn membership_checks_preserve_drafts_and_queued_messages_on_archive_and_restart() -> Result<()>
{
    let (_home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let id = Agent::generate();
    assert!(device.roster().await?.is_none());
    assert!(device.enqueue_for(id, "Unknown", None).await.is_err());
    assert!(device.draft_for(id, "Unknown").await.is_err());
    let mut page = roster(id);
    assert!(device.remember_roster(&page).await?);
    assert!(!device.remember_roster(&page).await?);
    let queued = device.enqueue_for(id, "Find three quotes", None).await?;
    device.draft_for(id, "A private draft").await?;
    page.revision += 1;
    page.main = Agent::Chad;
    page.agents[1].archived = true;
    page.agents[1].name = "Atlas".into();
    device.remember_roster(&page).await?;
    drop(device);

    let device = Device::open(&dir).await?;
    assert_eq!(device.roster().await?, Some(page.clone()));
    assert_eq!(device.known_agents().await?, [Agent::Chad]);
    assert!(device.enqueue_for(id, "Do not send", None).await.is_err());
    assert_eq!(device.read_draft(id).await?, "A private draft");
    assert_eq!(
        device.timeline_for(id, 20).await?[0].request,
        queued["request"]
    );
    assert!(device.timeline_for(Agent::Chad, 20).await?.is_empty());

    page.revision += 1;
    page.main = id;
    page.agents[0].archived = true;
    page.agents[1].archived = false;
    device.remember_roster(&page).await?;
    assert!(
        device
            .enqueue_for(Agent::Chad, "Do not send", None)
            .await
            .is_err()
    );
    assert_eq!(device.known_agents().await?, [id]);
    assert_eq!(device.read_draft(id).await?, "A private draft");
    Ok(())
}

#[tokio::test]
async fn stale_or_malformed_updates_do_not_corrupt_a_cached_roster() -> Result<()> {
    let (_home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let id = Agent::generate();
    let original = roster(id);
    device.remember_roster(&original).await?;
    for mutate in [
        |r: &mut Roster| r.revision = 1,
        |r: &mut Roster| {
            r.revision = 2;
            r.agents[1].name = "Conflicting version".into();
        },
        |r: &mut Roster| r.agents[1].archived = true,
        |r: &mut Roster| r.main = Agent::Sales,
        |r: &mut Roster| r.agents[1].id = Agent::Chad,
        |r: &mut Roster| r.agents[1].soul_revision = -1,
        |r: &mut Roster| r.agents[1].role = "Bad\nRole".into(),
        |r: &mut Roster| r.agents[1].name = "x".repeat(33),
        |r: &mut Roster| {
            r.main = Agent::Chad;
            r.agents.pop();
        },
    ] {
        let mut bad = original.clone();
        bad.revision += 1;
        mutate(&mut bad);
        assert!(device.remember_roster(&bad).await.is_err(), "{bad:?}");
        assert_eq!(device.roster().await?, Some(original.clone()));
    }
    Ok(())
}

async fn next_view(
    rx: &mut mpsc::UnboundedReceiver<Snapshot>,
    predicate: impl Fn(&Snapshot) -> bool,
) -> Result<Snapshot> {
    Ok(timeout(Duration::from_secs(15), async {
        loop {
            let view = rx.recv().await.expect("Device actor stopped.");
            if predicate(&view) {
                return view;
            }
        }
    })
    .await?)
}

#[tokio::test]
async fn session_opens_main_and_refreshes_an_edit_without_moving_the_current_chat() -> Result<()> {
    let (home, dir) = pair()?;
    let id = Agent::generate();
    let metadata = roster(id);
    {
        let device = Device::open(&dir).await?;
        device.remember_roster(&metadata).await?;
        device.draft_for(Agent::Chad, "Other").await?;
        device.draft_for(id, "My draft").await?;
    }
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let current = Arc::new(Mutex::new(metadata.clone()));
    let app = Router::new().route(
        "/v1/request",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let current = current.clone();
            async move {
                assert_eq!(headers["x-meeseeks-agents"], "1");
                assert_eq!(headers["x-meeseeks-roster"], "1");
                let response = match body["op"].as_str().unwrap() {
                    "updates" => {
                        let roster = current.lock().unwrap().clone();
                        if body["follow"] == true && body["roster_revision"] == roster.revision {
                            return std::future::pending().await;
                        }
                        json!({"changes":[],"more":false,"roster":roster,"agents":[Agent::Chad,id]})
                    }
                    "roster_edit" => {
                        assert_eq!(body["action"], json!({"action":"set_main","id":"chad"}));
                        let mut roster = current.lock().unwrap();
                        if body["expected_revision"] != roster.revision {
                            return Err(StatusCode::CONFLICT);
                        }
                        roster.main = Agent::Chad;
                        roster.revision += 1;
                        json!({"agent":"chad","revision":roster.revision})
                    }
                    "agent_soul" => {
                        assert_eq!(body["agent"], id.id());
                        assert_eq!(body["revision"], 1);
                        json!({"agent":id,"revision":1,"text":"A private instruction."})
                    }
                    _ => return Err(StatusCode::BAD_REQUEST),
                };
                Ok(Json(response))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(home.path().to_owned(), move |view| {
        let _ = tx.send(view);
    });
    let first = next_view(&mut rx, |_| true).await?;
    assert_eq!(first.agent, id);
    assert_eq!(first.draft, "My draft");
    assert_eq!(first.roster.as_ref(), Some(&metadata));
    next_view(&mut rx, |v| v.connected).await?;
    session
        .send(Command::ReadSoul {
            agent: id,
            revision: Some(1),
        })
        .unwrap();
    let read = next_view(&mut rx, |v| v.soul.is_some()).await?;
    assert_eq!(read.soul.unwrap().text, "A private instruction.");
    let edit = |request: &str| Command::EditRoster {
        request: request.into(),
        expected_revision: 2,
        action: Action::SetMain { id: Agent::Chad },
    };
    session.send(edit("change")).unwrap();
    let changed = next_view(&mut rx, |v| v.roster_receipt.is_some()).await?;
    assert!(changed.soul.is_none());
    assert_eq!(changed.roster_receipt.unwrap().revision, 3);
    let refreshed = next_view(&mut rx, |v| {
        v.roster.as_ref().is_some_and(|r| r.main == Agent::Chad)
    })
    .await?;
    assert_eq!(refreshed.agent, id);
    assert_eq!(refreshed.draft, "My draft");
    session.send(edit("stale")).unwrap();
    let stale = next_view(&mut rx, |v| v.roster_error.is_some()).await?;
    assert_eq!(stale.roster_error, Some(RosterError::Conflict));
    assert!(stale.roster_receipt.is_none());
    drop(session);
    timeout(Duration::from_secs(5), async {
        while rx.recv().await.is_some() {}
    })
    .await?;
    server.abort();
    let device = Device::open(&dir).await?;
    assert_eq!(device.main_agent().await?, Agent::Chad);
    assert_eq!(device.preferences().await?.0, "Other");
    Ok(())
}

#[tokio::test]
async fn preflight_counts_a_lost_receipt_once_without_sending_again() -> Result<()> {
    let (home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let id = Agent::generate();
    let roster = roster(id);
    device.remember_roster(&roster).await?;
    let lost = device.queue("Lost reply").await?;
    let direct = device.queue("Direct reply").await?;
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let result = if body["op"] == "updates" {
                let mut changes = vec![json!({"seq":1,"job":{"id":1,"request":lost["request"],
                    "agent":id,"prompt":"Lost reply","status":"complete","output":"One","has_image":false}})];
                if body["after"] != 0 {
                    changes.push(json!({"seq":2,"job":{"id":2,"request":direct["request"],
                        "agent":id,"prompt":"Direct reply","status":"complete","output":"Two","has_image":false}}));
                }
                json!({"changes":changes,"more":false,"roster":roster})
            } else {
                let _ = tx.send(body.clone());
                json!({"request":body["request"],"id":2,"agent":id})
            };
            async move { Json(result) }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    assert_eq!(device.sync(false).await?["sent"], 2);
    assert_eq!(device.sync(false).await?["sent"], 0);
    assert_eq!(device.cursor().await?, 2);
    assert_eq!(calls.try_recv()?["prompt"], "Direct reply");
    assert!(calls.try_recv().is_err());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn reconnect_checks_archives_before_sending_and_never_upgrades_old_grants() -> Result<()> {
    let (home, dir) = pair()?;
    let id = Agent::generate();
    let active = roster(id);
    let original;
    {
        let device = Device::open(&dir).await?;
        device.queue("Before roster").await?;
        device.remember_roster(&active).await?;
        original = device.queue("Owner request").await?;
        device.queue("notes.md\nFrom a file").await?;
        device
            .enqueue_for(Agent::Chad, "Specialist request", None)
            .await?;
    }
    let mut archived = active.clone();
    archived.revision = 3;
    archived.agents[1].archived = true;
    archived.main = Agent::Chad;
    let current = Arc::new(Mutex::new(archived));
    let state = current.clone();
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let roster = state.lock().unwrap().clone();
            let _ = tx.send(body.clone());
            async move {
                if body["op"] == "updates" {
                    return Json(json!({"changes":[],"more":false,"roster":roster}));
                }
                let job = match body["prompt"].as_str().unwrap() {
                    "Before roster" => 1,
                    "Specialist request" => 2,
                    "Owner request" => 3,
                    _ => 4,
                };
                let agent = body.get("agent").cloned().unwrap_or(json!("chad"));
                Json(json!({"request":body["request"],"id":job,"agent":agent}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let device = Device::open(&dir).await?;
    assert_eq!(device.sync(false).await?["sent"], 2);
    let first = calls.try_recv()?;
    assert_eq!(first["op"], "updates");
    assert_eq!(first["roster_revision"], 2);
    for expected in ["Before roster", "Specialist request"] {
        let submitted = calls.try_recv()?;
        assert_eq!(submitted["prompt"], expected);
        assert!(submitted.get("agent_tools").is_none());
    }
    assert_eq!(calls.try_recv()?["roster_revision"], 3);
    assert!(calls.try_recv().is_err());
    assert_eq!(
        device.timeline_for(id, 5).await?[0].request,
        original["request"]
    );

    let mut restored = active;
    restored.revision = 4;
    *current.lock().unwrap() = restored;
    assert_eq!(device.sync(false).await?["sent"], 2);
    assert_eq!(calls.try_recv()?["roster_revision"], 3);
    let owner = calls.try_recv()?;
    assert_eq!(owner["request"], original["request"]);
    assert_eq!(owner["agent"], id.id());
    assert_eq!(owner["agent_tools"], 1);
    let imported = calls.try_recv()?;
    assert_eq!(imported["agent"], id.id());
    assert!(imported.get("agent_tools").is_none());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn a_rollback_retries_only_explicit_schema_rejections_and_keeps_the_request_key() -> Result<()>
{
    let (home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let mut metadata = roster(Agent::generate());
    metadata.main = Agent::Chad;
    device.remember_roster(&metadata).await?;
    let queued = device.queue("Create a new specialist").await?;
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let _ = tx.send(body.clone());
            async move {
                if body.get("roster_revision").is_some() || body.get("agent_tools").is_some() {
                    return Err(StatusCode::UNPROCESSABLE_ENTITY);
                }
                if body["op"] == "updates" {
                    return Ok(Json(
                        json!({"changes":[],"more":false,"agents":["chad","sales"]}),
                    ));
                }
                Ok(Json(json!({"request":body["request"],"id":1})))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    assert_eq!(device.sync(false).await?["sent"], 1);
    let mut before = calls.try_recv()?;
    assert_eq!(
        before.as_object_mut().unwrap().remove("roster_revision"),
        Some(json!(2))
    );
    assert_eq!(calls.try_recv()?, before);
    let mut first = calls.try_recv()?;
    assert_eq!(first["request"], queued["request"]);
    assert_eq!(
        first.as_object_mut().unwrap().remove("agent_tools"),
        Some(json!(1))
    );
    assert_eq!(first["script_tools"], true);
    assert_eq!(calls.try_recv()?, first);
    assert!(device.roster().await?.is_none());
    assert_eq!(device.known_agents().await?, Agent::ALL);
    server.abort();
    Ok(())
}

#[tokio::test]
async fn an_old_queue_is_held_when_the_first_response_says_chad_was_archived() -> Result<()> {
    let (home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let mut metadata = roster(Agent::generate());
    metadata.agents[0].archived = true;
    let queued = device.queue("An offline request").await?;
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let already_rejected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let page = metadata.clone();
            let rejected = already_rejected.clone();
            async move {
                if body["op"] == "updates" {
                    return Ok(Json(json!({"changes":[],"more":false,"roster":page})));
                }
                if rejected.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                Err(StatusCode::CONFLICT)
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    assert_eq!(device.sync(false).await?["sent"], 0);
    assert_eq!(
        device.timeline_for(Agent::Chad, 1).await?[0].request,
        queued["request"]
    );
    assert!(device.timeline(1).await?.is_empty());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn revoked_devices_recover_archived_drafts_and_unacknowledged_work_by_id() -> Result<()> {
    use meeseeks_device::session::Notice;
    use std::fs;
    let (home, dir) = pair()?;
    let id = Agent::generate();
    let mut metadata = roster(id);
    let queued;
    {
        let device = Device::open(&dir).await?;
        device.remember_roster(&metadata).await?;
        queued = device.queue("Unsent work").await?;
        device.draft("A draft").await?;
        metadata.main = Agent::Chad;
        metadata.revision += 1;
        metadata.agents[1].archived = true;
        device.remember_roster(&metadata).await?;
    }
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let api = Router::new().route("/v1/request", post(|| async { StatusCode::UNAUTHORIZED }));
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let session = Session::start(home.path().to_owned(), move |view| {
        let _ = tx.send(view);
    });
    let removed = next_view(&mut rx, |v| !v.paired).await?;
    assert_eq!(
        removed.notice,
        Some(Notice::AccessRemoved { recovered: true })
    );
    drop(session);
    server.abort();
    let recovered = fs::read_dir(home.path())?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("unsent-"))
        .unwrap()
        .path();
    assert_eq!(
        fs::read_to_string(recovered.join(format!("draft-{}.txt", id.id())))?,
        "A draft"
    );
    let saved: Value = serde_json::from_slice(&fs::read(recovered.join("message-1.json"))?)?;
    assert_eq!(saved["agent"], id.id());
    assert_eq!(saved["request"], queued["request"]);
    assert_eq!(saved["agent_tools"], 1);
    assert!(!recovered.join("draft.txt").exists());
    Ok(())
}

#[tokio::test]
async fn pending_pairing_advertises_roster_support_and_rejects_cross_agent_receipts() -> Result<()>
{
    let (home, dir) = pair()?;
    std::fs::rename(dir.join("pairing-v2.json"), dir.join("pairing.pending"))?;
    let id = Agent::generate();
    let expected = roster(id);
    let page = expected.clone();
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let api = Router::new().route(
        "/v1/request",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let metadata = page.clone();
            async move {
                if headers.get("x-meeseeks-roster").is_none_or(|v| v != "1") {
                    return Err(StatusCode::UPGRADE_REQUIRED);
                }
                Ok(Json(match body["op"].as_str().unwrap() {
                    "events" => json!([]),
                    "roster" => json!(metadata),
                    "agent_soul" => json!({"agent":"chad","revision":1,"text":"Wrong agent."}),
                    "roster_edit" => json!({"agent":"chad","revision":3}),
                    _ => return Err(StatusCode::BAD_REQUEST),
                }))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let device = Device::open(&dir).await?;
    assert_eq!(device.fetch_roster().await?, expected);
    assert!(device.soul(id, Some(1)).await.is_err());
    assert!(
        device
            .edit_roster("edit", 2, &Action::SetMain { id })
            .await
            .is_err()
    );
    assert_eq!(device.roster().await?, Some(expected));
    server.abort();
    Ok(())
}

#[tokio::test]
async fn a_legacy_server_cannot_reactivate_an_archived_sales_queue() -> Result<()> {
    let (home, dir) = pair()?;
    let device = Device::open(&dir).await?;
    let mut metadata = roster(Agent::Sales);
    metadata.main = Agent::Chad;
    device.remember_roster(&metadata).await?;
    let queued = device
        .enqueue_for(Agent::Sales, "Keep on hold", None)
        .await?;
    metadata.agents[1].archived = true;
    metadata.revision += 1;
    device.remember_roster(&metadata).await?;
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let submitted = tx.clone();
            async move {
                if body["op"] == "updates" {
                    return Json(json!({"agents":["chad","sales"],"changes":[],"more":false}));
                }
                submitted.send(body.clone()).unwrap();
                Json(json!({"id":1,"agent":"sales","request":body["request"]}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let outcome = device.sync(false).await;
    assert!(
        calls.try_recv().is_err(),
        "An archived queue was released to legacy Core."
    );
    assert!(outcome.is_err());
    assert_eq!(device.roster().await?, Some(metadata));
    assert_eq!(
        device.timeline_for(Agent::Sales, 1).await?[0].request,
        queued["request"]
    );
    server.abort();
    Ok(())
}

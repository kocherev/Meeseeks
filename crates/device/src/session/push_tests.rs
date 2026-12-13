use super::*;
use axum::{Json, Router, routing::post};
use serde_json::json;
use tokio::time::timeout;

#[tokio::test]
async fn an_alert_waits_for_the_inbox_and_only_switches_to_a_visible_job() -> Result<()> {
    async fn locate(chat: &mut Conversation, device: &Device, id: i64) -> Result<Snapshot> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(Command::Locate(id)).unwrap();
        drop(tx);
        let (out, mut views) = mpsc::unbounded_channel();
        chat.listen(device, &mut rx, &move |s| out.send(s).unwrap())
            .await?;
        let view = views.try_recv()?;
        assert_eq!(view.located, Some(id));
        Ok(view)
    }

    let home = tempfile::tempdir()?;
    let dir = home.path().join("replica");
    pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    device.remember_agents(&Agent::ALL).await?;
    device.draft_for(Agent::Sales, "Sales draft").await?;
    device.draft_for(Agent::Chad, "Chad draft").await?;
    let task = |seq, id, hidden| crate::Change {
        seq,
        hidden,
        job: Job {
            id,
            agent: Agent::Sales,
            request: format!("reminder:task:1:1:{seq}"),
            prompt: "Check totals".into(),
            status: "complete".into(),
            output: "Checked".into(),
            has_image: false,
        },
    };
    device.apply(vec![task(1, 10, true)]).await?;
    let sent = device.queue("Later message").await?;
    let key = sent["request"].as_str().unwrap();
    device
        .acknowledge(key, json!({"request":key,"id":12}))
        .await?;
    drop(device);

    let device = Device::open(&dir).await?;
    let mut chat = Conversation::open(&device).await?;
    assert!(device.apply(vec![task(3, 13, false)]).await?);
    let pending = locate(&mut chat, &device, 11).await?;
    assert_eq!(pending.location, JobLocation::AwaitingSync);
    assert_eq!(pending.agent, Agent::Chad);
    assert_eq!(pending.jobs[0].id, Some(12));
    for missing in [9, 10] {
        let unavailable = locate(&mut chat, &device, missing).await?;
        assert_eq!(unavailable.location, JobLocation::Unavailable);
        assert_eq!(unavailable.agent, Agent::Chad);
    }
    device.apply(vec![task(2, 11, false)]).await?;
    let sales = locate(&mut chat, &device, 11).await?;
    assert_eq!(sales.location, JobLocation::Found);
    assert_eq!(sales.agent, Agent::Sales);
    assert_eq!(sales.draft, "Sales draft");
    assert_eq!(sales.jobs.len(), 1);
    assert_eq!(sales.jobs[0].id, Some(11));
    let chad = locate(&mut chat, &device, 12).await?;
    assert_eq!(chad.location, JobLocation::Found);
    assert_eq!(chad.agent, Agent::Chad);
    assert_eq!(chad.draft, "Chad draft");
    Ok(())
}

#[tokio::test]
async fn an_offline_opt_out_survives_restart_until_the_server_confirms_it() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("replica");
    pairing::local(&dir, home.path())?;
    {
        let device = Device::open(&dir).await?;
        let mut chat = Conversation::open(&device).await?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(Command::Notifications(true)).unwrap();
        tx.send(Command::Notifications(false)).unwrap();
        let stop = move |view: Snapshot| {
            if view.notice.is_some() {
                tx.send(Command::Logout).unwrap();
            }
        };
        timeout(Duration::from_secs(3), chat.listen(&device, &mut rx, &stop)).await??;
    }

    let device = Device::open(&dir).await?;
    let mut chat = Conversation::open(&device).await?;
    assert!(!chat.view.notifications);
    assert!(chat.pending_push.is_some(), "Lost the pending opt-out");
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let api = Router::new().route(
        "/v1/request",
        post(|Json(request): Json<Value>| async move {
            assert_eq!(request, json!({"op":"push","token":null}));
            Json(json!({"enabled":false}))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let confirmed = move |view: Snapshot| {
        assert!(view.connected && !view.push_ready && !view.notifications);
        tx.send(Command::Logout).unwrap();
    };
    timeout(
        Duration::from_secs(3),
        chat.listen(&device, &mut rx, &confirmed),
    )
    .await??;
    assert!(Conversation::open(&device).await?.pending_push.is_none());
    server.abort();
    Ok(())
}

#[tokio::test]
async fn registration_requires_an_exact_ack_and_never_replays_a_stored_token() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("replica");
    let device_id = pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    let mut chat = Conversation::open(&device).await?;
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (requests, mut observed) = mpsc::unbounded_channel();
    let retry = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(request): Json<Value>| {
            let requests = requests.clone();
            let retry = retry.clone();
            async move {
                if request["op"] == "push" {
                    requests.send(request).unwrap();
                    Json(json!({"enabled":retry.swap(true, std::sync::atomic::Ordering::Relaxed)}))
                } else {
                    std::future::pending().await
                }
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(Command::Notifications(true)).unwrap();
    tx.send(Command::PushToken("facade".into())).unwrap();
    let stop = move |view: Snapshot| {
        assert!(!view.push_ready);
        if view.notice.is_some() {
            tx.send(Command::Logout).unwrap();
        }
    };
    timeout(Duration::from_secs(3), chat.listen(&device, &mut rx, &stop)).await??;
    assert_eq!(
        observed.try_recv().unwrap(),
        json!({"op":"push","token":"facade"})
    );
    assert!(
        chat.pending_push.is_some(),
        "Lost the unconfirmed registration"
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(Command::Retry).unwrap();
    let confirmed = move |view: Snapshot| {
        if view.push_ready {
            assert!(view.connected && view.notifications);
            tx.send(Command::Logout).unwrap();
        }
    };
    timeout(
        Duration::from_secs(3),
        chat.listen(&device, &mut rx, &confirmed),
    )
    .await??;
    assert_eq!(
        observed.try_recv().unwrap(),
        json!({"op":"push","token":"facade"})
    );
    assert!(observed.try_recv().is_err());
    assert!(chat.pending_push.is_none());
    let restarted = Conversation::open(&device).await?;
    assert!(restarted.view.notifications && !restarted.view.push_ready);
    assert!(restarted.pending_push.is_none());
    let route = crate::AlertScope::for_device(&device_id).route(42);
    assert!(restarted.view.accepts_alert(42, &route));
    server.abort();
    Ok(())
}

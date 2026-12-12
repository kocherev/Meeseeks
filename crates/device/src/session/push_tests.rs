use super::*;
use axum::{Json, Router, routing::post};
use serde_json::json;
use tokio::time::timeout;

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

use anyhow::{Context, Result};
use axum::{Json, Router, routing::post};
use meeseeks_device::{
    Device, pairing,
    session::{Command, Session},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(3);
type Call = (Value, oneshot::Sender<Value>);

async fn next(calls: &mut mpsc::UnboundedReceiver<Call>) -> Result<Call> {
    timeout(LIMIT, calls.recv())
        .await
        .context("No new request within three seconds")?
        .context("Server stopped")
}

#[tokio::test]
async fn restoring_a_route_retries_an_offline_send_with_its_original_request_id() -> Result<()> {
    handoff(Stall::Receipt).await
}

#[tokio::test]
async fn changing_routes_replays_a_stalled_follow_from_the_saved_cursor() -> Result<()> {
    handoff(Stall::Follow).await
}

#[tokio::test]
async fn route_changes_after_resume_preserve_the_inflight_receipt() -> Result<()> {
    handoff(Stall::Resume).await
}

#[derive(PartialEq)]
enum Stall {
    Receipt,
    Follow,
    Resume,
}

async fn handoff(stall: Stall) -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    let prompt = "Status?";
    let request = if stall != Stall::Follow {
        Device::open(&dir).await?.queue(prompt).await?["request"].clone()
    } else {
        json!("another-device")
    };
    let socket = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let api = Router::new().route(
        "/v1/request",
        post(move |Json(body): Json<Value>| {
            let (reply, response) = oneshot::channel();
            let _ = tx.send((body, reply));
            async move { Json(response.await.unwrap_or_default()) }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(socket, api).await.unwrap() });
    let (tx, mut snapshots) = mpsc::unbounded_channel();
    let session = Session::start(home.path().to_owned(), move |view| {
        let _ = tx.send(view);
    });
    let path = session.path_updates();
    path(true);

    let change = |seq, status, output| {
        json!({
            "seq": seq,
            "job": {"id":7,"request":request,"prompt":prompt,"status":status,"output":output}
        })
    };
    let running = change(1, "running", "");
    let complete = change(2, "complete", "Done.");
    let (after, withheld) = if stall != Stall::Follow {
        let (first, withheld) = next(&mut calls).await?;
        assert_eq!(first["op"], "submit");
        assert_eq!(first["request"], request);
        if stall == Stall::Resume {
            session.send(Command::Retry).unwrap();
        } else {
            path(false);
            path(true);
        }
        let (retry, reply) = next(&mut calls).await.context("Send still stalled")?;
        assert_eq!(retry, first);
        if stall == Stall::Resume {
            for _ in 0..16 {
                path(false);
                path(true);
            }
        }
        reply.send(json!({"id":7,"request":request})).unwrap();
        (0, withheld)
    } else {
        let (initial, reply) = next(&mut calls).await?;
        assert_eq!(initial["after"], 0);
        reply
            .send(json!({"changes":[running],"more":false}))
            .unwrap();
        let (follow, withheld) = next(&mut calls).await?;
        assert_eq!(follow["after"], 1);
        assert_eq!(follow["follow"], true);
        path(true);
        (1, withheld)
    };
    let (updates, reply) = next(&mut calls).await.context("Updates stalled")?;
    assert_eq!(updates["op"], "updates", "Re-sent a confirmed message");
    assert_eq!(updates["after"], after);
    assert_eq!(updates["follow"], false);
    assert_eq!(updates["stream"], false);
    reply
        .send(json!({"changes":[running,complete],"more":false}))
        .unwrap();
    drop(withheld);
    timeout(LIMIT, async {
        while let Some(view) = snapshots.recv().await {
            if view.jobs.last().and_then(|m| m.reply()) == Some("Done.") {
                assert!(view.connected);
                assert_eq!(view.jobs.len(), 1);
                return;
            }
        }
        panic!("Session stopped before delivery");
    })
    .await?;
    drop(session);
    timeout(LIMIT, async { while snapshots.recv().await.is_some() {} }).await?;
    server.abort();
    let device = Device::open(&dir).await?;
    assert_eq!(device.cursor().await?, 2);
    let jobs = device.timeline(10).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].request, request);
    assert_eq!(jobs[0].output, "Done.");
    Ok(())
}

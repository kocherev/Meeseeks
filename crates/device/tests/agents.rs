use anyhow::Result;
use meeseeks_device::{Agent, Change, Device, pairing};
use serde_json::json;

fn change(seq: i64, id: i64, agent: &str, status: &str) -> Change {
    serde_json::from_value(json!({"seq":seq,"job":{
        "id":id, "request":format!("job-{id}"), "prompt":"Hello",
        "agent":agent, "status":status, "output":"Done"
    }}))
    .unwrap()
}

#[tokio::test]
async fn future_or_incomplete_caches_cannot_be_opened() -> Result<()> {
    for version in 1..=8 {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        if version == 8 {
            // A future marker must block opening even with every current column present.
            Device::open(&dir).await?;
        }
        {
            let db = turso::Builder::new_local(dir.join("cache.db").to_str().unwrap())
                .build()
                .await?;
            db.connect()?
                .execute_batch(&format!("PRAGMA user_version={version};"))
                .await?;
        }
        assert!(
            Device::open(&dir).await.is_err(),
            "unexpectedly opened version {version}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn interleaved_history_keeps_one_cursor_and_limits_each_agent_separately() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    let page = vec![
        change(1, 1, "chad", "complete"),
        change(2, 2, "sales", "running"),
    ];
    assert!(!device.apply(page).await?);
    assert_eq!(device.cursor().await?, 2);
    assert_eq!(device.timeline(1).await?[0].id, 1);
    assert_eq!(device.timeline_for(Agent::Sales, 1).await?[0].id, 2);
    assert_eq!(device.busy_agents().await?, [Agent::Sales]);
    assert!(
        device
            .apply(vec![change(3, 2, "chad", "complete")])
            .await
            .is_err()
    );
    assert_eq!(device.cursor().await?, 2);
    device
        .apply(vec![change(3, 2, "sales", "complete")])
        .await?;
    assert!(device.busy_agents().await?.is_empty());
    assert_eq!(device.agent_for_job(2).await?, Some(Agent::Sales));
    assert_eq!(device.agent_for_job(3).await?, None);
    assert_eq!(device.history().await?.as_array().unwrap().len(), 1);
    let sales = device.history_for(Agent::Sales).await?;
    assert_eq!(sales.as_array().unwrap().len(), 1);
    assert_eq!(sales[0]["id"], 2);
    Ok(())
}

#[tokio::test]
async fn a_replayed_command_replaces_the_local_row_before_its_receipt() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    device.remember_agents(&Agent::ALL).await?;
    let prompt = "/recall region";
    let queued = device.enqueue_for(Agent::Sales, prompt, None).await?;
    drop(device);

    let device = Device::open(&dir).await?;
    let mut event = change(1, 7, "sales", "complete");
    event.job.request = queued["request"].as_str().unwrap().into();
    event.job.prompt = prompt.into();
    assert!(!device.apply(vec![event]).await?);
    drop(device);

    let device = Device::open(&dir).await?;
    let jobs = device.timeline_for(Agent::Sales, 10).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].request, queued["request"]);
    assert_eq!(jobs[0].id, 7);
    assert_eq!(jobs[0].status, "complete");
    assert!(device.busy_agents().await?.is_empty());
    assert!(device.timeline(10).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn upgrade_preserves_legacy_work_and_isolates_equal_drafts_after_reopen() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    {
        let db = turso::Builder::new_local(dir.join("cache.db").to_str().unwrap())
            .build()
            .await?;
        db.connect()?.execute_batch(r#"
            CREATE TABLE settings(id INTEGER PRIMARY KEY CHECK(id=1), draft TEXT, alerts INTEGER);
            INSERT INTO settings VALUES(1,'same',1);
            CREATE TABLE inbox(seq INTEGER PRIMARY KEY, job INTEGER, status TEXT, result TEXT);
            INSERT INTO inbox VALUES(7,4,'complete','{"id":4,"request":"old","prompt":"P","status":"complete","output":"A"}');
            CREATE TABLE outbox(id INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, prompt TEXT, job INTEGER);
            INSERT INTO outbox VALUES(1,'legacy','offline',NULL),(2,'accepted','sent',5);
            CREATE TRIGGER clear_sent_draft AFTER INSERT ON outbox BEGIN
                UPDATE settings SET draft='' WHERE draft=NEW.prompt;
            END;"#).await?;
    }
    let device = Device::open(&dir).await?;
    assert_eq!(device.known_agents().await?, [Agent::Chad]);
    device.remember_agents(&Agent::ALL).await?;
    device.draft_for(Agent::Sales, "same").await?;
    device.enqueue_for(Agent::Sales, "same", None).await?;
    assert_eq!(device.read_draft(Agent::Sales).await?, "");
    device.draft_for(Agent::Sales, "new").await?;
    drop(device);
    let device = Device::open(&dir).await?;
    assert_eq!(device.cursor().await?, 7);
    assert_eq!(device.known_agents().await?, Agent::ALL);
    assert_eq!(device.preferences().await?, ("same".into(), true));
    assert_eq!(device.read_draft(Agent::Sales).await?, "new");
    let history = device.timeline(1).await?;
    assert_eq!(
        history
            .iter()
            .map(|j| j.request.as_str())
            .collect::<Vec<_>>(),
        ["old", "legacy", "accepted"]
    );
    assert_eq!(device.agent_for_job(5).await?, Some(Agent::Chad));
    assert_eq!(device.busy_agents().await?, Agent::ALL);
    assert_eq!(
        device.timeline_for(Agent::Sales, 1).await?[0].prompt,
        "same"
    );
    device.remember_agents(&[]).await?;
    assert_eq!(device.known_agents().await?, [Agent::Chad]);
    assert_eq!(device.read_draft(Agent::Sales).await?, "new");
    Ok(())
}

#[tokio::test]
async fn a_quiet_check_advances_the_cursor_without_displacing_a_real_reply() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    let tick = |seq: i64, status: &str, hidden: bool| {
        serde_json::from_value::<Change>(json!({
            "seq":seq,"hidden":hidden, "job":{
                "id":2,"agent":"sales","request":"reminder:task:10:10:22000",
                "prompt":"Check at noon","status":status,"output":"No update."
            }
        }))
        .unwrap()
    };
    device
        .apply(vec![
            change(1, 1, "sales", "complete"),
            tick(2, "running", false),
        ])
        .await?;
    assert_eq!(device.busy_agents().await?, [Agent::Sales]);
    device.apply(vec![tick(3, "complete", true)]).await?;
    drop(device);
    let device = Device::open(&dir).await?;
    assert_eq!(device.cursor().await?, 3);
    assert_eq!(device.timeline_for(Agent::Sales, 1).await?[0].id, 1);
    assert!(device.busy_agents().await?.is_empty());
    assert!(device.apply(vec![tick(4, "failed", true)]).await.is_err());
    assert_eq!(device.cursor().await?, 3);
    device.apply(vec![change(4, 3, "chad", "complete")]).await?;
    assert_eq!(device.timeline(1).await?[0].id, 3);
    Ok(())
}

use anyhow::Result;
use meeseeks::ledger::Ledger;
use meeseeks_device::Agent;
use tempfile::TempDir;
use turso::{Builder, Database};

async fn database(home: &TempDir) -> Result<Database> {
    Ok(
        Builder::new_local(home.path().join("core.db").to_str().unwrap())
            .build()
            .await?,
    )
}

#[tokio::test]
async fn old_turns_remain_with_chad_after_a_second_agent_joins() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = database(&home).await?;
    let conn = db.connect()?;
    conn.execute_batch(
        "CREATE TABLE jobs (
        id INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, prompt TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'queued', output TEXT NOT NULL DEFAULT '', image TEXT);
        INSERT INTO jobs VALUES(1,'old','question','complete','original',NULL);",
    )
    .await?;
    let mut ledger = Ledger::open(conn).await?;
    let old = ledger.accept("old", "question").await?;
    assert_eq!(
        (old.agent, old.id, old.output.as_str()),
        (Agent::Chad, 1, "original")
    );
    assert!(
        ledger
            .accept_for(Agent::Sales, "old", "question", None)
            .await
            .is_err()
    );
    let new = ledger
        .accept_for(Agent::Sales, "new", "question", None)
        .await?;
    assert_eq!(new.id, 2);
    assert!(ledger.claim().await?.is_none());
    assert_eq!(ledger.claim_for(Agent::Sales).await?.unwrap().id, 2);
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.recover().await?;
    assert_eq!(ledger.get(2).await?.unwrap().status, "attention");
    assert_eq!(ledger.get(1).await?.unwrap().output, "original");
    Ok(())
}

#[tokio::test]
async fn lost_receipt_survives_reopen_and_conflicting_retries() -> Result<()> {
    let home = tempfile::tempdir()?;
    let id = {
        let db = database(&home).await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        ledger.accept("r1", "Review pilot").await?.id
    };

    let db = database(&home).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert_eq!(ledger.accept("r1", "Review pilot").await?.id, id);
    assert!(ledger.accept("r1", "Changed prompt").await.is_err());
    let jobs = ledger.recent(10).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].prompt, "Review pilot");
    assert_eq!(jobs[0].status, "queued");
    let events = ledger.events(0, 10).await?;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].seq, events[0].job), (1, id));
    assert_eq!(events[0].status, "queued");
    assert_ne!(ledger.accept("r2", "Review pilot").await?.id, id);
    Ok(())
}

#[tokio::test]
async fn concurrent_deliveries_share_one_receipt() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = database(&home).await?;
    let mut first = Ledger::open(db.connect()?).await?;
    let mut second = Ledger::open(db.connect()?).await?;
    let (a, b) = tokio::join!(
        first.accept("same", "Draft agenda"),
        second.accept("same", "Draft agenda")
    );
    assert_eq!(a?.id, b?.id);
    assert_eq!(first.recent(2).await?.len(), 1);
    assert_eq!(second.events(0, 2).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn event_failure_rolls_back_job_and_does_not_consume_sequence() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = database(&home).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let fault = db.connect()?;
    let reject = "CREATE TRIGGER reject_event BEFORE INSERT ON events BEGIN
                      SELECT RAISE(ABORT, 'simulated event failure');
                  END;";
    fault.execute_batch(reject).await?;
    assert!(ledger.accept("r1", "Draft agenda").await.is_err());
    assert!(ledger.recent(5).await?.is_empty());
    assert!(ledger.events(0, 5).await?.is_empty());
    fault.execute("DROP TRIGGER reject_event", ()).await?;
    let job = ledger.accept("r1", "Draft agenda").await?;
    let events = ledger.events(0, 5).await?;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].seq, events[0].job), (1, job.id));
    ledger.claim().await?.unwrap();
    fault.execute_batch(reject).await?;
    assert!(ledger.finish(job.id, "complete", "Done").await.is_err());
    let unchanged = ledger.get(job.id).await?.unwrap();
    assert_eq!(unchanged.status, "running");
    assert!(unchanged.output.is_empty());
    assert!(ledger.events(2, 1).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn restart_quarantines_uncertain_work_and_preserves_queued_jobs() -> Result<()> {
    let home = tempfile::tempdir()?;
    let (first, second) = {
        let db = database(&home).await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        let a = ledger.accept("r1", "One").await?.id;
        let b = ledger.accept("r2", "Two").await?.id;
        assert!(ledger.finish(b, "complete", "Premature").await.is_err());
        assert_eq!(ledger.claim().await?.unwrap().id, a);
        assert!(ledger.claim().await?.is_none());
        (a, b)
    };
    {
        let db = database(&home).await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        ledger.recover().await?;
        ledger.recover().await?;
        let interrupted = ledger.accept("r1", "One").await?;
        assert_eq!(interrupted.id, first);
        assert_eq!(interrupted.status, "attention");
        assert_eq!(ledger.claim().await?.unwrap().id, second);
        assert!(ledger.finish(second, "queued", "Invalid").await.is_err());
        ledger.finish(second, "complete", "Done").await?;
        assert!(ledger.finish(second, "failed", "Overwrite").await.is_err());
    }
    let db = database(&home).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.recover().await?;
    assert!(ledger.claim().await?.is_none());
    assert_eq!(ledger.recent(1).await?[0].id, second);
    let saved = ledger.get(second).await?.unwrap();
    assert_eq!(saved.status, "complete");
    assert_eq!(saved.output, "Done");
    let mut events = ledger.events(0, 3).await?;
    assert_eq!(events.len(), 3);
    events.extend(ledger.events(events[2].seq, 5).await?);
    let actual: Vec<_> = events
        .iter()
        .map(|e| (e.seq, e.job, e.status.as_str()))
        .collect();
    assert_eq!(
        actual,
        [
            (1, first, "queued"),
            (2, second, "queued"),
            (3, first, "running"),
            (4, first, "attention"),
            (5, second, "running"),
            (6, second, "complete"),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn preserve_attachments_across_restarts_and_exclude_the_bytes_from_replay() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = database(&home).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    assert!(
        ledger
            .accept_with_image("invalid", "Look", Some("https://invalid.example"))
            .await
            .is_err()
    );
    let job = ledger.accept_with_image("pic", "Look", Some(image)).await?;
    assert!(job.has_image);
    assert!(ledger.accept("pic", "Look").await.is_err());
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert_eq!(
        ledger
            .accept_with_image("pic", "Look", Some(image))
            .await?
            .id,
        job.id
    );
    assert_eq!(ledger.image(job.id).await?.as_deref(), Some(image));
    let page = ledger.changes(0).await?;
    assert_eq!(page.changes.len(), 1);
    assert!(page.changes[0].job.has_image);
    assert!(!serde_json::to_string(&page)?.contains("base64"));
    Ok(())
}

#[tokio::test]
async fn changes_reflect_the_event_time_and_cancel_only_the_queued_turn() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = database(&home).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let first = ledger.accept("a", "Go").await?.id;
    ledger.claim().await?;
    let second = ledger.accept("b", "Later").await?.id;
    assert!(!ledger.cancel_queued(first).await?);
    assert!(ledger.cancel_queued(second).await?);
    ledger.finish(first, "complete", "Final").await?;
    let page = ledger.changes(1).await?;
    assert_eq!(page.changes.len(), 4);
    assert_eq!(page.changes[0].job.status, "running");
    assert!(page.changes[0].job.output.is_empty());
    assert_eq!(page.changes[2].job.id, second);
    assert_eq!(page.changes[2].job.status, "failed");
    assert_eq!(page.changes[3].job.output, "Final");
    assert!(ledger.claim().await?.is_none());
    assert!(ledger.changes(6).await.is_err());
    Ok(())
}

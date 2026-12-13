use anyhow::Result;
use jiff::Timestamp;
use meeseeks::ledger::{HistoryOrigin::*, Ledger, advance_history_floor};
use meeseeks_device::Agent::{self, Chad, Sales};
use turso::Builder;

#[tokio::test]
async fn timestamp_failure_rolls_back_the_source_and_its_events() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    let mut ledger = Ledger::open(conn.clone()).await?;
    conn.execute_batch(
        "CREATE TRIGGER reject_timestamp BEFORE INSERT ON job_times BEGIN
            SELECT RAISE(ABORT, 'simulated clock storage failure');
        END;",
    )
    .await?;
    assert!(ledger.accept("first", "Test record").await.is_err());
    assert!(ledger.recent(1).await?.is_empty());
    assert!(ledger.events(0, 1).await?.is_empty());
    conn.execute("DROP TRIGGER reject_timestamp", ()).await?;
    assert_eq!(ledger.accept("first", "Test record").await?.id, 1);
    Ok(())
}

#[tokio::test]
async fn upgrade_retry_and_stopped_restore_keep_dates_and_privacy() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("original.db");
    let created = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let conn = db.connect()?;
        conn.execute_batch(
            "CREATE TABLE jobs (
                id INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, prompt TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued', output TEXT NOT NULL DEFAULT '');
             INSERT INTO jobs VALUES(1,'legacy','Historical question','complete','Original answer');",
        )
        .await?;
        let mut ledger = Ledger::open(conn.clone()).await?;
        assert_eq!(ledger.job_time(1).await?, None);
        let old = ledger.history_job(Chad, 2, 1).await?;
        assert_eq!(old.len(), 2);
        assert!(old.iter().all(|s| s.created_at.is_none()));
        let before = Timestamp::now().as_second();
        let job = ledger.accept("second", "Second question").await?;
        let created = ledger.job_time(job.id).await?.unwrap();
        assert!((before..=Timestamp::now().as_second()).contains(&created));
        assert_eq!(ledger.claim().await?.unwrap().id, 2);
        ledger.finish(2, "complete", "Second answer").await?;
        advance_history_floor(&conn, Chad, 1).await?;
        let mut checkpoint = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await?;
        assert_eq!(checkpoint.next().await?.unwrap().get::<i64>(0)?, 0);
        assert!(checkpoint.next().await?.is_none());
        created
    };
    let restored = home.path().join("restored.db");
    std::fs::copy(&path, &restored)?;
    let db = Builder::new_local(restored.to_str().unwrap())
        .build()
        .await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert_eq!(ledger.accept("second", "Second question").await?.id, 2);
    assert_eq!(ledger.job_time(2).await?, Some(created));
    assert_eq!(ledger.job_time(1).await?, None);
    assert_eq!(ledger.job_time(999).await?, None);
    assert_eq!(ledger.history_floor(Chad).await?, 1);
    assert!(ledger.history_job(Chad, 3, 1).await?.is_empty());
    let restored = ledger.history_job(Chad, 3, 2).await?;
    assert_eq!(restored.len(), 2);
    assert!(restored.iter().all(|s| s.created_at == Some(created)));
    assert_eq!(ledger.get(1).await?.unwrap().output, "Original answer");
    Ok(())
}

#[tokio::test]
async fn visibility_stays_with_the_agent_and_before_the_request() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    let mut ledger = Ledger::open(conn.clone()).await?;
    let custom = Agent::generate();
    for (agent, request) in [
        (Chad, "owner"),
        (Sales, "sales"),
        (custom, "specialist"),
        (Chad, "current"),
    ] {
        let job = ledger
            .accept_for(agent, request, "Harbor agenda", None)
            .await?;
        assert_eq!(ledger.claim_for(agent).await?.unwrap().id, job.id);
        ledger
            .finish(job.id, "complete", &format!("{request} harbor reply"))
            .await?;
    }
    for (agent, job) in [(Chad, 1), (Sales, 2), (custom, 3)] {
        let rows = ledger.search_history(agent, 4, "harbor", 8).await?;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|r| r.agent == agent && r.job == job && !r.routine && !r.truncated)
        );
        assert_eq!((rows[0].origin, rows[1].origin), (OwnerPrompt, AgentReply));
        assert_eq!(rows, ledger.history_job(agent, 4, job).await?);
        assert!(ledger.history_job(agent, job, job).await?.is_empty());
    }
    assert!(ledger.history_job(Sales, 4, 1).await?.is_empty());
    assert!(ledger.history_job(Chad, 4, 3).await?.is_empty());
    assert!(ledger.history_job(Chad, 4, 4).await?.is_empty());
    assert!(ledger.history_job(Chad, 2, 4).await?.is_empty());
    assert!(
        ledger
            .search_history(Agent::generate(), 5, "harbor", 5)
            .await?
            .is_empty()
    );

    let tx = conn.unchecked_transaction().await?;
    advance_history_floor(&tx, Chad, 4).await?;
    tx.rollback().await?;
    assert_eq!(ledger.history_floor(Chad).await?, 0);
    for through in [4, 2, 4] {
        advance_history_floor(&conn, Chad, through).await?;
    }
    assert_eq!(ledger.history_floor(Chad).await?, 4);
    assert_eq!(ledger.history_floor(Sales).await?, 0);
    assert!(
        ledger
            .search_history(Chad, 5, "harbor", 8)
            .await?
            .is_empty()
    );
    assert!(ledger.history_job(Chad, 5, 4).await?.is_empty());
    assert_eq!(ledger.history_job(Sales, 5, 2).await?.len(), 2);
    assert_eq!(ledger.recent(8).await?.len(), 4);
    let new = ledger.accept("fresh", "New harbor decision").await?;
    ledger.claim().await?;
    ledger.finish(new.id, "complete", "Confirmed.").await?;
    let hits = ledger.search_history(Chad, 6, "harbor", 8).await?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].job, new.id);
    assert_eq!(serde_json::to_value(&hits[0])?["origin"], "owner_prompt");
    Ok(())
}

#[tokio::test]
async fn owner_sources_win_over_newer_routines_and_hidden_work_stays_hidden() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    let mut ledger = Ledger::open(conn.clone()).await?;
    ledger
        .accept("decision", "Choose the sea green finish.")
        .await?;
    ledger.claim().await?;
    ledger.finish(1, "complete", "Approved.").await?;
    conn.execute_batch(
        "INSERT INTO jobs (id, request, prompt, status, output) VALUES
        (2,'reminder:7:9','Reminder 7','complete','Reminder · sea green'),
        (3,'reminder:task:9:9:1','Scheduled task 9. Do this now.','complete','Sea green quote arrived'),
        (4,'reminder:task:script:9:9:2','Approved script private','complete','Sea green inventory'),
        (5,'reminder:task:9:9:3','Scheduled task 9','complete','Sea green private'),
        (6,'failed','Sea green','failed','Sea green error'),
        (7,'held','Sea green','attention','Sea green interruption'),
        (8,'hidden','Sea green','complete','Sea green only in a lookup'),
        (9,'queued','Sea green','queued',''),
        (10,'running','Sea green','running','Sea green partial'),
        (11,'sales:9','Sea green','complete','Sea green retired'),
        (12,'command',' /remind list','complete','Sea green scheduled'),
        (13,'attachment','import.txt' || char(10) || 'sea green','complete','Sea green import');
        INSERT INTO quiet_runs VALUES(5);
        INSERT INTO lookup_jobs VALUES(8,'old destination');
        INSERT INTO jobs(id,request,prompt,status,output,image)
          VALUES(14,'image','Sea green photo','complete','Sea green picture','private bytes');",
    ).await?;
    let rows = ledger.search_history(Chad, 15, "green SEA", 8).await?;
    assert!(rows.iter().all(|r| r.created_at.is_some()));
    assert_eq!(rows.iter().map(|r| r.job).collect::<Vec<_>>(), [1, 4, 3, 2]);
    assert_eq!(
        ledger.search_history(Chad, 15, "green", 1).await?,
        rows[..1]
    );
    assert!(
        rows[1..]
            .iter()
            .all(|r| r.origin == AgentReply && r.routine)
    );
    assert_eq!(ledger.history_job(Chad, 15, 3).await?, rows[2..3]);
    assert!(
        ledger
            .search_history(Chad, 15, "private", 8)
            .await?
            .is_empty()
    );
    for hidden in 5..=14 {
        assert!(
            ledger.history_job(Chad, 15, hidden).await?.is_empty(),
            "job {hidden}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn archived_review_pairs_and_inlined_image_data_are_not_agent_sources() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    let ledger = Ledger::open(conn.clone()).await?;
    conn.execute_batch(include_str!("support/archived.sql"))
        .await?;
    conn.execute_batch(
        "UPDATE jobs SET prompt='Imported review' WHERE id=3;
         INSERT INTO jobs(id,request,prompt,status,output) VALUES
           (5,'paste','inline DATA:image/png;base64,synthetic','complete',''),
           (6,'reply','Check the color','complete','inline data:image/png;base64,synthetic');",
    )
    .await?;
    assert!(ledger.history_job(Chad, 7, 3).await?.is_empty());
    assert!(ledger.history_job(Sales, 7, 4).await?.is_empty());
    assert!(
        ledger
            .search_history(Chad, 7, "synthetic", 2)
            .await?
            .is_empty()
    );
    assert!(ledger.history_job(Chad, 7, 5).await?.is_empty());
    let reply = ledger.history_job(Chad, 7, 6).await?;
    assert_eq!(reply.len(), 1);
    assert_eq!(reply[0].origin, OwnerPrompt);
    Ok(())
}

#[tokio::test]
async fn matches_fit_one_verbatim_utf8_excerpt_on_one_side_of_a_job() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let line = "Кав’ярня · CAFÉ-Élan 57";
    let body = format!(
        "CAFÉ first. {} {line} {}",
        "🍀".repeat(32000),
        "😃".repeat(500)
    );
    ledger.accept("question", &body).await?;
    ledger.claim().await?;
    ledger
        .finish(1, "complete", "response with a watermark")
        .await?;
    let sources = ledger.search_history(Chad, 2, "élan кафе", 2).await?;
    assert!(sources.is_empty());
    let found = ledger
        .search_history(Chad, 2, "élan café КАВ 57", 8)
        .await?;
    assert_eq!(found.len(), 1);
    let source = &found[0];
    assert!(source.truncated && source.snippet.len() <= 768);
    assert!(body.contains(&source.snippet) && source.snippet.contains(line));
    for query in ["café watermark", "water", "first 57"] {
        assert!(ledger.search_history(Chad, 2, query, 1).await?.is_empty());
    }
    let by_id = ledger.history_job(Chad, 2, 1).await?;
    assert!(by_id[0].truncated && by_id[0].snippet.len() <= 768);
    assert!(body.starts_with(&by_id[0].snippet));
    assert_eq!(by_id[1].snippet, "response with a watermark");
    assert!(!by_id[1].truncated);
    Ok(())
}

#[tokio::test]
async fn invalid_bounds_and_wildcards_cannot_browse_history() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    let ledger = Ledger::open(conn.clone()).await?;
    for query in [
        "",
        "   ",
        "%_*",
        "q\0",
        "a\nb",
        &"k".repeat(257),
        "one two three four five six seven eight nine",
    ] {
        assert!(ledger.search_history(Chad, 2, query, 1).await.is_err());
    }
    for limit in [0, 9, usize::MAX] {
        assert!(
            ledger
                .search_history(Chad, 2, "alpha", limit)
                .await
                .is_err()
        );
    }
    assert!(ledger.search_history(Chad, 0, "alpha", 1).await.is_err());
    assert!(ledger.history_job(Chad, 0, 1).await.is_err());
    assert!(ledger.history_job(Chad, 2, -1).await.is_err());
    assert!(advance_history_floor(&conn, Chad, -1).await.is_err());
    Ok(())
}

use anyhow::Result;
use meeseeks::ledger::Ledger;
use meeseeks_device::Agent;
use turso::Builder;

#[tokio::test]
async fn retired_requests_keep_a_receipt_without_starting_a_turn() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    for (key, agent, text) in [
        ("demo", Agent::Chad, "/qualify demo"),
        ("list", Agent::Sales, "  /qualify\nsecret"),
        ("empty", Agent::Chad, "/qualify"),
    ] {
        let job = ledger.accept_for(agent, key, text, None).await?;
        assert_eq!(job.status, "failed");
        assert!(!job.output.contains("secret"));
        assert_eq!(ledger.accept_for(agent, key, text, None).await?.id, job.id);
        assert!(ledger.accept_for(agent, key, "other", None).await.is_err());
    }
    assert_eq!(ledger.recent(10).await?.len(), 3);
    for agent in Agent::ALL {
        assert!(ledger.claim_for(agent).await?.is_none());
    }
    assert!(ledger.accept("sales:1", "impersonate").await.is_err());
    let chat = ledger
        .accept("ordinary", "/qualifying is a different word")
        .await?;
    assert_eq!(ledger.claim().await?.unwrap().id, chat.id);
    Ok(())
}

#[tokio::test]
async fn upgrade_holds_unfinished_reviews_and_preserves_completed_reports() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("core.db");
    {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let conn = db.connect()?;
        Ledger::open(conn.clone()).await?;
        conn.execute_batch(include_str!("support/archived.sql"))
            .await?;
        conn.execute_batch(
            "INSERT INTO jobs(id,request,prompt,agent,status) VALUES
                (5,'queued','/qualify demo','chad','queued'),
                (6,'sales:5','Review #5','sales','running'),
                (7,'older','Imported review','chad','queued'),
                (8,'sales:7','Review #7','sales','queued'),
                (9,'orphan',' /qualify','chad','queued'),
                (10,'chat','Hello','sales','queued');
             INSERT INTO qualifications(chad,sales,batch) VALUES(5,6,'{}'),(7,8,'{}');",
        )
        .await?;
    }
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let report = ledger.report(3).await?;
    assert_eq!(report["review_output"], "original review");
    assert_eq!(report["result"]["rows"][0]["verdict"], "qualified");
    ledger.recover().await?;
    let count = ledger.events(0, 40).await?.len();
    ledger.recover().await?;
    assert_eq!(ledger.events(0, 40).await?.len(), count);
    assert_eq!(ledger.report(4).await?, report);
    assert_eq!(ledger.accept("monday", "/qualify demo").await?.id, 3);
    for id in 5..=9 {
        assert_eq!(
            ledger.get(id).await?.unwrap().status,
            "attention",
            "job {id}"
        );
    }
    assert!(ledger.claim().await?.is_none());
    assert_eq!(ledger.claim_for(Agent::Sales).await?.unwrap().id, 10);
    Ok(())
}

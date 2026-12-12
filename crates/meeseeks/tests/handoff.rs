use anyhow::Result;
use meeseeks::ledger::Ledger;
use meeseeks_device::Agent;
use serde_json::json;
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

fn sales() -> String {
    json!({"rows":[
        {"id":"a","verdict":"qualified","quote":"Located in Tampa, Florida.","reason":"Tampa is in Florida."},
        {"id":"b","verdict":"rejected","quote":"Located in Atlanta, Georgia.","reason":"Georgia is outside Florida."}
    ]}).to_string()
}

fn review() -> String {
    let rows = ["a", "b", "c", "d"].map(|id| json!({"id":id,"verdict":"agree","note":""}));
    json!({"rows": rows}).to_string()
}

#[tokio::test]
async fn sales_runs_once_and_only_a_verified_batch_reaches_chad() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("core.db");
    let open = || async {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        Ledger::open(db.connect()?).await
    };
    let mut ledger = open().await?;
    let owner = ledger.accept("monday", "/qualify demo").await?;
    assert!(ledger.claim().await?.is_none(), "Chad started before Sales");
    let child = ledger.claim_for(Agent::Sales).await?.unwrap();
    assert_eq!(ledger.accept("monday", "/qualify demo").await?.id, owner.id);
    assert!(ledger.accept("monday", "/qualify changed").await.is_err());
    assert_eq!(ledger.recent(10).await?.len(), 2);
    let other = ledger.accept("chat", "hello").await?;
    assert_eq!(ledger.claim().await?.unwrap().id, other.id);
    ledger.finish(other.id, "complete", "hello").await?;
    ledger.finish(child.id, "complete", &sales()).await?;
    drop(ledger);

    let mut ledger = open().await?;
    ledger.recover().await?;
    assert!(ledger.claim_for(Agent::Sales).await?.is_none());
    let chad = ledger.claim().await?.unwrap();
    assert_eq!(chad.id, owner.id);
    ledger.finish(chad.id, "complete", &review()).await?;
    drop(ledger);

    let mut ledger = open().await?;
    ledger.recover().await?;
    let result = ledger.accept("monday", "/qualify demo").await?;
    assert_eq!(result.status, "complete");
    assert!(result.output.contains("1 qualified"), "{}", result.output);
    assert!(!result.output.contains("{\"rows\""));
    assert!(ledger.claim().await?.is_none());
    assert!(ledger.claim_for(Agent::Sales).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn invalid_input_has_a_receipt_and_never_becomes_a_model_turn() -> Result<()> {
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    for (id, agent, prompt) in [
        ("empty", Agent::Chad, "/qualify"),
        ("bad", Agent::Chad, "/qualify {bad json}"),
        ("wrong", Agent::Sales, "/qualify demo"),
    ] {
        let invalid = ledger.accept_for(agent, id, prompt, None).await?;
        assert_eq!(invalid.status, "failed");
        assert_eq!(
            ledger.accept_for(agent, id, prompt, None).await?.id,
            invalid.id
        );
    }
    let wrong = ledger.get(3).await?.unwrap();
    assert!(wrong.output.contains("Chad"));
    let no_evidence = r#"/qualify {"criterion":"Based in Florida","leads":[{"id":"a","key":"test","name":"Example","evidence":""}]}"#;
    let job = ledger.accept("no_evidence", no_evidence).await?;
    assert_eq!(job.status, "failed");
    assert!(job.output.contains("evidence"), "{}", job.output);
    let sensitive = ledger.accept("private", "/qualify {PRIVATE}").await?;
    assert!(!sensitive.output.contains("PRIVATE"));
    for agent in Agent::ALL {
        assert!(ledger.claim_for(agent).await?.is_none());
    }
    let chat = ledger
        .accept("ordinary", "/qualifying is a different word")
        .await?;
    assert_eq!(ledger.claim().await?.unwrap().id, chat.id);
    Ok(())
}

#[tokio::test]
async fn an_interrupted_stage_stays_stopped_after_restart() -> Result<()> {
    for second in [false, true] {
        let db = database().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        let owner = ledger.accept("demo", "/qualify demo").await?;
        let child = ledger.claim_for(Agent::Sales).await?.unwrap();
        if second {
            ledger.finish(child.id, "complete", &sales()).await?;
            assert_eq!(ledger.claim().await?.unwrap().id, owner.id);
        }
        ledger.recover().await?;
        assert_eq!(
            ledger
                .get(if second { owner.id } else { child.id })
                .await?
                .unwrap()
                .status,
            "attention"
        );
        assert!(ledger.claim_for(Agent::Sales).await?.is_none());
        if second {
            assert!(ledger.claim().await?.is_none());
        }
        assert_eq!(ledger.recent(10).await?.len(), 2);
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_to_record_the_handoff_leaves_no_orphan_jobs_or_events() -> Result<()> {
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    db.connect()?
        .execute_batch(
            "CREATE TRIGGER no_sales BEFORE INSERT ON jobs WHEN NEW.agent='sales'
         BEGIN SELECT RAISE(ABORT,'write failed'); END;",
        )
        .await?;
    assert!(ledger.accept("demo", "/qualify demo").await.is_err());
    assert!(ledger.recent(10).await?.is_empty());
    assert!(ledger.events(0, 10).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_attached_list_survives_a_failed_final_write_without_a_partial_report() -> Result<()> {
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let source = json!({"criterion":"Based in Texas.","leads":[
        {"id":"x","key":"test","name":"Fictional Business","evidence":"Based in Texas."}
    ]});
    let prompt = format!("/qualify\n\nTest List.JSON\n{source}");
    let owner = ledger.accept("import", &prompt).await?;
    let child = ledger.claim_for(Agent::Sales).await?.unwrap();
    let sales =
        json!({"rows":[{"id":"x","verdict":"qualified","quote":"Texas","reason":"In Texas."}]})
            .to_string();
    ledger.finish(child.id, "complete", &sales).await?;
    assert_eq!(ledger.claim().await?.unwrap().prompt, prompt);
    db.connect()?
        .execute_batch(
            "CREATE TRIGGER fail_result BEFORE UPDATE OF status ON jobs WHEN NEW.status='complete'
         BEGIN SELECT RAISE(ABORT,'write failed'); END;",
        )
        .await?;
    let review = json!({"rows":[{"id":"x","verdict":"agree","note":""}]}).to_string();
    assert!(ledger.finish(owner.id, "complete", &review).await.is_err());
    ledger.recover().await?;
    let saved = ledger.report(owner.id).await?;
    assert_eq!(saved["batch"], source);
    assert_eq!(saved["sales_output"], sales);
    assert!(saved["review_output"].is_null() && saved["result"].is_null());
    assert_eq!(saved["status"], "attention");
    assert!(ledger.claim().await?.is_none());
    Ok(())
}

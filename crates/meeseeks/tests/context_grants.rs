use anyhow::Result;
use meeseeks::ledger::{ChatAccess, ChatTools, Ledger};
use meeseeks_device::{Agent, context::Grant};

#[tokio::test]
async fn capture_is_bound_to_the_original_active_chat_and_device() -> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let grant = Grant {
        version: 1,
        capture_revision: Some(7),
    };
    let access = ChatAccess {
        tools: ChatTools::Scripts,
        management: 0,
        context: Some(grant),
    };
    let input = "We now quote in euros for Acme.";
    let legacy = ledger
        .accept_chat(Agent::Sales, "old", input, None, ChatTools::Tasks)
        .await?;
    ledger
        .accept_with_access(Agent::Sales, "old", input, Some("phone"), &access)
        .await?;
    ledger.claim_for(Agent::Sales).await?;
    assert!(ledger.context_origin(legacy.id).await.is_err());
    ledger.finish(legacy.id, "complete", "Done").await?;
    let job = ledger
        .accept_with_access(Agent::Sales, "new", input, Some("phone"), &access)
        .await?;
    assert!(ledger.context_origin(job.id).await.is_err());
    let retry = ChatAccess {
        tools: ChatTools::Scripts,
        management: 1,
        context: Some(Grant {
            version: 1,
            capture_revision: Some(9),
        }),
    };
    ledger
        .accept_with_access(Agent::Sales, "new", input, None, &retry)
        .await?;
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.claim_for(Agent::Sales).await?;
    assert_eq!(
        ledger.context_origin(job.id).await?,
        (Some("phone".into()), grant)
    );
    assert!(ledger.agent_origin(job.id, 1).await.is_err());
    ledger.finish(job.id, "complete", "Saved").await?;
    assert!(ledger.context_origin(job.id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn invalid_grants_leave_no_work_or_authority() -> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    for grant in [
        Grant {
            version: 0,
            capture_revision: None,
        },
        Grant {
            version: 1,
            capture_revision: Some(0),
        },
    ] {
        let access = ChatAccess {
            tools: ChatTools::Scripts,
            management: 1,
            context: Some(grant),
        };
        assert!(
            ledger
                .accept_with_access(Agent::Chad, "bad", "Morning meetings", None, &access)
                .await
                .is_err()
        );
    }
    assert!(ledger.recent(10).await?.is_empty());
    Ok(())
}

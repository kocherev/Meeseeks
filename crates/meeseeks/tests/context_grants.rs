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
        roster_revision: None,
        capability_revision: None,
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
            roster_revision: None,
            capability_revision: None,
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
            roster_revision: None,
            capability_revision: None,
        },
        Grant {
            version: 1,
            capture_revision: Some(0),
            roster_revision: None,
            capability_revision: None,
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

#[tokio::test]
async fn delegation_needs_a_pinned_roster_and_never_advances_on_replay() -> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let grant = |version, revision| Grant {
        version,
        capture_revision: None,
        roster_revision: revision,
        capability_revision: None,
    };
    let access = |management, context| ChatAccess {
        tools: ChatTools::Scripts,
        management,
        context,
    };
    let prompt = "Ask Sales to review the quote";
    for invalid in [
        access(2, None),
        access(2, Some(grant(2, Some(1)))),
        access(2, Some(grant(3, None))),
        access(2, Some(grant(3, Some(0)))),
        access(3, Some(grant(3, Some(1)))),
        access(1, Some(grant(3, Some(1)))),
    ] {
        assert!(
            ledger
                .accept_with_access(Agent::Chad, "bad", prompt, None, &invalid)
                .await
                .is_err()
        );
    }
    assert!(ledger.recent(10).await?.is_empty());
    let first = grant(3, Some(2));
    let source = ledger
        .accept_with_access(
            Agent::Chad,
            "ask",
            prompt,
            Some("phone"),
            &access(2, Some(first)),
        )
        .await?;
    ledger
        .accept_with_access(
            Agent::Chad,
            "ask",
            prompt,
            None,
            &access(2, Some(grant(3, Some(5)))),
        )
        .await?;
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.claim().await?;
    assert_eq!(
        ledger.context_origin(source.id).await?,
        (Some("phone".to_owned()), first)
    );
    ledger
        .delegate(source.id, Agent::Sales, "Review the quote", 1)
        .await?;
    Ok(())
}

#[tokio::test]
async fn skill_access_keeps_the_original_policy_across_restart_and_retry() -> Result<()> {
    use serde_json::{from_value, json, to_value};
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let access = |version, revision| -> Result<ChatAccess> {
        Ok(ChatAccess {
            tools: ChatTools::Scripts,
            management: 0,
            context: Some(from_value(json!({
                "version":version,"capability_revision":revision
            }))?),
        })
    };
    let message = "Check the approved prices.";
    for (version, revision) in [(3, 7), (4, 0), (4, -1)] {
        assert!(
            ledger
                .accept_with_access(
                    Agent::Sales,
                    "bad-pin",
                    message,
                    None,
                    &access(version, revision)?
                )
                .await
                .is_err()
        );
    }
    assert!(ledger.recent(5).await?.is_empty());
    let first = ledger
        .accept_with_access(
            Agent::Sales,
            "look",
            message,
            Some("desktop"),
            &access(4, 7)?,
        )
        .await?;
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    let replay = ledger
        .accept_with_access(Agent::Sales, "look", message, Some("phone"), &access(4, 8)?)
        .await?;
    assert_eq!(first.id, replay.id);
    ledger.claim_for(Agent::Sales).await?;
    let (device, grant) = ledger.context_origin(first.id).await?;
    assert_eq!(device.as_deref(), Some("desktop"));
    assert_eq!(
        to_value(grant)?,
        json!({"version":4,"capability_revision":7})
    );
    ledger.finish(first.id, "complete", "done").await?;
    assert!(ledger.context_origin(first.id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_removed_source_retires_only_the_affected_context_and_never_the_owner_history()
-> Result<()> {
    use meeseeks::ledger::LibrarySource;
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let source = LibrarySource::Feed {
        id: "prices".to_owned(),
    };
    let access = ChatAccess {
        tools: ChatTools::Scripts,
        management: 0,
        context: Some(Grant {
            version: 4,
            capture_revision: None,
            roster_revision: None,
            capability_revision: Some(1),
        }),
    };
    for (id, agent) in [
        (1i64, Agent::Sales),
        (2, Agent::Sales),
        (3, Agent::Chad),
        (4, Agent::Sales),
        (5, Agent::Sales),
    ] {
        let job = ledger
            .accept_with_access(
                agent,
                &format!("source-{id}"),
                "Compare prices",
                None,
                &access,
            )
            .await?;
        assert_eq!(job.id, id);
        assert!(ledger.bind_source(id, &source).await.is_err());
        if id == 5 {
            break;
        }
        ledger.claim_for(agent).await?;
        if id >= 2 {
            ledger.bind_source(id, &source).await?;
        }
        ledger.finish(id, "complete", "Private comparison").await?;
        assert!(ledger.bind_source(id, &source).await.is_err());
    }
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert_eq!(ledger.library_sources().await?.len(), 2);
    ledger.detach_library(Agent::Sales).await?;
    ledger.detach_library(Agent::Sales).await?;
    assert_eq!(ledger.context_revision(Agent::Sales).await?, 1);
    assert_eq!(ledger.context_revision(Agent::Chad).await?, 0);
    assert_eq!(
        ledger.library_sources().await?.get(&Agent::Chad),
        Some(&vec![source])
    );
    ledger.claim_for(Agent::Sales).await?;
    ledger.finish(5, "complete", "New chat").await?;
    for (id, agent, visible) in [
        (1, Agent::Sales, true),
        (2, Agent::Sales, false),
        (3, Agent::Chad, true),
        (4, Agent::Sales, false),
        (5, Agent::Sales, true),
    ] {
        assert_eq!(!ledger.history_job(agent, 6, id).await?.is_empty(), visible);
        assert_eq!(ledger.get(id).await?.unwrap().status, "complete");
    }
    Ok(())
}

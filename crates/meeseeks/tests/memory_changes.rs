use Agent::{Chad, Sales};
use anyhow::Result;
use meeseeks::memory::{Action, Capture, Hits, Notebook, Origin, Reason, Revision};
use meeseeks_device::Agent;
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

fn origin(agent: Agent, job: i64) -> Origin {
    Origin {
        agent,
        job: Some(job),
        at_ms: 1_800_000_000_000 + job,
        excerpt: Some(format!("Owner excerpt {job}")),
        capture_revision: None,
        reason: Reason::Requested,
    }
}

fn save(text: &str) -> Action {
    Action::Save { text: text.into() }
}

fn correct(text: &str) -> Action {
    Action::Correct { text: text.into() }
}

#[tokio::test]
async fn a_history_failure_cannot_commit_an_edit_or_retirement() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let original = notes.set("chad", "currency", 0, Some("USD")).await?;
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_revision BEFORE INSERT ON note_revisions
         BEGIN SELECT RAISE(ABORT,'simulated history failure'); END;",
        )
        .await?;
    for text in [Some("CAD"), None] {
        assert!(notes.set("chad", "currency", 1, text).await.is_err());
        assert_eq!(
            notes.recall(Agent::Chad, "currency").await?,
            std::slice::from_ref(&original)
        );
    }
    fault.execute("DROP TRIGGER reject_revision", ()).await?;
    let saved = notes.set("chad", "currency", 1, Some("CAD")).await?;
    assert_eq!(saved.revision, 2);
    let versions = notes.history(Chad, "currency").await?;
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[1].note, original);
    Ok(())
}

#[tokio::test]
async fn prior_installations_keep_only_their_last_known_revision_with_no_guessed_source()
-> Result<()> {
    let db = database().await?;
    db.connect()?
        .execute_batch(
            "CREATE TABLE approved_notes (
           scope TEXT NOT NULL, name TEXT NOT NULL, revision INTEGER NOT NULL,
           body TEXT, document TEXT NOT NULL UNIQUE, PRIMARY KEY(scope,name)
         );
         INSERT INTO approved_notes VALUES ('chad','currency',6,'GBP','original');",
        )
        .await?;
    for _ in 0..2 {
        let notes = Notebook::open(db.connect()?).await?;
        assert_eq!(notes.capture(Chad).await?, Capture::default());
        let history = notes.history(Chad, "currency").await?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].note.revision, 6);
        assert_eq!(history[0].note.id, "original");
        assert_eq!(history[0].reason, Reason::Legacy);
        assert_eq!((history[0].job, history[0].at_ms), (None, None));
        assert!(notes.visible(Sales).await?.is_empty());
    }
    let mut notes = Notebook::open(db.connect()?).await?;
    notes.set("chad", "currency", 6, Some("EUR")).await?;
    let history = notes.history(Chad, "currency").await?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].reason, Reason::Manual);
    assert!(history[0].at_ms.is_some());
    Ok(())
}

#[tokio::test]
async fn a_receipt_is_bound_to_the_actual_origin_and_cannot_rewrite_later_decisions() -> Result<()>
{
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let source = origin(Chad, 1);
    let first = notes
        .apply(&source, "save", "currency", 0, &save("EUR"))
        .await?;
    assert_eq!(first.revision, 1);
    assert!(notes.visible(Sales).await?.is_empty());
    assert!(notes.history(Sales, "currency").await?.is_empty());
    assert!(
        notes
            .apply(&origin(Sales, 1), "save", "currency", 0, &save("EUR"))
            .await
            .is_err()
    );
    assert!(
        notes
            .apply(&origin(Chad, 2), "save", "currency", 0, &save("EUR"))
            .await
            .is_err()
    );
    assert!(
        notes
            .apply(&source, "save", "currency", 0, &save("USD"))
            .await
            .is_err()
    );
    let edited = notes
        .apply(&origin(Chad, 2), "correct", "currency", 1, &correct("USD"))
        .await?;
    assert!(
        notes
            .apply(&origin(Chad, 3), "stale", "currency", 1, &correct("CAD"))
            .await
            .is_err()
    );
    drop(notes);
    let mut notes = Notebook::open(db.connect()?).await?;
    let replay = notes
        .apply(&source, "save", "currency", 0, &save("EUR"))
        .await?;
    assert_eq!(first, replay);
    assert_eq!(notes.recall(Chad, "Currency?").await?[0].id, edited.id);
    let undo = notes
        .apply(&origin(Chad, 3), "undo", "currency", 2, &Action::Undo {})
        .await?;
    assert_eq!(undo.revision, 3);
    assert_ne!(undo.id, first.id);
    let versions = notes.history(Chad, "currency").await?;
    let json = serde_json::to_string(&versions)?;
    assert_eq!(serde_json::from_str::<Vec<Revision>>(&json)?, versions);
    assert_eq!(
        versions.iter().map(|v| v.note.revision).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert_eq!(versions[0].note.text.as_deref(), Some("EUR"));
    assert_eq!(versions[1].note.text.as_deref(), Some("USD"));
    assert_eq!(versions[2].job, Some(1));
    assert_eq!(versions[2].at_ms, Some(source.at_ms));
    assert_eq!(versions[2].excerpt, source.excerpt);
    assert_eq!(versions[2].reason, Reason::Requested);
    assert!(versions[2].audience.is_empty());
    assert!(
        !notes
            .prompt(Chad, "currency")
            .await?
            .contains("Owner excerpt")
    );
    Ok(())
}

#[tokio::test]
async fn capture_requires_a_live_agent_specific_grant_and_can_never_share_or_forget() -> Result<()>
{
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let mut auto = Origin {
        reason: Reason::Decision,
        capture_revision: Some(1),
        ..origin(Chad, 1)
    };
    assert!(
        notes
            .apply(&auto, "write", "currency", 0, &save("USD"))
            .await
            .is_err()
    );
    let enabled = notes.set_capture(Chad, 0, true).await?;
    assert!(enabled.enabled);
    assert_eq!(enabled, notes.set_capture(Chad, 0, true).await?);
    assert_eq!(
        enabled,
        serde_json::from_str(&serde_json::to_string(&enabled)?)?
    );
    drop(notes);
    let mut notes = Notebook::open(db.connect()?).await?;
    assert_eq!(enabled, notes.capture(Chad).await?);
    assert_eq!(notes.capture(Sales).await?, Capture::default());
    auto.agent = Sales;
    assert!(
        notes
            .apply(&auto, "write", "currency", 0, &save("USD"))
            .await
            .is_err()
    );
    auto.agent = Chad;
    auto.job = None;
    assert!(
        notes
            .apply(&auto, "write", "currency", 0, &save("USD"))
            .await
            .is_err()
    );
    auto.job = Some(1);
    notes
        .apply(&auto, "write", "currency", 0, &save("USD"))
        .await?;
    assert_eq!(notes.banks(Chad, "test").await?, [None, None]);
    auto.job = Some(2);
    for action in [
        Action::Share { recipient: Sales },
        Action::Forget {},
        Action::Undo {},
    ] {
        assert!(
            notes
                .apply(&auto, "no-access", "currency", 1, &action)
                .await
                .is_err()
        );
    }
    let off = notes.set_capture(Chad, enabled.revision, false).await?;
    assert!(!off.enabled);
    assert!(notes.set_capture(Chad, 0, true).await.is_err());
    let on = notes.set_capture(Chad, off.revision, true).await?;
    assert!(
        notes
            .apply(&auto, "update", "currency", 1, &correct("CAD"))
            .await
            .is_err()
    );
    auto.capture_revision = Some(on.revision);
    notes
        .apply(&auto, "update", "currency", 1, &correct("CAD"))
        .await?;
    assert_eq!(
        notes.history(Chad, "currency").await?[0].reason,
        Reason::Decision
    );
    Ok(())
}

#[tokio::test]
async fn forgetting_redacts_history_and_blocks_old_replay_undo_and_automatic_recreation()
-> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let saved = notes
        .apply(&origin(Chad, 1), "one", "color", 0, &save("violet"))
        .await?;
    notes
        .apply(&origin(Chad, 2), "two", "color", 1, &correct("teal"))
        .await?;
    let share = Action::Share { recipient: Sales };
    notes
        .apply(&origin(Chad, 3), "three", "color", 2, &share)
        .await?;
    let publication = notes.approve_index("chad", "color", 3, "server").await?;
    notes.confirm_index(&publication).await?;
    let retired = notes
        .apply(&origin(Chad, 4), "four", "color", 3, &Action::Forget {})
        .await?;
    drop(notes);
    let mut notes = Notebook::open(db.connect()?).await?;
    let old = notes
        .apply(&origin(Chad, 1), "one", "color", 0, &save("violet"))
        .await?;
    assert_eq!(old, saved);
    assert_eq!(
        retired,
        notes
            .apply(&origin(Chad, 4), "four", "color", 3, &Action::Forget {})
            .await?
    );
    let history = notes.history(Chad, "color").await?;
    assert_eq!(history.len(), 4);
    assert!(
        history
            .iter()
            .all(|v| v.note.text.is_none() && v.excerpt.is_none())
    );
    assert!(
        notes
            .apply(&origin(Chad, 5), "undo", "color", 4, &Action::Undo {})
            .await
            .is_err()
    );
    assert!(
        notes
            .apply(&origin(Chad, 5), "edit", "color", 4, &correct("teal"))
            .await
            .is_err()
    );
    assert_eq!(notes.history(Chad, "color").await?, history);
    let grant = notes.set_capture(Chad, 0, true).await?;
    let auto = Origin {
        capture_revision: Some(grant.revision),
        reason: Reason::Preference,
        ..origin(Chad, 6)
    };
    assert!(
        notes
            .apply(&auto, "revive", "color", 4, &save("teal"))
            .await
            .is_err()
    );
    let hits = Hits {
        destination: "server".into(),
        agent: vec![publication.document],
        ..Hits::default()
    };
    for agent in [Chad, Sales] {
        assert!(notes.search(agent, "color", &hits).await?.is_empty());
        assert_eq!(notes.prompt(agent, "color").await?, "color");
    }
    notes
        .apply(&origin(Chad, 7), "new", "color", 4, &save("amber"))
        .await?;
    assert!(notes.visible(Sales).await?.is_empty());
    notes
        .apply(&origin(Chad, 8), "undo-new", "color", 5, &Action::Undo {})
        .await?;
    assert!(notes.visible(Chad).await?.is_empty());
    assert!(!serde_json::to_string(&notes.history(Chad, "color").await?)?.contains("amber"));
    Ok(())
}

#[tokio::test]
async fn a_named_share_is_exact_local_and_never_opens_the_senders_bank() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let company = notes.set("company", "currency", 0, Some("CHF")).await?;
    let global = notes
        .approve_index("company", "currency", 1, "server")
        .await?;
    notes.confirm_index(&global).await?;
    notes
        .apply(&origin(Chad, 1), "record", "currency", 0, &save("USD"))
        .await?;
    assert!(
        notes
            .apply(
                &origin(Chad, 2),
                "self",
                "currency",
                1,
                &Action::Share { recipient: Chad }
            )
            .await
            .is_err()
    );
    let share = Action::Share { recipient: Sales };
    let receipt = notes
        .apply(&origin(Chad, 2), "grant", "currency", 1, &share)
        .await?;
    let item = notes.approve_index("chad", "currency", 2, "server").await?;
    notes.confirm_index(&item).await?;
    let hits = Hits {
        agent: vec![item.document.clone()],
        company: vec![global.document.clone()],
        destination: "server".into(),
    };
    assert_eq!(notes.banks(Sales, "server").await?, [None, None]);
    assert!(notes.search(Sales, "budget", &hits).await?.is_empty());
    let first = notes.search(Sales, "Currency?", &hits).await?;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, receipt.id);
    assert_eq!(notes.visible(Sales).await?, first);
    assert!(notes.history(Sales, "currency").await?.is_empty());
    assert_eq!(notes.history(Chad, "currency").await?[0].audience, [Sales]);
    let prompt = notes.prompt(Sales, "Currency?").await?;
    assert!(prompt.contains("USD") && !prompt.contains("CHF") && !prompt.contains("Owner excerpt"));
    let local = notes.set("sales", "currency", 0, Some("EUR")).await?;
    assert_eq!(notes.visible(Sales).await?, [local]);
    notes.set("sales", "currency", 1, None).await?;
    assert_eq!(notes.visible(Sales).await?, first);
    notes
        .apply(
            &origin(Chad, 3),
            "revoke",
            "currency",
            2,
            &Action::Unshare { recipient: Sales },
        )
        .await?;
    assert_eq!(
        notes.search(Sales, "Currency?", &hits).await?,
        std::slice::from_ref(&company)
    );
    assert!(notes.confirm_index(&item).await.is_err());
    assert!(notes.search(Chad, "budget", &hits).await?.is_empty());
    assert!(
        notes
            .apply(
                &origin(Chad, 4),
                "undo-revoke",
                "currency",
                3,
                &Action::Undo {}
            )
            .await
            .is_err()
    );
    assert_eq!(
        receipt,
        notes
            .apply(&origin(Chad, 2), "grant", "currency", 1, &share)
            .await?
    );
    assert_eq!(notes.visible(Sales).await?, std::slice::from_ref(&company));
    notes
        .apply(&origin(Chad, 5), "again", "currency", 3, &share)
        .await?;
    assert_ne!(notes.search(Sales, "Currency?", &hits).await?, first);
    notes
        .apply(&origin(Chad, 6), "correct", "currency", 4, &correct("CAD"))
        .await?;
    assert_eq!(notes.visible(Sales).await?, std::slice::from_ref(&company));
    notes
        .apply(&origin(Chad, 7), "undo", "currency", 5, &Action::Undo {})
        .await?;
    assert_eq!(notes.visible(Sales).await?, [company]);
    assert_eq!(notes.visible(Chad).await?[0].text.as_deref(), Some("USD"));
    Ok(())
}

#[tokio::test]
async fn a_failed_grant_leaves_no_audience_receipt_or_version() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let first = notes.set("chad", "renewal", 0, Some("January")).await?;
    let grant = Action::Share { recipient: Sales };
    let source = origin(Chad, 1);
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_share BEFORE INSERT ON note_shares
         BEGIN SELECT RAISE(ABORT,'simulated share failure'); END;",
        )
        .await?;
    assert!(
        notes
            .apply(&source, "grant", "renewal", 1, &grant)
            .await
            .is_err()
    );
    assert_eq!(notes.visible(Chad).await?, [first]);
    assert!(notes.visible(Sales).await?.is_empty());
    assert_eq!(notes.history(Chad, "renewal").await?.len(), 1);
    fault.execute("DROP TRIGGER reject_share", ()).await?;
    let receipt = notes.apply(&source, "grant", "renewal", 1, &grant).await?;
    assert_eq!(receipt.revision, 2);
    assert_eq!(notes.visible(Sales).await?[0].id, receipt.id);
    notes
        .apply(&origin(Chad, 2), "undo", "renewal", 2, &Action::Undo {})
        .await?;
    assert!(notes.visible(Sales).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn rejected_edits_release_the_database_before_the_next_writer_arrives() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("core.db");
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut first = Notebook::open(db.connect()?).await?;
    let mut second = Notebook::open(db.connect()?).await?;
    first.set("chad", "renewal", 0, Some("April")).await?;
    assert!(
        first
            .apply(&origin(Chad, 1), "stale", "renewal", 0, &correct("May"))
            .await
            .is_err()
    );
    second
        .apply(&origin(Chad, 2), "next", "renewal", 1, &correct("June"))
        .await?;
    assert!(
        second
            .set("chad", "renewal", 1, Some("August"))
            .await
            .is_err()
    );
    first.set("chad", "renewal", 2, Some("October")).await?;
    assert!(first.set_capture(Chad, 2, false).await.is_err());
    second.set_capture(Chad, 0, true).await?;
    db.connect()?
        .execute_batch(
            "CREATE TRIGGER reject_index BEFORE INSERT ON note_index
         BEGIN SELECT RAISE(ABORT,'simulated index failure'); END;",
        )
        .await?;
    assert!(
        first
            .approve_index("chad", "renewal", 3, "server")
            .await
            .is_err()
    );
    second.set("chad", "renewal", 3, None).await?;
    Ok(())
}

#[tokio::test]
async fn source_excerpts_are_bounded_and_kept_out_of_receipts() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    for source in [
        Origin {
            job: Some(0),
            ..origin(Chad, 1)
        },
        Origin {
            at_ms: 0,
            ..origin(Chad, 1)
        },
        Origin {
            excerpt: Some("raw\nchat".into()),
            ..origin(Chad, 1)
        },
        Origin {
            excerpt: Some("é".repeat(81)),
            ..origin(Chad, 1)
        },
        Origin {
            reason: Reason::Manual,
            ..origin(Chad, 1)
        },
        Origin {
            reason: Reason::Preference,
            ..origin(Chad, 1)
        },
    ] {
        assert!(
            notes
                .apply(&source, "one", "currency", 0, &save("GBP"))
                .await
                .is_err()
        );
    }
    for op in ["", "\n", &"a".repeat(129)] {
        assert!(
            notes
                .apply(&origin(Chad, 1), op, "currency", 0, &save("GBP"))
                .await
                .is_err()
        );
    }
    assert!(notes.history(Chad, "currency").await?.is_empty());
    let excerpt = "é".repeat(80);
    let source = Origin {
        excerpt: Some(excerpt.clone()),
        ..origin(Chad, 1)
    };
    let saved = notes
        .apply(&source, "one", "currency", 0, &save("GBP"))
        .await?;
    assert!(!serde_json::to_string(&saved)?.contains(&excerpt));
    assert_eq!(
        notes.history(Chad, "currency").await?[0].excerpt.as_ref(),
        Some(&excerpt)
    );
    Ok(())
}

#[tokio::test]
async fn competing_edits_produce_one_revision_and_one_replayable_receipt_after_disk_restart()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("core.db");
    let (source, operation, action, receipt) = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let mut a = Notebook::open(db.connect()?).await?;
        let mut b = Notebook::open(db.connect()?).await?;
        a.set("chad", "renewal", 0, Some("April")).await?;
        let left = (origin(Chad, 1), "first", correct("February"));
        let right = (origin(Chad, 2), "second", correct("October"));
        let (one, two) = tokio::join!(
            a.apply(&left.0, left.1, "renewal", 1, &left.2),
            b.apply(&right.0, right.1, "renewal", 1, &right.2)
        );
        match (one, two) {
            (Ok(receipt), Err(_)) => (left.0, left.1, left.2, receipt),
            (Err(_), Ok(receipt)) => (right.0, right.1, right.2, receipt),
            states => panic!("Expected exactly one current edit, got {states:?}"),
        }
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    assert_eq!(notes.history(Chad, "renewal").await?.len(), 2);
    assert_eq!(
        notes
            .apply(&source, operation, "renewal", 1, &action)
            .await?,
        receipt
    );
    assert_eq!(notes.visible(Chad).await?[0].id, receipt.id);
    Ok(())
}

#[test]
fn operation_arguments_cannot_supply_their_own_caller_or_source() {
    for action in [
        r#"{"action":"save","text":"GBP","agent":"sales"}"#,
        r#"{"action":"correct","text":"GBP","job":17}"#,
        r#"{"action":"share","recipient":"sales","scope":"company"}"#,
        r#"{"action":"forget","scope":"company"}"#,
        r#"{"action":"undo","capture_revision":42}"#,
    ] {
        assert!(serde_json::from_str::<Action>(action).is_err(), "{action}");
    }
}

#[tokio::test]
async fn concurrent_retries_share_one_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("core.db");
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut first = Notebook::open(db.connect()?).await?;
    let mut second = Notebook::open(db.connect()?).await?;
    let source = origin(Sales, 21);
    let action = save("May");
    let (one, two) = tokio::join!(
        first.apply(&source, "save", "renewal", 0, &action),
        second.apply(&source, "save", "renewal", 0, &action)
    );
    assert_eq!(one?, two?);
    assert_eq!(first.history(Sales, "renewal").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn specialists_keep_their_capture_settings_and_cannot_replace_a_peer_share() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let alex = Agent::generate();
    assert!(notes.policies().await?.is_empty());
    let consent = notes.set_capture(alex, 0, true).await?;
    assert_eq!(
        notes.policies().await?,
        std::collections::HashMap::from([(alex, consent)])
    );
    notes
        .apply(&origin(Chad, 1), "a", "currency", 0, &save("EUR"))
        .await?;
    notes
        .apply(&origin(alex, 2), "b", "currency", 0, &save("GBP"))
        .await?;
    let share = Action::Share { recipient: Sales };
    notes
        .apply(&origin(Chad, 3), "c", "currency", 1, &share)
        .await?;
    assert!(
        notes
            .apply(&origin(alex, 4), "d", "currency", 1, &share)
            .await
            .is_err()
    );
    assert_eq!(notes.visible(Sales).await?[0].text.as_deref(), Some("EUR"));
    assert_eq!(notes.history(alex, "currency").await?.len(), 1);
    notes
        .apply(
            &origin(Chad, 5),
            "e",
            "currency",
            2,
            &Action::Unshare { recipient: Sales },
        )
        .await?;
    notes
        .apply(&origin(alex, 6), "d", "currency", 1, &share)
        .await?;
    drop(notes);
    let notes = Notebook::open(db.connect()?).await?;
    assert_eq!(notes.capture(alex).await?, consent);
    assert_eq!(notes.capture(Sales).await?, Capture::default());
    assert_eq!(notes.visible(Sales).await?[0].text.as_deref(), Some("GBP"));
    assert_eq!(notes.visible(Chad).await?[0].text.as_deref(), Some("EUR"));
    Ok(())
}

#[tokio::test]
async fn withdrawal_cuts_only_the_affected_agents_off_from_prior_model_history() -> Result<()> {
    use meeseeks::ledger::Ledger;
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let alex = Agent::generate();
    notes
        .apply(&origin(Chad, 1), "fact", "tint", 0, &save("Ocean blue"))
        .await?;
    notes
        .apply(
            &origin(Chad, 2),
            "send",
            "tint",
            1,
            &Action::Share { recipient: Sales },
        )
        .await?;
    for agent in [Chad, Sales, alex] {
        let job = ledger
            .accept_for(agent, agent.id(), "What tint?", None)
            .await?;
        ledger.claim_for(agent).await?;
        ledger
            .finish(
                job.id,
                "complete",
                if agent == alex {
                    "No idea."
                } else {
                    "Ocean blue."
                },
            )
            .await?;
    }
    let visible = ledger.search_history(Sales, 4, "ocean", 3).await?;
    assert_eq!(visible.len(), 1);
    notes
        .apply(
            &origin(Chad, 3),
            "revoke",
            "tint",
            2,
            &Action::Unshare { recipient: Sales },
        )
        .await?;
    assert_eq!(ledger.history_floor(Sales).await?, 2);
    assert_eq!(ledger.history_floor(Chad).await?, 0);
    assert!(ledger.history_job(Sales, 4, 2).await?.is_empty());
    notes
        .apply(&origin(Chad, 4), "remove", "tint", 3, &Action::Forget {})
        .await?;
    assert_eq!(ledger.history_floor(Chad).await?, 1);
    assert!(ledger.search_history(Chad, 5, "ocean", 3).await?.is_empty());
    assert_eq!(ledger.history_floor(alex).await?, 0);
    assert_eq!(ledger.get(2).await?.unwrap().output, "Ocean blue.");
    let job = ledger
        .accept_for(Sales, "other", "Which city?", None)
        .await?;
    ledger.claim_for(Sales).await?;
    ledger.finish(job.id, "complete", "London.").await?;
    notes
        .apply(
            &origin(Chad, 3),
            "revoke",
            "tint",
            2,
            &Action::Unshare { recipient: Sales },
        )
        .await?;
    assert_eq!(
        ledger
            .search_history(Sales, job.id + 1, "London", 2)
            .await?
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn corrections_read_only_the_current_source_or_its_own_retry() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    notes
        .apply(&origin(Chad, 1), "save", "price", 0, &save("First"))
        .await?;
    let initial = notes.correction_source(Chad, "price", 1, 2).await?.unwrap();
    assert_eq!(initial.job, Some(1));
    assert!(
        notes
            .correction_source(Sales, "price", 1, 2)
            .await?
            .is_none()
    );
    assert!(
        notes
            .correction_source(Chad, "price", 0, 2)
            .await?
            .is_none()
    );
    notes
        .apply(&origin(Chad, 2), "correct", "price", 1, &correct("Second"))
        .await?;
    assert_eq!(
        notes.correction_source(Chad, "price", 1, 2).await?,
        Some(initial)
    );
    assert!(
        notes
            .correction_source(Chad, "price", 1, 3)
            .await?
            .is_none()
    );
    notes
        .apply(&origin(Chad, 3), "retire", "price", 2, &Action::Forget {})
        .await?;
    assert!(
        notes
            .correction_source(Chad, "price", 1, 2)
            .await?
            .is_none()
    );
    assert!(
        notes
            .correction_source(Chad, "price", 2, 3)
            .await?
            .is_none()
    );
    assert!(
        notes
            .correction_source(Chad, "price", 3, 4)
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn a_requested_chat_correction_preserves_another_customers_shared_rule() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let original = "We now quote in euros for Acme.";
    notes.set("chad", "currency", 0, Some(original)).await?;
    notes
        .apply(
            &origin(Chad, 1),
            "share",
            "currency",
            1,
            &Action::Share { recipient: Sales },
        )
        .await?;
    let history = notes.history(Chad, "currency").await?;
    let shared = notes.visible(Sales).await?;
    assert_eq!(shared.len(), 1);
    let source = origin(Chad, 2);
    let other = "We now quote in pounds for Beta.";
    assert!(
        notes
            .apply(&source, "edit", "currency", 2, &correct(other))
            .await
            .is_err()
    );
    assert_eq!(notes.history(Chad, "currency").await?, history);
    assert_eq!(notes.visible(Sales).await?, shared);

    let update = correct("We now quote in pounds for Acme.");
    let receipt = notes.apply(&source, "edit", "currency", 2, &update).await?;
    assert_eq!(receipt.revision, 3);
    assert!(notes.visible(Sales).await?.is_empty());
    let owner = Origin {
        job: None,
        excerpt: None,
        ..origin(Chad, 3)
    };
    notes
        .apply(&owner, "owner", "currency", 3, &correct(other))
        .await?;
    assert_eq!(
        notes.apply(&source, "edit", "currency", 2, &update).await?,
        receipt
    );
    assert_eq!(
        notes
            .get("chad", "currency")
            .await?
            .unwrap()
            .text
            .as_deref(),
        Some(other)
    );
    Ok(())
}

#[tokio::test]
async fn automatic_edits_cannot_switch_or_drop_a_customer() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let grant = notes.set_capture(Chad, 0, true).await?;
    let automatic = |id, text: &str| Origin {
        reason: Reason::BusinessRule,
        capture_revision: Some(grant.revision),
        excerpt: Some(text.to_owned()),
        ..origin(Chad, id)
    };
    let original = "We now quote in euros for Acme.";
    notes
        .apply(&automatic(1, original), "first", "acme", 0, &save(original))
        .await?;
    for (id, text) in [
        (2, "We now quote in euros for Beta."),
        (3, "We now quote in pounds."),
        (4, "We now quote in pounds for Acme North."),
        (5, "We now invoice in pounds for Acme."),
    ] {
        assert!(
            notes
                .apply(
                    &automatic(id, text),
                    &format!("edit-{id}"),
                    "acme",
                    1,
                    &correct(text)
                )
                .await
                .is_err(),
            "{text}"
        );
        assert_eq!(
            notes.get("chad", "acme").await?.unwrap().text.as_deref(),
            Some(original)
        );
    }
    let updated = "Actually, we now quote in pounds for Acme.";
    notes
        .apply(&automatic(6, updated), "last", "acme", 1, &correct(updated))
        .await?;
    let saved = notes.get("chad", "acme").await?.unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.text.as_deref(), Some(updated));
    Ok(())
}

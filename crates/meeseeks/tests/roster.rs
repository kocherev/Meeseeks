use anyhow::Result;
use meeseeks::{
    ledger::{Ledger, ReminderPoll},
    roster::{ProfileSeed, Registry, Starter},
    skills::{self, Actor, InitialSkill, Library},
};
use meeseeks_device::{
    Agent, AgentId,
    roster::{Action, MAX_PROFILES, MAX_SOUL_BYTES},
};
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

async fn registry(db: &Database) -> Result<Registry> {
    Registry::open(db.connect()?, ProfileSeed::New, "Stay curious.").await
}

fn create(name: &str) -> Action {
    Action::Create {
        name: name.into(),
        role: "Supplier research".into(),
        soul: "Compare quotes. Never contact vendors.".into(),
    }
}

#[tokio::test]
async fn seed_once_preserves_custom_instructions_and_legacy_identities() -> Result<()> {
    let db = database().await?;
    let mut fresh = registry(&db).await?;
    let one = fresh.snapshot().await?;
    assert_eq!(one.revision, 1);
    assert_eq!(one.main, AgentId::Chad);
    assert_eq!(one.agents.len(), 1);
    assert_eq!(fresh.soul(AgentId::Chad, None).await?.text, "Stay curious.");
    assert!(fresh.soul(AgentId::Sales, None).await.is_err());
    fresh
        .apply(
            "edit",
            1,
            &Action::SetSoul {
                id: AgentId::Chad,
                soul: "Keep it short".into(),
            },
        )
        .await?;
    drop(fresh);
    let reopened = Registry::open(db.connect()?, ProfileSeed::Legacy, "different").await?;
    assert_eq!(reopened.snapshot().await?.agents.len(), 1);
    assert_eq!(
        reopened.soul(AgentId::Chad, None).await?.text,
        "Keep it short"
    );

    let older = database().await?;
    let original = "A customized profile.\nUse local time.\n";
    let legacy = Registry::open(older.connect()?, ProfileSeed::Legacy, original).await?;
    let two = legacy.snapshot().await?;
    assert_eq!(
        two.agents.iter().map(|a| a.id).collect::<Vec<_>>(),
        [AgentId::Chad, AgentId::Sales]
    );
    assert_eq!(legacy.soul(AgentId::Chad, None).await?.text, original);
    assert_eq!(
        legacy.soul(AgentId::Sales, None).await?.text,
        include_str!("../sales.md")
    );
    Ok(())
}

#[tokio::test]
async fn lost_receipt_replays_only_the_same_change_after_a_rename_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("core.db");
    let receipt = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let mut roster = registry(&db).await?;
        let receipt = roster.apply("q", 1, &create("Scout")).await?;
        assert_eq!(receipt.revision, 2);
        assert!(matches!(receipt.agent, AgentId::Custom(_)));
        let edit = Action::Edit {
            id: receipt.agent,
            name: Some("Atlas".into()),
            role: Some("Research".into()),
        };
        roster.apply("edit", 2, &edit).await?;
        roster
            .apply("switch", 3, &Action::SetMain { id: receipt.agent })
            .await?;
        receipt
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut roster = registry(&db).await?;
    assert_eq!(roster.apply("q", 1, &create("Scout")).await?, receipt);
    assert!(roster.apply("q", 1, &create("Other")).await.is_err());
    assert!(roster.apply("q", 4, &create("Scout")).await.is_err());
    let current = roster.snapshot().await?;
    assert_eq!(current.main, receipt.agent);
    assert_eq!(current.revision, 4);
    assert_eq!(current.agents.len(), 2);
    let profile = current.agents.last().unwrap();
    assert_eq!(profile.id, receipt.agent);
    assert_eq!(profile.name, "Atlas");
    assert_eq!(profile.role, "Research");
    assert_eq!(
        roster.soul(receipt.agent, None).await?.text,
        "Compare quotes. Never contact vendors."
    );
    assert_eq!(
        roster.soul(AgentId::Chad, None).await?.text,
        "Stay curious."
    );
    Ok(())
}

#[tokio::test]
async fn one_revision_serializes_two_devices_and_preserves_soul_history() -> Result<()> {
    let db = database().await?;
    let mut first = registry(&db).await?;
    let mut second = registry(&db).await?;
    let id = AgentId::Chad;
    let a = Action::SetSoul {
        id,
        soul: "Prefer facts.".into(),
    };
    let b = Action::SetSoul {
        id,
        soul: "Prefer explanations.".into(),
    };
    let (left, right) = tokio::join!(first.apply("a", 1, &a), second.apply("b", 1, &b));
    assert_ne!(left.is_ok(), right.is_ok());
    let winner = if left.is_ok() {
        "Prefer facts."
    } else {
        "Prefer explanations."
    };
    assert_eq!(first.soul(id, None).await?.text, winner);
    assert!(second.apply("late", 1, &a).await.is_err());
    assert!(
        first
            .apply("undo", 2, &Action::UndoSoul { id, revision: 3 })
            .await
            .is_err()
    );
    first
        .apply("undo", 2, &Action::UndoSoul { id, revision: 1 })
        .await?;
    let restored = second.soul(id, None).await?;
    assert_eq!(restored.text, "Stay curious.");
    assert_eq!(restored.revision, 3);
    assert_eq!(second.soul(id, Some(2)).await?.text, winner);
    assert_eq!(second.snapshot().await?.agents[0].soul_revision, 3);
    Ok(())
}

#[tokio::test]
async fn archiving_pauses_only_its_own_routines_and_refuses_unfinished_work() -> Result<()> {
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let mut roster = Registry::open(db.connect()?, ProfileSeed::Legacy, "My instructions").await?;
    for agent in Agent::ALL {
        ledger
            .accept_reminder(agent, agent.id(), "/remind in 10m Test", None, 1000)
            .await?;
    }
    assert_eq!(ledger.reminder_counts().await?, (2, 0));
    let id = AgentId::Sales;
    let archive = Action::Archive { id };
    assert!(
        roster
            .apply("main", 1, &Action::Archive { id: AgentId::Chad })
            .await
            .is_err()
    );
    let job = ledger
        .accept_for(Agent::Sales, "review", "Some work", None)
        .await?;
    assert!(roster.apply("busy", 1, &archive).await.is_err());
    ledger.claim_for(Agent::Sales).await?;
    assert!(roster.apply("busy", 1, &archive).await.is_err());
    ledger.finish(job.id, "complete", "Done.").await?;

    // A lost receipt write must also roll back the pause.
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_receipt BEFORE INSERT ON roster_receipts
         BEGIN SELECT RAISE(ABORT, 'synthetic fault'); END;",
        )
        .await?;
    let failure = roster.apply("archive", 1, &archive).await.unwrap_err();
    assert!(failure.to_string().contains("synthetic fault"), "{failure}");
    assert_eq!(ledger.reminder_counts().await?, (2, 0));
    assert_eq!(roster.snapshot().await?.revision, 1);
    fault.execute("DROP TRIGGER reject_receipt", ()).await?;
    roster.apply("archive", 1, &archive).await?;
    assert!(roster.snapshot().await?.agents[1].archived);
    assert_eq!(ledger.reminder_counts().await?, (1, 1));
    assert!(
        roster
            .apply("switch", 2, &Action::SetMain { id })
            .await
            .is_err()
    );
    assert!(
        roster
            .apply(
                "edit",
                2,
                &Action::SetSoul {
                    id,
                    soul: "New".into()
                }
            )
            .await
            .is_err()
    );
    roster.apply("restore", 2, &Action::Restore { id }).await?;
    assert_eq!(ledger.reminder_counts().await?, (1, 1));
    assert!(!roster.snapshot().await?.agents[1].archived);
    assert_eq!(
        ledger.poll_reminders(601_000).await?,
        ReminderPoll::Delivered
    );
    assert_eq!(ledger.recent(1).await?[0].agent, Agent::Chad);
    assert_eq!(
        ledger.poll_reminders(601_000).await?,
        ReminderPoll::WaitUntil(None)
    );
    Ok(())
}

#[tokio::test]
async fn archived_custom_agents_keep_their_name_id_and_private_history() -> Result<()> {
    let db = database().await?;
    Ledger::open(db.connect()?).await?;
    let mut roster = registry(&db).await?;
    let id = roster.apply("new", 1, &create("Scout")).await?.agent;
    let original = roster.soul(id, None).await?;
    let edit = Action::SetSoul {
        id,
        soul: "Include tax in every estimate.".into(),
    };
    roster.apply("edit", 2, &edit).await?;
    let latest = roster.soul(id, None).await?;
    let archive = Action::Archive { id };
    let receipt = roster.apply("archive", 3, &archive).await?;
    for invalid in [
        create("scout"),
        Action::Edit {
            id,
            name: Some("Other".into()),
            role: None,
        },
        Action::UndoSoul { id, revision: 1 },
    ] {
        assert!(roster.apply("blocked", 4, &invalid).await.is_err());
    }
    assert_eq!(roster.soul(id, Some(1)).await?, original);
    assert_eq!(roster.soul(id, None).await?, latest);
    roster.apply("restore", 4, &Action::Restore { id }).await?;
    assert_eq!(roster.apply("archive", 3, &archive).await?, receipt);
    let current = roster.snapshot().await?;
    let profile = current.profile(id).unwrap();
    assert_eq!(profile.name, "Scout");
    assert!(!profile.archived);
    assert_eq!(profile.soul_revision, 2);
    assert_eq!(roster.soul(id, None).await?, latest);
    Ok(())
}

#[tokio::test]
async fn malformed_labels_and_oversized_profiles_do_not_consume_a_revision() -> Result<()> {
    let db = database().await?;
    let mut roster = registry(&db).await?;
    let id = AgentId::Chad;
    for action in [
        create("CHAD"),
        create(" "),
        create("Bad\nName"),
        create(&"X".repeat(33)),
        Action::Edit {
            id,
            name: None,
            role: None,
        },
        Action::Edit {
            id,
            name: None,
            role: Some("x".repeat(65)),
        },
        Action::Edit {
            id,
            name: None,
            role: Some("\t".into()),
        },
        Action::SetSoul {
            id,
            soul: "   ".into(),
        },
        Action::SetSoul {
            id,
            soul: "x".repeat(MAX_SOUL_BYTES + 1),
        },
        Action::SetMain {
            id: AgentId::generate(),
        },
    ] {
        assert!(roster.apply("op", 1, &action).await.is_err(), "{action:?}");
    }
    assert!(roster.apply("", 1, &create("Scout")).await.is_err());
    assert!(
        roster
            .apply(&"a".repeat(129), 1, &create("Scout"))
            .await
            .is_err()
    );
    roster
        .apply(
            "valid",
            1,
            &Action::SetSoul {
                id,
                soul: "a".repeat(MAX_SOUL_BYTES),
            },
        )
        .await?;
    for n in 1..MAX_PROFILES {
        let name = format!("Scout {n}");
        roster
            .apply(&format!("req-{n}"), n as i64 + 1, &create(&name))
            .await?;
    }
    let full = roster.snapshot().await?;
    assert_eq!(full.agents.len(), MAX_PROFILES);
    assert!(
        roster
            .apply("one-more", full.revision, &create("Extra"))
            .await
            .is_err()
    );
    assert_eq!(roster.snapshot().await?, full);
    Ok(())
}

#[tokio::test]
async fn oversized_import_fails_before_seeding_and_never_overwrites_a_saved_soul() -> Result<()> {
    let db = database().await?;
    let max = "🐥".repeat(meeseeks_device::REQUEST_LIMIT / 4);
    let oversized = format!("{max}!");
    let error = Registry::open(db.connect()?, ProfileSeed::Legacy, &oversized)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("instructions.md"));
    let mut old = Registry::open(db.connect()?, ProfileSeed::Legacy, &max).await?;
    let id = AgentId::Chad;
    assert_eq!(old.soul(id, None).await?.text, max);
    let edited = "🐥".repeat(MAX_SOUL_BYTES / 4);
    assert!(
        old.apply(
            "edit",
            1,
            &Action::SetSoul {
                id,
                soul: format!("{edited}!")
            }
        )
        .await
        .is_err()
    );
    old.apply(
        "edit",
        1,
        &Action::SetSoul {
            id,
            soul: edited.clone(),
        },
    )
    .await?;
    drop(old);
    let mut reopened = Registry::open(db.connect()?, ProfileSeed::Legacy, &oversized).await?;
    assert_eq!(reopened.soul(id, None).await?.text, edited);
    reopened
        .apply("undo", 2, &Action::UndoSoul { id, revision: 1 })
        .await?;
    assert_eq!(reopened.soul(id, None).await?.text, max);
    Ok(())
}

#[tokio::test]
async fn a_workspace_failure_cannot_publish_an_agent_or_consume_a_receipt() -> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut registry = Registry::open(db.connect()?, ProfileSeed::New, "Brief").await?;
    let action = meeseeks_device::roster::Action::Create {
        name: "Alex".into(),
        role: "Sourcing".into(),
        soul: "Compare quotes.".into(),
    };
    let before = registry.snapshot().await?;
    assert!(
        registry
            .apply_prepared("alex", 1, &action, |_| anyhow::bail!("Disk full"))
            .await
            .is_err()
    );
    assert_eq!(registry.snapshot().await?, before);
    let receipt = registry.apply("alex", 1, &action).await?;
    registry
        .apply(
            "main",
            2,
            &meeseeks_device::roster::Action::SetMain { id: receipt.agent },
        )
        .await?;
    let (replay, current) = registry
        .apply_prepared("alex", 1, &action, |_| {
            panic!("A retry must not provision twice.")
        })
        .await?;
    assert_eq!(receipt, replay);
    assert_eq!(current, registry.snapshot().await?);
    assert_eq!(current.main, receipt.agent);
    Ok(())
}

#[tokio::test]
async fn proposing_a_self_edit_does_not_change_the_current_soul_or_authorize_a_second_action()
-> Result<()> {
    let db = turso::Builder::new_local(":memory:").build().await?;
    let mut registry = Registry::open(db.connect()?, ProfileSeed::New, "Current").await?;
    let chad = meeseeks_device::AgentId::Chad;
    let action = meeseeks_device::roster::Action::SetSoul {
        id: chad,
        soul: "Proposed".into(),
    };
    let preview = registry.propose_soul(5, 1, &action, 10).await?;
    assert_eq!(preview.text, "Proposed");
    assert_eq!(preview, registry.propose_soul(5, 1, &action, 15).await?);
    assert_eq!(registry.soul(chad, None).await?.text, "Current");
    assert!(registry.apply("chat.5", 1, &action).await.is_err());
    assert!(registry.proposed(5, chad, 9).await.is_err());
    assert!(registry.proposed(5, chad, 86411).await.is_err());
    assert!(
        registry
            .proposed(5, meeseeks_device::AgentId::Sales, 20)
            .await
            .is_err()
    );
    let (rev, action) = registry.proposed(5, chad, 20).await?;
    registry.apply("chat.6", rev, &action).await?;
    assert!(registry.apply("chat.7", rev, &action).await.is_err());
    assert_eq!(registry.soul(chad, None).await?.text, "Proposed");
    Ok(())
}

fn starter() -> InitialSkill {
    InitialSkill {
        expected_revision: 0,
        id: "quote-comparison".into(),
        version: "1.0.0".into(),
        group: "Pricing".into(),
    }
}

#[tokio::test]
async fn starter_survives_restart_and_lost_reply_without_reassigning_a_removed_skill() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("core.db");
    let quote = starter();
    let grant = Starter {
        main: Agent::Chad,
        skill: &quote,
        replay_only: false,
    };
    let action = create("Alex");
    let saved = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let mut roster = registry(&db).await?;
        let mut library = Library::open(db.connect()?).await?;
        let (created, current, skill) = roster
            .apply_with_starter("chat.4", 1, &action, Some(grant), |_| Ok(()))
            .await?;
        assert_eq!(current.revision, 2);
        let receipt = skill.unwrap();
        assert_eq!(receipt.actor, Some(Agent::Chad));
        assert_eq!(receipt.agent, Some(created.agent));
        assert_eq!(receipt.action, "add");
        assert_eq!(receipt.revision, 1);
        assert_eq!(receipt.enabled, Some(true));
        let saved = library
            .read(created.agent, &quote.id, &quote.version, &[])
            .await?;
        assert_eq!(saved.entry.group, "Pricing");
        assert!(library.list(Agent::Chad, &[]).await?.is_empty());
        assert_eq!(
            library.audit(Actor::Owner, 10).await?,
            std::slice::from_ref(&receipt)
        );
        library
            .apply(
                Actor::Owner,
                "remove",
                1,
                &skills::Action::Remove {
                    agent: created.agent,
                    id: quote.id.clone(),
                },
            )
            .await?;
        (created, current, Some(receipt))
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut roster = registry(&db).await?;
    let library = Library::open(db.connect()?).await?;
    let replay = Starter {
        replay_only: true,
        ..grant
    };
    let restored = roster
        .apply_with_starter("chat.4", 1, &action, Some(replay), |_| {
            panic!("recreated workspace")
        })
        .await?;
    assert_eq!(restored, saved);
    for changed in [
        InitialSkill {
            group: "Other".into(),
            ..starter()
        },
        InitialSkill {
            expected_revision: 2,
            ..starter()
        },
        InitialSkill {
            id: "table-check".into(),
            ..starter()
        },
    ] {
        let altered = Starter {
            skill: &changed,
            ..grant
        };
        assert!(
            roster
                .apply_with_starter("chat.4", 1, &action, Some(altered), |_| Ok(()))
                .await
                .is_err()
        );
    }
    assert!(roster.apply("chat.4", 1, &action).await.is_err());
    db.connect()?
        .execute(
            "UPDATE skill_changes SET request='missing' WHERE revision=1",
            (),
        )
        .await?;
    assert!(
        roster
            .apply_with_starter("chat.4", 1, &action, Some(replay), |_| Ok(()))
            .await
            .is_err()
    );
    assert!(library.list(saved.0.agent, &[]).await?.is_empty());
    assert_eq!(library.revision().await?, 2);
    assert_eq!(roster.snapshot().await?, saved.1);
    Ok(())
}

#[tokio::test]
async fn starter_failure_rolls_back_both_stores_and_receipts() -> Result<()> {
    let db = database().await?;
    let mut roster = registry(&db).await?;
    let library = Library::open(db.connect()?).await?;
    let initial = roster.snapshot().await?;
    let empty = library.snapshot(Actor::Owner).await?;
    let action = create("Alex");
    let quote = starter();
    let grant = Starter {
        main: Agent::Chad,
        skill: &quote,
        replay_only: false,
    };
    let stale = InitialSkill {
        expected_revision: 1,
        ..starter()
    };
    let unknown = InitialSkill {
        id: "shipping".into(),
        ..starter()
    };
    let invalid = InitialSkill {
        group: "x".repeat(49),
        ..starter()
    };
    for denied in [
        Starter {
            main: Agent::Sales,
            ..grant
        },
        Starter {
            replay_only: true,
            ..grant
        },
        Starter {
            skill: &stale,
            ..grant
        },
        Starter {
            skill: &unknown,
            ..grant
        },
        Starter {
            skill: &invalid,
            ..grant
        },
    ] {
        assert!(
            roster
                .apply_with_starter("chat.8", 1, &action, Some(denied), |_| panic!(
                    "unexpected workspace"
                ))
                .await
                .is_err()
        );
    }
    assert!(
        roster
            .apply_with_starter(
                "chat.8",
                1,
                &Action::SetMain { id: Agent::Chad },
                Some(grant),
                |_| Ok(())
            )
            .await
            .is_err()
    );
    let fail = roster
        .apply_with_starter("chat.8", 1, &action, Some(grant), |_| {
            anyhow::bail!("Disk full")
        })
        .await;
    assert_eq!(fail.unwrap_err().to_string(), "Disk full");
    assert_eq!(roster.snapshot().await?, initial);
    assert_eq!(library.snapshot(Actor::Owner).await?, empty);
    assert!(library.audit(Actor::Owner, 10).await?.is_empty());
    roster
        .apply_with_starter("chat.8", 1, &action, Some(grant), |_| Ok(()))
        .await?;
    db.connect()?
        .execute("UPDATE skill_editions SET content='corrupt'", ())
        .await?;
    let attempt = Starter {
        skill: &stale,
        ..grant
    };
    assert!(
        roster
            .apply_with_starter("chat.9", 2, &create("Sam"), Some(attempt), |_| panic!(
                "unexpected workspace"
            ))
            .await
            .is_err()
    );
    assert_eq!(roster.snapshot().await?.agents.len(), 2);
    assert_eq!(library.snapshot(Actor::Owner).await?.assignments.len(), 1);
    assert_eq!(library.revision().await?, 1);
    Ok(())
}

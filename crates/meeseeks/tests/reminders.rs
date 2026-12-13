use anyhow::Result;
use jiff::Timestamp;
use meeseeks::ledger::{
    ChatTools, Ledger,
    ReminderPoll::{Delivered, WaitUntil},
};
use meeseeks_device::{
    Agent::{Chad, Sales},
    reminder,
};
use turso::Builder;

fn at(value: &str) -> i64 {
    value.parse::<Timestamp>().unwrap().as_millisecond()
}

#[tokio::test]
async fn offline_retries_keep_the_deadline_and_cannot_change_agents() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let body = "/remind in 10m Check the kettle";
    let first = ledger
        .accept_reminder(Chad, "coffee", body, None, 1_000)
        .await?;
    let second = ledger
        .accept_reminder(Chad, "coffee", body, None, 119_000)
        .await?;
    assert_eq!((first.id, first.output), (second.id, second.output));
    assert!(
        ledger
            .accept_reminder(Sales, "coffee", body, None, 119_000)
            .await
            .is_err()
    );
    assert!(
        ledger
            .accept_reminder(Chad, "coffee", "/remind list", None, 119_000)
            .await
            .is_err()
    );
    for action in ["pause", "cancel", "resume"] {
        let cmd = format!("/remind {action} 1");
        let refused = ledger
            .accept_reminder(Sales, action, &cmd, None, 5_000)
            .await?;
        assert_eq!(refused.output, reminder::MISSING);
    }
    let list = ledger
        .accept_reminder(Sales, "all", "/remind list", None, 6_000)
        .await?;
    assert!(!list.output.contains("kettle"));
    assert_eq!(
        ledger.poll_reminders(600_999).await?,
        WaitUntil(Some(601_000))
    );
    assert_eq!(ledger.poll_reminders(601_000).await?, Delivered);
    let delivered = ledger.recent(1).await?.pop().unwrap();
    assert_eq!(delivered.output, "Reminder · Check the kettle");
    assert_eq!(delivered.agent, Chad);
    assert!(
        ledger
            .accept(&delivered.request, &delivered.prompt)
            .await
            .is_err()
    );
    assert_eq!(
        ledger
            .accept_reminder(Chad, "coffee", body, None, 900_000)
            .await?
            .id,
        first.id
    );
    assert_eq!(ledger.poll_reminders(1_600_000).await?, WaitUntil(None));
    assert!(ledger.claim_for(Chad).await?.is_none());
    assert!(ledger.claim_for(Sales).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_lost_event_cannot_consume_a_due_occurrence() -> Result<()> {
    let home = tempfile::tempdir()?;
    let db = Builder::new_local(home.path().join("core.db").to_str().unwrap())
        .build()
        .await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let prompt = "/remind weekdays 09:00 America/New_York Morning check";
    let start = at("2026-03-05T10:00Z");
    let late = at("2026-03-10T15:00Z");
    let next = at("2026-03-11T13:00Z");
    ledger
        .accept_reminder(Sales, "weekly", prompt, None, start)
        .await?;
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_event BEFORE INSERT ON events BEGIN
            SELECT RAISE(ABORT,'simulated disk failure'); END;",
        )
        .await?;
    assert!(ledger.poll_reminders(late).await.is_err());
    drop(ledger);
    fault.execute("DROP TRIGGER reject_event", ()).await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert_eq!(ledger.poll_reminders(late).await?, Delivered);
    assert_eq!(ledger.poll_reminders(late).await?, WaitUntil(Some(next)));
    assert_eq!(ledger.recent(10).await?.len(), 2);
    let output = ledger
        .accept_reminder(Sales, "pause", "/remind pause 1", None, late)
        .await?;
    assert_eq!(output.status, "complete");
    assert_eq!(ledger.poll_reminders(next).await?, WaitUntil(None));
    let resumed = ledger
        .accept_reminder(Sales, "resume", "/remind resume 1", None, next)
        .await?;
    assert_eq!(resumed.status, "complete");
    assert_eq!(
        ledger.poll_reminders(next).await?,
        WaitUntil(Some(at("2026-03-12T13:00Z")))
    );
    let cancel = ledger
        .accept_reminder(Sales, "cancel", "/remind cancel 1", None, next)
        .await?;
    assert_eq!(cancel.status, "complete");
    assert_eq!(
        ledger.poll_reminders(next + 7 * 86_400_000).await?,
        WaitUntil(None)
    );
    Ok(())
}

#[tokio::test]
async fn resuming_after_a_clock_rollback_cannot_repeat_a_saved_delivery() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let morning = at("2026-12-10T09:00Z");
    ledger
        .accept_reminder(
            Chad,
            "start",
            "/remind daily 09:00 UTC Tea",
            None,
            morning - 60_000,
        )
        .await?;
    assert_eq!(ledger.poll_reminders(morning).await?, Delivered);
    for action in ["pause", "resume"] {
        let prompt = format!("/remind {action} 1");
        let job = ledger
            .accept_reminder(Chad, action, &prompt, None, morning - 30_000)
            .await?;
        assert_eq!(job.status, "complete");
    }
    assert_eq!(
        ledger.poll_reminders(morning).await?,
        WaitUntil(Some(morning + 86_400_000))
    );
    Ok(())
}

#[tokio::test]
async fn paused_reminders_take_a_slot_only_in_their_own_chat() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let schedule = "/remind in 1m Review notes";
    for i in 0..32 {
        let request = format!("set-{i}");
        let receipt = ledger
            .accept_reminder(Chad, &request, schedule, None, 0)
            .await?;
        assert_eq!(receipt.status, "complete");
    }
    ledger
        .accept_reminder(Chad, "hold", "/remind pause 1", None, 1)
        .await?;
    let extra = ledger
        .accept_reminder(Chad, "extra", schedule, None, 2)
        .await?;
    assert_eq!(extra.output, reminder::LIMIT);
    let other = ledger
        .accept_reminder(Sales, "sales", schedule, None, 2)
        .await?;
    assert_eq!(other.status, "complete");
    let expired = ledger
        .accept_reminder(Chad, "again", "/remind resume 1", None, 60_000)
        .await?;
    assert_eq!(expired.output, reminder::PAST);
    let list = ledger
        .accept_reminder(Chad, "list", "/remind list", None, 60_001)
        .await?;
    assert_eq!(list.output.matches("Review notes").count(), 32);
    assert!(list.output.contains("1 · Paused"));
    ledger
        .accept_reminder(Chad, "cancel", "/remind cancel 1", None, 60_002)
        .await?;
    let replacement = ledger
        .accept_reminder(Chad, "replacement", schedule, None, 60_003)
        .await?;
    assert_eq!(replacement.status, "complete");
    Ok(())
}

#[tokio::test]
async fn legacy_and_invalid_commands_do_not_become_timers_or_model_turns() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let cmd = "/remind daily 12:00 UTC Lunch";
    let old = ledger.accept("old", cmd).await?;
    assert_eq!(old.output, reminder::LEGACY);
    let retry = ledger.accept_reminder(Chad, "old", cmd, None, 1000).await?;
    assert_eq!(retry.output, reminder::LEGACY);
    for command in [
        "/remind in 0m Bad",
        "/remind daily 99:99 UTC Nope",
        "/remind in 1s Hello\nFile",
    ] {
        let job = ledger
            .accept_reminder(Chad, command, command, None, 1000)
            .await?;
        assert_eq!(job.output, reminder::INVALID);
    }
    assert_eq!(ledger.poll_reminders(1000).await?, WaitUntil(None));
    assert!(ledger.claim().await?.is_none());
    Ok(())
}

#[tokio::test]
async fn only_the_original_live_message_can_change_a_schedule() -> Result<()> {
    use meeseeks::ledger::{ReminderAction::*, ReminderReply::*};
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let ask = "Remind me in ten minutes to stretch.";
    let create = Create {
        when: "in 10m".into(),
        message: "Stretch".into(),
    };
    ledger.accept("legacy", ask).await?;
    let old = ledger
        .accept_chat(Chad, "legacy", ask, Some("phone"), ChatTools::Reminders)
        .await?;
    ledger.claim().await?;
    assert!(ledger.reminder_origin(old.id).await.is_err());
    assert!(ledger.apply_reminder(old.id, &create, 1000).await.is_err());
    ledger.recover().await?;
    assert_eq!(ledger.get(old.id).await?.unwrap().status, "attention");

    let job = ledger
        .accept_chat(Chad, "new", ask, Some("phone"), ChatTools::Reminders)
        .await?;
    let id = job.id;
    ledger
        .accept_chat(Chad, "new", ask, None, ChatTools::Reminders)
        .await?;
    assert!(ledger.apply_reminder(id, &create, 1000).await.is_err());
    ledger.claim().await?;
    assert_eq!(
        ledger.reminder_origin(id).await?.0.as_deref(),
        Some("phone")
    );
    let Confirm(receipt) = ledger.apply_reminder(id, &create, 1000).await? else {
        panic!()
    };
    assert_eq!(
        ledger.apply_reminder(id, &create, 100_000).await?,
        Confirm(receipt.clone())
    );
    assert!(matches!(
        ledger.apply_reminder(id, &Cancel { id }, 1000).await?,
        Reject(_)
    ));
    assert_eq!(
        ledger.poll_reminders(2_000).await?,
        WaitUntil(Some(601_000))
    );

    // Lose the model response after COMMIT. The saved action still has a receipt.
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.recover().await?;
    let restored = ledger.get(id).await?.unwrap();
    assert_eq!(restored.status, "complete");
    assert_eq!(restored.output, receipt);
    assert!(ledger.apply_reminder(id, &create, 1000).await.is_err());
    assert_eq!(ledger.poll_reminders(601_000).await?, Delivered);
    assert_eq!(ledger.poll_reminders(601_000).await?, WaitUntil(None));
    Ok(())
}

#[tokio::test]
async fn a_lost_receipt_never_leaves_an_unreported_schedule() -> Result<()> {
    use meeseeks::ledger::{ReminderAction::*, ReminderReply::*};
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let job = ledger
        .accept_chat(
            Chad,
            "save",
            "Remind me in ten minutes",
            None,
            ChatTools::Reminders,
        )
        .await?;
    let id = job.id;
    ledger.claim().await?;
    let create = Create {
        when: "in 10m".into(),
        message: "Check the kettle".into(),
    };
    let conn = db.connect()?;
    conn.execute_batch(
        "CREATE TRIGGER unavailable BEFORE UPDATE ON reminder_actions
        BEGIN SELECT RAISE(ABORT, 'storage unavailable'); END;",
    )
    .await?;
    assert!(ledger.apply_reminder(id, &create, 1).await.is_err());
    assert_eq!(ledger.reminder_counts().await?, (0, 0));
    conn.execute_batch("DROP TRIGGER unavailable;").await?;
    let Confirm(receipt) = ledger.apply_reminder(id, &create, 1).await? else {
        panic!()
    };
    ledger.finish(id, "failed", "Interrupted").await?;
    let saved = ledger.get(id).await?.unwrap();
    assert_eq!(saved.status, "complete");
    assert_eq!(saved.output, receipt);
    Ok(())
}

#[tokio::test]
async fn edits_respect_chat_ownership_and_cannot_resurrect_a_cancelled_timer() -> Result<()> {
    use meeseeks::ledger::{ReminderAction::*, ReminderReply::*};
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let id = ledger
        .accept_reminder(Sales, "initial", "/remind in 10m Stretch", None, 1)
        .await?
        .id;
    let job = ledger
        .accept_chat(
            Chad,
            "foreign",
            "Move that to Friday",
            None,
            ChatTools::Reminders,
        )
        .await?
        .id;
    ledger.claim().await?;
    assert_eq!(
        ledger.apply_reminder(job, &List {}, 10).await?,
        Confirm("No reminders in this chat.".into())
    );
    assert_eq!(
        ledger.apply_reminder(job, &Cancel { id }, 10).await?,
        Reject(reminder::MISSING)
    );
    let change = || Update {
        id,
        when: Some("in 1m".into()),
        message: Some("Stand up".into()),
        only_if: None,
    };
    for (request, action, counts) in [
        ("pause", Pause { id }, (0, 1)),
        ("edit", change(), (0, 1)),
        ("resume", Resume { id }, (1, 0)),
    ] {
        let edit = ledger
            .accept_chat(Sales, request, request, None, ChatTools::Reminders)
            .await?
            .id;
        ledger.claim_for(Sales).await?;
        assert!(matches!(
            ledger.apply_reminder(edit, &action, 10).await?,
            Confirm(_)
        ));
        ledger.finish(edit, "complete", "Done").await?;
        assert_eq!(ledger.reminder_counts().await?, counts);
    }
    assert_eq!(ledger.poll_reminders(11).await?, WaitUntil(Some(60_010)));
    let late = ledger
        .accept_chat(Sales, "late", "Move it", None, ChatTools::Reminders)
        .await?
        .id;
    ledger.claim_for(Sales).await?;
    let Confirm(list) = ledger.apply_reminder(late, &List {}, 15).await? else {
        panic!()
    };
    assert!(list.contains("Stand up"));
    ledger
        .accept_reminder(Sales, "cancel", &format!("/remind cancel {id}"), None, 16)
        .await?;
    assert_eq!(
        ledger.apply_reminder(late, &change(), 17).await?,
        Reject(reminder::MISSING)
    );
    assert_eq!(ledger.poll_reminders(70_000).await?, WaitUntil(None));
    Ok(())
}

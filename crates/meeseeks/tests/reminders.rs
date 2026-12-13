use anyhow::Result;
use jiff::Timestamp;
use meeseeks::ledger::{
    Ledger,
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

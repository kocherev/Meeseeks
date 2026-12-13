use anyhow::Result;
use meeseeks::ledger::{ChatTools, Ledger, ReminderAction, ReminderPoll, ReminderReply};
use meeseeks_device::Agent;
use serde_json::{Value, json};
use turso::Builder;

fn action(input: Value) -> Result<ReminderAction> {
    Ok(serde_json::from_value(input)?)
}

#[tokio::test]
async fn only_the_original_owner_message_can_grant_agent_tools() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let legacy = ledger
        .accept_chat(
            Agent::Chad,
            "old",
            "Review",
            Some("mac"),
            ChatTools::Scripts,
        )
        .await?;
    let retried = ledger
        .accept_owner_chat(
            Agent::Chad,
            "old",
            "Review",
            Some("phone"),
            ChatTools::Scripts,
            1,
        )
        .await?;
    assert_eq!(legacy.id, retried.id);
    ledger.claim().await?;
    assert!(ledger.agent_origin(legacy.id, 1).await.is_err());
    ledger.finish(legacy.id, "complete", "Reviewed.").await?;

    let fresh = ledger
        .accept_owner_chat(
            Agent::Chad,
            "fresh",
            "Create Alex",
            Some("phone"),
            ChatTools::Scripts,
            1,
        )
        .await?;
    ledger
        .accept_owner_chat(
            Agent::Chad,
            "fresh",
            "Create Alex",
            None,
            ChatTools::Scripts,
            2,
        )
        .await?;
    assert!(ledger.agent_origin(fresh.id, 1).await.is_err());
    ledger.claim().await?;
    assert_eq!(
        ledger.agent_origin(fresh.id, 1).await?.as_deref(),
        Some("phone")
    );
    assert!(ledger.agent_origin(fresh.id, 2).await.is_err());
    ledger.finish(fresh.id, "complete", "Created Alex.").await?;
    assert!(ledger.agent_origin(fresh.id, 1).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_due_assignment_enters_the_right_queue_instead_of_echoing_the_prompt() -> Result<()> {
    for agent in Agent::ALL {
        let db = Builder::new_local(":memory:").build().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        let grant = ledger
            .accept_chat(
                agent,
                "request",
                "Summarize later",
                Some("phone"),
                ChatTools::Tasks,
            )
            .await?;
        let task = action(
            json!({"action":"task", "when":"in 1m", "message":"Summarize the latest decision."}),
        )?;
        let job = ledger.claim_for(agent).await?.unwrap();
        assert_eq!(grant.id, job.id);
        let receipt = ledger.apply_reminder(job.id, &task, 1000).await?;
        assert!(matches!(&receipt, ReminderReply::Confirm(s) if s.contains("Task")));
        assert_eq!(receipt, ledger.apply_reminder(job.id, &task, 5000).await?);
        ledger.finish(job.id, "complete", "Scheduled.").await?;
        assert_eq!(
            ledger.poll_reminders(60999).await?,
            ReminderPoll::WaitUntil(Some(61000))
        );
        ledger.poll_reminders(61000).await?;
        let occurrence = ledger.recent(1).await?.pop().unwrap();
        assert_eq!(occurrence.status, "queued");
        assert_eq!(occurrence.agent, agent);
        assert!(occurrence.output.is_empty());
        assert!(occurrence.prompt.contains("Summarize the latest decision."));
        assert_eq!(
            ledger.poll_reminders(81000).await?,
            ReminderPoll::WaitUntil(None)
        );
        ledger.recover().await?;
        assert_eq!(ledger.claim_for(agent).await?.unwrap().id, occurrence.id);
        assert!(ledger.reminder_origin(occurrence.id).await.is_err());
        ledger
            .finish(occurrence.id, "complete", "Decision C")
            .await?;
        assert_eq!(ledger.reminder_counts().await?, (0, 0));
        assert_eq!(
            ledger.poll_reminders(181000).await?,
            ReminderPoll::WaitUntil(None)
        );
        assert_eq!(ledger.recent(10).await?.len(), 2);
    }
    Ok(())
}

async fn schedule(
    ledger: &mut Ledger,
    agent: Agent,
    key: &str,
    value: Value,
    now: i64,
) -> Result<(i64, ReminderReply)> {
    let ask = ledger
        .accept_chat(agent, key, key, Some("phone"), ChatTools::Tasks)
        .await?;
    assert_eq!(ledger.claim_for(agent).await?.unwrap().id, ask.id);
    let result = ledger.apply_reminder(ask.id, &action(value)?, now).await?;
    ledger.finish(ask.id, "complete", "Done.").await?;
    Ok((ask.id, result))
}

#[tokio::test]
async fn a_retry_or_legacy_message_never_gets_task_access() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Chad;
    let request = json!({"action":"task","when":"in 1m","message":"Review the draft."});
    let old = ledger
        .accept_chat(agent, "old", "old", Some("phone"), ChatTools::Reminders)
        .await?;
    ledger
        .accept_chat(agent, "old", "old", None, ChatTools::Tasks)
        .await?;
    ledger.claim_for(agent).await?;
    assert!(matches!(
        ledger
            .apply_reminder(old.id, &action(request.clone())?, 1000)
            .await?,
        ReminderReply::Reject(_)
    ));
    ledger.finish(old.id, "complete", "Unavailable").await?;
    let (id, _) = schedule(&mut ledger, agent, "task", request, 1000).await?;
    for (key, a) in [
        ("pause", "pause"),
        ("resume", "resume"),
        ("cancel", "cancel"),
    ] {
        let old = ledger
            .accept_chat(agent, key, key, None, ChatTools::Reminders)
            .await?;
        ledger.claim_for(agent).await?;
        assert!(matches!(
            ledger
                .apply_reminder(old.id, &action(json!({"action":a,"id":id}))?, 1000)
                .await?,
            ReminderReply::Reject(_)
        ));
        ledger.finish(old.id, "complete", "Unavailable").await?;
    }
    let (_, foreign) = schedule(
        &mut ledger,
        Agent::Sales,
        "wrong",
        json!({"action":"cancel","id":id}),
        2000,
    )
    .await?;
    assert!(matches!(foreign, ReminderReply::Reject(_)));
    let (_, foreign) = schedule(
        &mut ledger,
        Agent::Sales,
        "list",
        json!({"action":"list"}),
        2000,
    )
    .await?;
    assert!(matches!(foreign,ReminderReply::Confirm(s) if !s.contains("draft")));
    assert_eq!(ledger.reminder_counts().await?, (1, 0));
    Ok(())
}

#[tokio::test]
async fn editing_or_cancelling_a_waiting_task_prevents_stale_execution() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Sales;
    let (id, _) = schedule(
        &mut ledger,
        agent,
        "task",
        json!({"action":"task","when":"in 1m","message":"Review old draft"}),
        1000,
    )
    .await?;
    assert_eq!(
        ledger.poll_reminders(61000).await?,
        ReminderPoll::Queued(agent)
    );
    let (_, paused) = schedule(
        &mut ledger,
        agent,
        "pause",
        json!({"action":"pause","id":id}),
        62000,
    )
    .await?;
    assert!(matches!(paused, ReminderReply::Confirm(_)));
    assert!(ledger.claim_for(agent).await?.is_none());
    let (_, moved) = schedule(
        &mut ledger,
        agent,
        "move",
        json!({"action":"update","id":id,"when":"in 1m","message":"Check new draft"}),
        63000,
    )
    .await?;
    assert!(matches!(moved,ReminderReply::Confirm(s) if s.contains("paused")));
    assert_eq!(
        ledger.poll_reminders(65000).await?,
        ReminderPoll::WaitUntil(None)
    );
    schedule(
        &mut ledger,
        agent,
        "resume",
        json!({"action":"resume","id":id}),
        67000,
    )
    .await?;
    // The deadline can pass while the agent reads the owner's cancellation.
    let request = ledger
        .accept_chat(
            agent,
            "cancel",
            "Cancel the review",
            Some("phone"),
            ChatTools::Tasks,
        )
        .await?;
    assert_eq!(ledger.claim_for(agent).await?.unwrap().id, request.id);
    assert_eq!(
        ledger.poll_reminders(123000).await?,
        ReminderPoll::Queued(agent)
    );
    let job = ledger.recent(1).await?.pop().unwrap();
    assert!(job.prompt.contains("Check new draft"));
    let cancel = ledger
        .apply_reminder(request.id, &ReminderAction::Cancel { id }, 124000)
        .await?;
    assert!(matches!(cancel, ReminderReply::Confirm(_)));
    ledger.finish(request.id, "complete", "Cancelled").await?;
    let events = ledger.changes(0).await?.changes;
    let timeline = events
        .iter()
        .filter(|e| e.job.id == job.id)
        .map(|e| (e.job.status.as_str(), e.hidden))
        .collect::<Vec<_>>();
    assert_eq!(timeline, [("queued", false), ("complete", true)]);
    assert!(ledger.claim_for(agent).await?.is_none());
    assert_eq!(ledger.reminder_counts().await?, (0, 0));
    Ok(())
}

#[tokio::test]
async fn a_clock_change_crash_or_slow_worker_cannot_duplicate_an_occurrence() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = Builder::new_local(tmp.path().join("core.db").to_str().unwrap())
        .build()
        .await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Chad;
    let (id, _) = schedule(
        &mut ledger,
        agent,
        "daily",
        json!({"action":"task","when":"daily 00:01 UTC","message":"Review the brief."}),
        1000,
    )
    .await?;
    let fault = db.connect()?;
    fault.execute_batch("CREATE TRIGGER reject_tick BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'disk full');END;").await?;
    assert!(ledger.poll_reminders(60_000).await.is_err());
    // Turso rolls the dropped transaction back on the next ledger access.
    assert_eq!(ledger.recent(10).await?.len(), 1);
    assert_eq!(ledger.reminder_counts().await?, (1, 0));
    fault.execute("DROP TRIGGER reject_tick", ()).await?;
    assert_eq!(
        ledger.poll_reminders(60_000).await?,
        ReminderPoll::Queued(agent)
    );
    let run = ledger.claim_for(agent).await?.unwrap();
    assert_eq!(
        ledger.task(run.id).await?.unwrap().device.as_deref(),
        Some("phone")
    );
    assert_eq!(
        ledger.poll_reminders(3 * 86_400_000).await?,
        ReminderPoll::WaitUntil(None)
    );
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger.recover().await?;
    assert_eq!(ledger.get(run.id).await?.unwrap().status, "attention");
    assert_eq!(ledger.reminder_counts().await?, (0, 1));
    assert_eq!(
        ledger.poll_reminders(3 * 86_400_000).await?,
        ReminderPoll::WaitUntil(None)
    );
    schedule(
        &mut ledger,
        agent,
        "resume",
        json!({"action":"resume","id":id}),
        30_000,
    )
    .await?;
    assert_eq!(
        ledger.poll_reminders(60_000).await?,
        ReminderPoll::WaitUntil(Some(86_460_000))
    );
    assert_eq!(
        ledger.poll_reminders(3 * 86_400_000).await?,
        ReminderPoll::Queued(agent)
    );
    let next = ledger.claim_for(agent).await?.unwrap();
    ledger.finish(next.id, "complete", "Done").await?;
    assert_eq!(
        ledger.poll_reminders(3 * 86_400_000).await?,
        ReminderPoll::WaitUntil(Some(259_260_000))
    );
    Ok(())
}

#[tokio::test]
async fn editing_the_text_of_a_due_run_keeps_its_place_and_uses_the_new_text() -> Result<()> {
    for rule in ["in 1m", "every 1m"] {
        let db = Builder::new_local(":memory:").build().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        let agent = Agent::Sales;
        let (id, _) = schedule(
            &mut ledger,
            agent,
            "brief",
            json!({"action":"task","when":rule,"message":"Old."}),
            1000,
        )
        .await?;
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::Queued(agent)
        );
        let queued = ledger.recent(1).await?.remove(0);
        let (_, receipt) = schedule(
            &mut ledger,
            agent,
            "change",
            json!({"action":"update","id":id,"message":"New."}),
            62_000,
        )
        .await?;
        assert!(matches!(receipt, ReminderReply::Confirm(_)));
        let job = ledger
            .claim_for(agent)
            .await?
            .expect("The updated job must still run");
        assert_eq!(job.id, queued.id);
        assert!(job.prompt.ends_with("New."));
        ledger.finish(job.id, "complete", "New answer").await?;
        let next = (rule == "every 1m").then_some(121_000);
        assert_eq!(
            ledger.poll_reminders(63_000).await?,
            ReminderPoll::WaitUntil(next)
        );
    }
    Ok(())
}

#[tokio::test]
async fn pausing_an_interval_keeps_its_deadline_and_stop_holds_the_series() -> Result<()> {
    for started in [false, true] {
        let db = Builder::new_local(":memory:").build().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        let agent = Agent::Chad;
        let (id, _) = schedule(
            &mut ledger,
            agent,
            "brief",
            json!({"action":"task","when":"every 1m","message":"Brief."}),
            1000,
        )
        .await?;
        schedule(
            &mut ledger,
            agent,
            "pause",
            json!({"action":"pause","id":id}),
            1500,
        )
        .await?;
        schedule(
            &mut ledger,
            agent,
            "resume",
            json!({"action":"resume","id":id}),
            55_000,
        )
        .await?;
        assert_eq!(
            ledger.poll_reminders(60_999).await?,
            ReminderPoll::WaitUntil(Some(61_000))
        );
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::Queued(agent)
        );
        let run = ledger.recent(1).await?.remove(0);
        if started {
            ledger.claim_for(agent).await?;
            ledger.finish(run.id, "failed", "Stopped by you.").await?;
        } else {
            assert!(ledger.cancel_queued(run.id).await?);
        }
        assert_eq!(ledger.reminder_counts().await?, (0, 1));
        assert_eq!(
            ledger.poll_reminders(240_000).await?,
            ReminderPoll::WaitUntil(None)
        );
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_one_shot_stays_available_for_review() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Chad;
    let (id, _) = schedule(
        &mut ledger,
        agent,
        "brief",
        json!({"action":"task","when":"in 1m","message":"Brief."}),
        1000,
    )
    .await?;
    ledger.poll_reminders(61_000).await?;
    let run = ledger.claim_for(agent).await?.unwrap();
    ledger.recover().await?;
    assert_eq!(ledger.get(run.id).await?.unwrap().status, "attention");
    assert_eq!(ledger.reminder_counts().await?, (0, 1));
    let (_, reply) = schedule(
        &mut ledger,
        agent,
        "resume",
        json!({"action":"resume","id":id}),
        65_000,
    )
    .await?;
    assert_eq!(
        reply,
        ReminderReply::Reject(meeseeks_device::reminder::PAST)
    );
    assert_eq!(
        ledger.poll_reminders(80_000).await?,
        ReminderPoll::WaitUntil(None)
    );
    Ok(())
}

#[tokio::test]
async fn upgrading_pending_reminder_calls_cannot_grant_future_work() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    conn.execute_batch("CREATE TABLE reminder_actions (
        job INTEGER PRIMARY KEY, device TEXT, used INTEGER NOT NULL DEFAULT 0, digest TEXT, receipt TEXT
    );").await?;
    let mut ledger = Ledger::open(conn.clone()).await?;
    let id = ledger.accept("legacy", "Make a report.").await?.id;
    conn.execute("INSERT INTO reminder_actions(job) VALUES(?1)", [id])
        .await?;
    drop(ledger);
    let mut ledger = Ledger::open(conn).await?;
    let existing = ledger
        .accept_chat(
            Agent::Chad,
            "legacy",
            "Make a report.",
            None,
            ChatTools::Tasks,
        )
        .await?;
    assert_eq!(ledger.claim().await?.unwrap().id, existing.id);
    let task = action(json!({"action":"task","when":"in 1m","message":"Write a report."}))?;
    assert!(matches!(
        ledger.apply_reminder(id, &task, 1000).await?,
        ReminderReply::Reject(_)
    ));
    assert_eq!(ledger.reminder_counts().await?, (0, 0));
    Ok(())
}

#[tokio::test]
async fn an_accepted_deadline_runs_even_if_the_next_one_is_out_of_range() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let time = |s: &str| s.parse::<jiff::Timestamp>().unwrap().as_millisecond();
    let agent = Agent::Sales;
    // A Sunday on leap day. The following one is outside the eight-year window.
    let (_, receipt) = schedule(
        &mut ledger,
        agent,
        "report",
        json!({"action":"task","when":"cron 0 0 29 2 */7 UTC","message":"Report."}),
        time("2026-01-01T00:00Z"),
    )
    .await?;
    assert!(matches!(receipt, ReminderReply::Confirm(_)));
    let due = time("2032-02-29T00:00Z");
    assert_eq!(
        ledger.poll_reminders(due - 1).await?,
        ReminderPoll::WaitUntil(Some(due))
    );
    assert_eq!(
        ledger.poll_reminders(due).await?,
        ReminderPoll::Queued(agent)
    );
    let run = ledger.claim_for(agent).await?.unwrap();
    assert!(ledger.task(run.id).await?.unwrap().held);
    ledger.finish(run.id, "complete", "Report").await?;
    assert_eq!(ledger.reminder_counts().await?, (0, 1));
    Ok(())
}

#[tokio::test]
async fn conditional_tasks_keep_their_rule_through_list_edit_and_restart() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Sales;
    let (id,receipt)=schedule(&mut ledger,agent,"ask",json!({
        "action":"task","when":"every 2m","message":"Summarize decisions.","only_if":"A date changed."
    }),1000).await?;
    assert!(matches!(receipt, ReminderReply::Confirm(_)));
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    let (_, list) = schedule(&mut ledger, agent, "list", json!({"action":"list"}), 1200).await?;
    assert!(matches!(list,ReminderReply::Confirm(s) if s.contains("A date changed.")));
    schedule(
        &mut ledger,
        agent,
        "edit",
        json!({"action":"update","id":id,"only_if":"There is a new decision."}),
        2000,
    )
    .await?;
    let (_, list) = schedule(&mut ledger, agent, "show", json!({"action":"list"}), 2200).await?;
    assert!(
        matches!(list,ReminderReply::Confirm(s) if s.contains("There is a new decision.") && !s.contains("A date changed."))
    );
    let (_, bad) = schedule(
        &mut ledger,
        agent,
        "bad",
        json!({"action":"update","id":id,"only_if":"More\nthan one line."}),
        2400,
    )
    .await?;
    assert!(matches!(bad, ReminderReply::Reject(_)));
    schedule(
        &mut ledger,
        agent,
        "clear",
        json!({"action":"update","id":id,"only_if":""}),
        2600,
    )
    .await?;
    let (_, list) = schedule(&mut ledger, agent, "again", json!({"action":"list"}), 2800).await?;
    assert!(matches!(list,ReminderReply::Confirm(s) if !s.contains("There is a new decision.")));
    assert_eq!(
        ledger.poll_reminders(121_000).await?,
        ReminderPoll::Queued(agent)
    );
    Ok(())
}
#[tokio::test]
async fn a_script_request_can_only_name_an_approved_program() -> Result<()> {
    let input = json!({"action":"script","script":"tally","when":"in 1m"});
    let request = action(input.clone())?;
    for key in [
        "approval", "digest", "agent", "args", "command", "message", "path", "env", "only_if",
    ] {
        let mut injected = input.clone();
        injected[key] = json!("other");
        assert!(action(injected).is_err(), "unexpected key {key}");
    }
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Chad;
    let old = ledger
        .accept_chat(agent, "legacy", "Run tally", None, ChatTools::Tasks)
        .await?;
    let replay = ledger
        .accept_chat(
            agent,
            "legacy",
            "Run tally",
            Some("phone"),
            ChatTools::Scripts,
        )
        .await?;
    assert_eq!(old.id, replay.id);
    assert_eq!(
        ledger.reminder_origin(old.id).await?,
        (None, ChatTools::Tasks)
    );
    ledger.claim_for(agent).await?;
    let approved = meeseeks::ledger::ScriptApprovals::from([("tally".into(), "pinned".into())]);
    assert!(matches!(
        ledger
            .apply_with_scripts(old.id, &request, 1000, &approved)
            .await?,
        ReminderReply::Reject(_)
    ));
    assert_eq!(ledger.reminder_counts().await?, (0, 0));
    Ok(())
}

#[tokio::test]
async fn script_permissions_and_pinned_bytes_survive_edits_and_retries() -> Result<()> {
    use ChatTools::{Scripts, Tasks};
    let db = Builder::new_local(":memory:").build().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let agent = Agent::Sales;
    let script = action(json!({"action":"script","script":"tally","when":"in 1m"}))?;
    let grant = ledger
        .accept_chat(agent, "set", "Run tally", Some("phone"), Scripts)
        .await?;
    let id = grant.id;
    assert_eq!(ledger.claim_for(agent).await?.unwrap().id, id);
    assert!(matches!(
        ledger.apply_reminder(id, &script, 1000).await?,
        ReminderReply::Reject(_)
    ));
    let approved = meeseeks::ledger::ScriptApprovals::from([("tally".into(), "pinned".into())]);
    let replacement =
        meeseeks::ledger::ScriptApprovals::from([("tally".into(), "replacement".into())]);
    let first = ledger
        .apply_with_scripts(id, &script, 1000, &approved)
        .await?;
    assert!(matches!(&first,ReminderReply::Confirm(s) if s.contains("Script")));
    assert_eq!(
        ledger
            .apply_with_scripts(id, &script, 2000, &replacement)
            .await?,
        first
    );
    ledger.finish(id, "complete", "Scheduled").await?;
    for (key, access, owner, op, ok) in [
        (
            "old",
            Tasks,
            agent,
            json!({"action":"cancel","id":id}),
            false,
        ),
        (
            "other",
            Scripts,
            Agent::Chad,
            json!({"action":"pause","id":id}),
            false,
        ),
        (
            "edit",
            Scripts,
            agent,
            json!({"action":"update","id":id,"message":"other"}),
            false,
        ),
        (
            "change",
            Scripts,
            agent,
            json!({"action":"update","id":id,"only_if":"always"}),
            false,
        ),
        (
            "stop",
            Scripts,
            agent,
            json!({"action":"pause","id":id}),
            true,
        ),
        (
            "move",
            Scripts,
            agent,
            json!({"action":"update","id":id,"when":"in 2m"}),
            true,
        ),
        (
            "missing",
            Scripts,
            agent,
            json!({"action":"resume","id":id}),
            false,
        ),
        (
            "changed",
            Scripts,
            agent,
            json!({"action":"resume","id":id}),
            false,
        ),
        (
            "start",
            Scripts,
            agent,
            json!({"action":"resume","id":id}),
            true,
        ),
    ] {
        let ask = ledger
            .accept_chat(owner, key, key, Some("mac"), access)
            .await?;
        ledger.claim_for(owner).await?;
        let list = ledger
            .apply_reminder(ask.id, &ReminderAction::List {}, 2000)
            .await?;
        assert_eq!(
            matches!(list, ReminderReply::Confirm(s) if s.contains("tally")),
            access == Scripts && owner == agent
        );
        let op = action(op)?;
        let result = match key {
            "start" => {
                ledger
                    .apply_with_scripts(ask.id, &op, 2000, &approved)
                    .await?
            }
            "changed" => {
                ledger
                    .apply_with_scripts(ask.id, &op, 2000, &replacement)
                    .await?
            }
            _ => ledger.apply_reminder(ask.id, &op, 2000).await?,
        };
        assert_eq!(matches!(result, ReminderReply::Confirm(_)), ok, "{key}");
        ledger.finish(ask.id, "complete", "Checked").await?;
    }
    assert_eq!(
        ledger.poll_reminders(61000).await?,
        ReminderPoll::WaitUntil(Some(122000))
    );
    assert_eq!(
        ledger.poll_reminders(122000).await?,
        ReminderPoll::Queued(agent)
    );
    let run = ledger.claim_for(agent).await?.unwrap();
    let task = ledger.task(run.id).await?.unwrap();
    assert_eq!(task.device.as_deref(), Some("mac"));
    let program = task.script.as_ref().unwrap();
    assert_eq!(
        (program.name.as_str(), program.digest.as_str()),
        ("tally", "pinned")
    );
    ledger
        .finish_task(run.id, &task, "complete", "\n".into())
        .await?;
    assert!(ledger.changes(0).await?.changes.last().unwrap().hidden);
    assert_eq!(ledger.reminder_counts().await?, (0, 0));
    Ok(())
}

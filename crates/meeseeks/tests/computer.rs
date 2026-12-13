use anyhow::{Context, Result};
use meeseeks::{
    computer::{Abort, Phase, Prepared, Ticket, Workspace},
    ledger::Ledger,
    roster::{ProfileSeed, Registry},
};
use meeseeks_device::AgentId::{self, Chad, Sales};
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

async fn setup(db: &Database) -> Result<(Ledger, Registry, Workspace)> {
    let ledger = Ledger::open(db.connect()?).await?;
    let registry = Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
    Ok((ledger, registry, Workspace::open(db.connect()?).await?))
}

async fn start(ledger: &mut Ledger, agent: AgentId, request: &str) -> Result<i64> {
    let job = ledger
        .accept_for(agent, request, "Synthetic task", None)
        .await?;
    assert_eq!(
        ledger
            .claim_for(agent)
            .await?
            .context("Job not claimed")?
            .id,
        job.id
    );
    Ok(job.id)
}

fn ticket(prepared: Prepared) -> Ticket {
    match prepared {
        Prepared::Dispatch { ticket, .. } => ticket,
        Prepared::Replay(_) => panic!("Expected an initial dispatch"),
    }
}

#[tokio::test]
async fn only_one_dispatch_per_running_turn_and_cancelled_work_never_runs_again() -> Result<()> {
    let db = database().await?;
    let (mut ledger, _, mut store) = setup(&db).await?;
    let job = ledger.accept("queued", "Synthetic task").await?;
    assert!(store.prepare(Chad, job.id, 0, "sample").await.is_err());
    let id = ledger.claim().await?.unwrap().id;
    assert!(store.prepare(Sales, id, 0, "sample").await.is_err());
    assert!(store.status_for(Sales, id).await.is_err());
    let initial = store.status_for(Chad, id).await?;
    assert_eq!(initial.revision, 0);
    assert!(initial.files.is_empty() && initial.last.is_none());
    let reservation = ticket(store.prepare(Chad, id, 0, "sample").await?);
    let Prepared::Replay(active) = store.prepare(Chad, id, 0, "sample").await? else {
        panic!("Reissued work while the first call was pending")
    };
    assert_eq!(active.phase, Phase::Running);
    assert!(store.prepare(Chad, id, 0, "changed").await.is_err());
    let cancelled = store.abort(&reservation, Abort::Cancelled).await?;
    assert_eq!(cancelled.phase, Phase::Cancelled);
    assert_eq!(
        store.abort(&reservation, Abort::Cancelled).await?,
        cancelled
    );
    let Prepared::Replay(done) = store.prepare(Chad, id, 0, "sample").await? else {
        panic!("A cancelled turn must never dispatch twice")
    };
    assert_eq!(done, cancelled);
    assert_eq!(store.audit(Chad, 10).await?, [cancelled]);
    assert!(store.audit(Sales, 10).await?.is_empty());
    ledger.finish(id, "failed", "Stopped").await?;
    assert!(store.status_for(Chad, id).await.is_err());
    assert!(store.prepare(Chad, id, 0, "sample").await.is_err());
    assert_eq!(store.status(Chad).await?.revision, 0);
    Ok(())
}

#[tokio::test]
async fn a_lost_request_reopens_as_uncertain_and_unlocks_the_next_job() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("profile.db");
    let old = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let (mut ledger, _, mut store) = setup(&db).await?;
        let id = start(&mut ledger, Chad, "old").await?;
        let _ = ticket(store.prepare(Chad, id, 0, "old request").await?);
        id
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let (mut ledger, _, mut store) = setup(&db).await?;
    assert_eq!(store.recover().await?, 1);
    assert_eq!(store.recover().await?, 0);
    let Prepared::Replay(held) = store.prepare(Chad, old, 0, "old request").await? else {
        panic!("Recovered request was issued twice")
    };
    assert_eq!(held.phase, Phase::Uncertain);
    ledger.recover().await?;
    let new = start(&mut ledger, Chad, "new").await?;
    assert!(store.status_for(Chad, old).await.is_err());
    let new_ticket = ticket(store.prepare(Chad, new, 0, "new request").await?);
    store.abort(&new_ticket, Abort::Cancelled).await?;
    assert_eq!(store.audit(Chad, 2).await?[1], held);
    Ok(())
}

#[tokio::test]
async fn a_finished_job_releases_only_its_own_reservation() -> Result<()> {
    let db = database().await?;
    let (mut ledger, _, mut store) = setup(&db).await?;
    let a = start(&mut ledger, Chad, "first").await?;
    let b = start(&mut ledger, Sales, "second").await?;
    let _ = ticket(store.prepare(Chad, a, 0, "sample").await?);
    let pending = ticket(store.prepare(Sales, b, 0, "sample").await?);
    ledger.finish(a, "attention", "Interrupted").await?;
    assert_eq!(
        store.status(Chad).await?.last.unwrap().phase,
        Phase::Uncertain
    );
    assert_eq!(
        store.status_for(Sales, b).await?.last.unwrap().phase,
        Phase::Running
    );
    assert!(store.status_for(Chad, b).await.is_err());
    assert!(store.prepare(Chad, a, 0, "sample").await.is_err());
    store.abort(&pending, Abort::Cancelled).await?;
    Ok(())
}

#[tokio::test]
async fn a_saved_routine_cannot_hide_an_interrupted_computer_run() -> Result<()> {
    use meeseeks::ledger::{
        ChatTools, ReminderAction::Create, ReminderPoll, ReminderReply::Confirm,
    };
    let dir = tempfile::tempdir()?;
    for (case, phase) in [("crash", Phase::Uncertain), ("stop", Phase::Cancelled)] {
        let path = dir.path().join(case);
        let path = path.to_str().unwrap();
        let (id, receipt) = {
            let db = Builder::new_local(path).build().await?;
            let (mut ledger, _, mut computer) = setup(&db).await?;
            let job = ledger
                .accept_chat(
                    Chad,
                    case,
                    "Remind me and save a file",
                    None,
                    ChatTools::Reminders,
                )
                .await?;
            let id = ledger.claim().await?.unwrap().id;
            assert_eq!(id, job.id);
            let action = Create {
                when: "in 10m".into(),
                message: "Review the file".into(),
            };
            let Confirm(saved) = ledger.apply_reminder(id, &action, 1_000).await? else {
                panic!("Missing routine receipt")
            };
            let pending = ticket(computer.prepare(Chad, id, 0, "sample").await?);
            if case == "stop" {
                computer.abort(&pending, Abort::Cancelled).await?;
                ledger.finish(id, "failed", "Stopped").await?;
            }
            (id, saved)
        };
        let db = Builder::new_local(path).build().await?;
        let (mut ledger, _, mut computer) = setup(&db).await?;
        computer.recover().await?;
        ledger.recover().await?;
        ledger.recover().await?;
        let held = ledger.get(id).await?.unwrap();
        assert_eq!(held.status, "attention");
        assert!(held.output.contains(&receipt), "{}", held.output);
        assert!(
            held.output.contains(if case == "crash" {
                "uncertain"
            } else {
                "cancelled"
            }),
            "{}",
            held.output
        );
        assert_eq!(computer.audit(Chad, 2).await?[0].phase, phase);
        assert!(computer.prepare(Chad, id, 0, "sample").await.is_err());
        assert_eq!(
            ledger.poll_reminders(601_000).await?,
            ReminderPoll::Delivered
        );
        assert!(ledger.claim().await?.is_none());
    }
    Ok(())
}

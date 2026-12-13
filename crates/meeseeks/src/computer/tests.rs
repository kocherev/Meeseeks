use crate::{
    computer::{Abort, Installation, Phase, Prepared, Ticket, Workspace},
    ledger::Ledger,
    roster::{ProfileSeed, Registry},
};
use anyhow::{Context, Result};
use meeseeks_computer::{
    Files, MAX_FILE_BYTES, MAX_OUTPUT_BYTES, MAX_SCRIPT_BYTES, Response, VERSION,
};
use meeseeks_device::{
    AgentId::{self, Chad, Sales},
    roster::Action as Profile,
};
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

async fn setup(db: &Database) -> Result<(Ledger, Registry, Workspace)> {
    let ledger = Ledger::open(db.connect()?).await?;
    let registry = Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
    Ok((ledger, registry, Workspace::open(db.connect()?).await?))
}

async fn inspect(store: &Workspace, endpoint: Option<&str>) -> Result<Installation> {
    store
        .observe(async { endpoint.map(meeseeks_device::fingerprint) })
        .await
}

#[tokio::test]
async fn installation_tracks_replacements_outages_and_returns_across_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("profile.db");
    let path = path.to_str().unwrap();
    {
        let db = Builder::new_local(path).build().await?;
        let (mut ledger, _, mut store) = setup(&db).await?;
        let absent = inspect(&store, None).await?;
        assert_eq!(
            absent,
            Installation {
                available: false,
                revision: 0
            }
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(store.installation().await?, absent);
        let job = start(&mut ledger, Chad, "offline").await?;
        let Prepared::Dispatch { ticket, work } = store.prepare(Chad, job, 0, "fixture").await?
        else {
            panic!("Missing reservation")
        };
        assert!(work.run().await.is_err());
        store.abort(&ticket, Abort::Uncertain).await?;
        assert_eq!(
            inspect(&store, Some("first")).await?,
            Installation {
                available: true,
                revision: 1
            }
        );
        assert!(matches!(
            store.prepare(Chad, job, 0, "fixture").await?,
            Prepared::Replay(_)
        ));
    }
    let db = Builder::new_local(path).build().await?;
    let (_, _, store) = setup(&db).await?;
    for (endpoint, revision) in [
        (Some("first"), 1),
        (Some("second"), 2),
        (None, 3),
        (None, 3),
        (Some("second"), 4),
    ] {
        assert_eq!(
            inspect(&store, endpoint).await?,
            Installation {
                available: endpoint.is_some(),
                revision
            }
        );
    }
    Ok(())
}

#[tokio::test]
async fn stale_probes_cannot_restore_access_or_report_old_grants() -> Result<()> {
    let db = database().await?;
    let (_, _, store) = setup(&db).await?;
    let another = Workspace::open(db.connect()?).await?;
    for observed in ["first", "different"] {
        let first = inspect(&store, Some("first")).await?;
        let stale = store.observe(async {
            inspect(&another, None).await.unwrap();
            Some(meeseeks_device::fingerprint(observed))
        });
        assert!(stale.await.is_err());
        assert_eq!(inspect(&store, None).await?.revision, first.revision + 1);
    }
    Ok(())
}

#[tokio::test]
async fn stable_installations_need_no_writes_and_changes_must_persist() -> Result<()> {
    let db = database().await?;
    let (_, _, store) = setup(&db).await?;
    let first = inspect(&store, Some("first")).await?;
    db.connect()?
        .execute_batch(
            "CREATE TRIGGER deny_write BEFORE UPDATE ON computer_installation
             BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
        )
        .await?;
    assert_eq!(inspect(&store, Some("first")).await?, first);
    assert!(inspect(&store, None).await.is_err());
    assert_eq!(inspect(&store, Some("first")).await?, first);
    Ok(())
}

#[tokio::test]
async fn installation_revision_cannot_wrap() -> Result<()> {
    let db = database().await?;
    let (_, _, store) = setup(&db).await?;
    db.connect()?
        .execute("UPDATE computer_installation SET revision=?1", [i64::MAX])
        .await?;
    assert!(inspect(&store, Some("first")).await.is_err());
    assert_eq!(inspect(&store, None).await?.revision, i64::MAX);
    Ok(())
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

async fn committed(
    store: &mut Workspace,
    ticket: &Ticket,
    response: &Response,
) -> Result<super::Receipt> {
    let reply = super::Reply {
        nonce: ticket.nonce.clone(),
        response: response.clone(),
    };
    store.commit(ticket, &reply).await
}

fn reply(text: &str) -> Response {
    Response {
        version: VERSION,
        status: 0,
        stdout: "transient stdout".into(),
        stderr: "transient stderr".into(),
        files: Files::from([("report.txt".into(), text.into())]),
    }
}

#[tokio::test]
async fn a_complete_workspace_replaces_the_old_one_once_only_for_the_selected_agent() -> Result<()>
{
    let db = database().await?;
    let (mut ledger, mut registry, mut store) = setup(&db).await?;
    let one = start(&mut ledger, Chad, "first").await?;
    let two = start(&mut ledger, Sales, "second").await?;
    let a = ticket(store.prepare(Chad, one, 0, "first fixture").await?);
    let b = ticket(store.prepare(Sales, two, 0, "second fixture").await?);
    let first = reply("💡 Draft");
    let second = reply("Private notes");
    let saved = committed(&mut store, &a, &first).await?;
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.phase, Phase::Committed);
    assert_eq!(saved.status, Some(0));
    assert_eq!(committed(&mut store, &a, &first).await?, saved);
    assert!(committed(&mut store, &a, &second).await.is_err());
    assert!(store.abort(&a, Abort::Cancelled).await.is_err());
    let Prepared::Replay(prior) = store.prepare(Chad, one, 0, "first fixture").await? else {
        panic!("A lost reply caused another dispatch")
    };
    assert_eq!(prior, saved);
    assert!(store.prepare(Chad, one, 1, "first fixture").await.is_err());
    assert!(store.status(Sales).await?.files.is_empty());
    committed(&mut store, &b, &second).await?;
    assert_eq!(store.read_for(Chad, one, "report.txt").await?, "💡 Draft");
    assert_eq!(
        store.read_for(Sales, two, "report.txt").await?,
        "Private notes"
    );
    assert!(store.read_for(Chad, two, "report.txt").await.is_err());
    for bad in [
        "../report.txt",
        "/report.txt",
        "REPORT.TXT",
        ".",
        "report.txt\0",
    ] {
        assert!(store.read(Chad, bad).await.is_err());
    }
    let status = store.status_for(Chad, one).await?;
    assert_eq!(status.files[0].bytes, "💡 Draft".len());
    assert_eq!(status.files[0].name, "report.txt");
    let metadata = serde_json::to_string(&status)?;
    for private in [
        "Draft",
        "transient",
        "stdout",
        "stderr",
        "script",
        "fixture",
        "nonce",
    ] {
        assert!(!metadata.contains(private));
    }
    registry
        .apply(
            "edit",
            1,
            &Profile::SetSoul {
                id: Chad,
                soul: "Changed instructions.".into(),
            },
        )
        .await?;
    assert!(committed(&mut store, &a, &first).await.is_err());
    ledger.finish(one, "complete", "Finished").await?;
    assert!(store.read_for(Chad, one, "report.txt").await.is_err());
    let next = start(&mut ledger, Chad, "replacement").await?;
    assert!(store.status_for(Chad, next).await?.last.is_none());
    assert!(store.prepare(Chad, next, 0, "replacement").await.is_err());
    let Prepared::Dispatch {
        ticket: replace,
        work,
    } = store.prepare(Chad, next, 1, "replacement").await?
    else {
        panic!("Expected the next dispatch")
    };
    assert_eq!(work.request.files, first.files);
    let empty = Response {
        files: Files::new(),
        ..reply("")
    };
    assert_eq!(committed(&mut store, &replace, &empty).await?.revision, 2);
    assert!(store.status(Chad).await?.files.is_empty());
    assert_eq!(store.read(Sales, "report.txt").await?, "Private notes");
    assert_eq!(store.audit(Chad, 1).await?[0].job, next);
    assert!(store.audit(Chad, 101).await.is_err());
    assert!(store.audit(Chad, 0).await.is_err());
    Ok(())
}

async fn seed(ledger: &mut Ledger, store: &mut Workspace) -> Result<()> {
    let job = start(ledger, Chad, "seed").await?;
    let initial = ticket(store.prepare(Chad, job, 0, "initial").await?);
    committed(store, &initial, &reply("Keep this")).await?;
    ledger.finish(job, "complete", "Saved").await?;
    Ok(())
}

#[tokio::test]
async fn a_nonzero_exit_and_protocol_errors_leave_the_last_good_files_intact() -> Result<()> {
    let db = database().await?;
    let (mut ledger, _, mut store) = setup(&db).await?;
    seed(&mut ledger, &mut store).await?;
    let job = start(&mut ledger, Chad, "nonzero").await?;
    let failed = ticket(store.prepare(Chad, job, 1, "failed").await?);
    let failure = Response {
        status: 5,
        files: Files::new(),
        ..reply("")
    };
    let saved = committed(&mut store, &failed, &failure).await?;
    assert_eq!(saved.phase, Phase::Failed);
    assert_eq!(saved.status, Some(5));
    assert_eq!(saved.revision, 1);
    assert_eq!(committed(&mut store, &failed, &failure).await?, saved);
    assert!(
        committed(&mut store, &failed, &reply("wrong"))
            .await
            .is_err()
    );
    ledger.finish(job, "complete", "Reported failure").await?;
    for (i, bad) in [
        Response {
            status: 1,
            ..reply("bad")
        },
        Response {
            version: VERSION + 1,
            ..reply("bad")
        },
        Response {
            stdout: "x".repeat(MAX_OUTPUT_BYTES + 1),
            ..reply("bad")
        },
        Response {
            files: Files::from([("../report".into(), "bad".into())]),
            ..reply("bad")
        },
        reply(&"x".repeat(MAX_FILE_BYTES + 1)),
        reply("x\0y"),
    ]
    .iter()
    .enumerate()
    {
        let id = start(&mut ledger, Chad, &format!("invalid-{i}")).await?;
        let active = ticket(store.prepare(Chad, id, 1, "malformed").await?);
        assert!(committed(&mut store, &active, bad).await.is_err());
        assert!(
            committed(&mut store, &active, &reply("wrong"))
                .await
                .is_err()
        );
        let status = store.status_for(Chad, id).await?;
        assert_eq!(status.last.unwrap().phase, Phase::Uncertain);
        assert_eq!(status.revision, 1);
        assert_eq!(store.read(Chad, "report.txt").await?, "Keep this");
        ledger.finish(id, "failed", "Invalid response").await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_job_and_profile_must_still_be_current_when_a_reply_arrives() -> Result<()> {
    let db = database().await?;
    let (mut ledger, mut registry, mut store) = setup(&db).await?;
    let job = start(&mut ledger, Sales, "cancel").await?;
    let pending = ticket(store.prepare(Sales, job, 0, "stop").await?);
    ledger.finish(job, "failed", "Stopped").await?;
    assert!(
        committed(&mut store, &pending, &reply("late"))
            .await
            .is_err()
    );
    assert_eq!(
        store.status(Sales).await?.last.unwrap().phase,
        Phase::Uncertain
    );
    registry
        .apply("archive", 1, &Profile::Archive { id: Sales })
        .await?;
    assert!(store.status(Sales).await.is_err());
    assert!(store.read(Sales, "report.txt").await.is_err());
    assert!(store.audit(Sales, 5).await?.is_empty());
    registry
        .apply("restore", 2, &Profile::Restore { id: Sales })
        .await?;
    let new = start(&mut ledger, Sales, "after").await?;
    let current = ticket(store.prepare(Sales, new, 0, "new").await?);
    assert!(
        committed(&mut store, &pending, &reply("old"))
            .await
            .is_err()
    );
    registry
        .apply(
            "change",
            3,
            &Profile::SetSoul {
                id: Sales,
                soul: "A changed profile.".into(),
            },
        )
        .await?;
    assert!(
        committed(&mut store, &current, &reply("late"))
            .await
            .is_err()
    );
    assert_eq!(
        store.abort(&current, Abort::Uncertain).await?.phase,
        Phase::Uncertain
    );
    assert_eq!(store.status(Sales).await?.revision, 0);
    Ok(())
}

#[tokio::test]
async fn after_a_restart_hold_the_outcome_and_never_reissue_the_script() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("profile.db");
    let (job, original, completed) = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let (mut ledger, _, mut store) = setup(&db).await?;
        seed(&mut ledger, &mut store).await?;
        let completed = store.audit(Chad, 1).await?.remove(0);
        let job = start(&mut ledger, Chad, "interrupted").await?;
        let original = ticket(store.prepare(Chad, job, 1, "on the wire").await?);
        (job, original, completed)
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let (mut ledger, _, mut reopened) = setup(&db).await?;
    assert_eq!(reopened.recover().await?, 1);
    assert_eq!(reopened.recover().await?, 0);
    let Prepared::Replay(receipt) = reopened.prepare(Chad, job, 1, "on the wire").await? else {
        panic!("Interruption caused a second dispatch")
    };
    assert_eq!(receipt.phase, Phase::Uncertain);
    assert!(
        committed(&mut reopened, &original, &reply("late"))
            .await
            .is_err()
    );
    assert_eq!(reopened.read(Chad, "report.txt").await?, "Keep this");
    assert_eq!(reopened.audit(Chad, 2).await?, [receipt, completed]);
    ledger.recover().await?;
    assert_eq!(ledger.get(job).await?.unwrap().status, "attention");
    assert!(reopened.status_for(Chad, job).await.is_err());
    let next = start(&mut ledger, Chad, "new owner request").await?;
    let fresh = ticket(reopened.prepare(Chad, next, 1, "on the wire").await?);
    assert_eq!(
        committed(&mut reopened, &fresh, &reply("new"))
            .await?
            .revision,
        2
    );
    Ok(())
}

#[tokio::test]
async fn only_one_writer_can_dispatch_and_a_cancellation_race_has_one_outcome() -> Result<()> {
    let db = database().await?;
    let (mut ledger, _, mut a) = setup(&db).await?;
    let mut b = Workspace::open(db.connect()?).await?;
    let id = start(&mut ledger, Chad, "race").await?;
    for invalid in ["", " ", "\0", &"x".repeat(MAX_SCRIPT_BYTES + 1)] {
        assert!(a.prepare(Chad, id, 0, invalid).await.is_err());
    }
    assert!(a.audit(Chad, 1).await?.is_empty());
    let script = "x".repeat(MAX_SCRIPT_BYTES);
    let (first, second) = tokio::join!(
        a.prepare(Chad, id, 0, &script),
        b.prepare(Chad, id, 0, &script),
    );
    let key = match (first?, second?) {
        (Prepared::Dispatch { ticket, .. }, Prepared::Replay(held))
        | (Prepared::Replay(held), Prepared::Dispatch { ticket, .. }) => {
            assert_eq!(held.phase, Phase::Running);
            ticket
        }
        _ => panic!("Expected exactly one dispatch"),
    };

    // Simulate a second scheduler claiming another job without respecting the ledger lock.
    let next = ledger
        .accept("duplicate scheduler", "Synthetic task")
        .await?;
    db.connect()?
        .execute("UPDATE jobs SET status='running' WHERE id=?1", [next.id])
        .await?;
    assert!(a.prepare(Chad, next.id, 0, "duplicate").await.is_err());

    let response = reply("one outcome");
    let (saved, aborted) = tokio::join!(
        committed(&mut a, &key, &response),
        b.abort(&key, Abort::Cancelled)
    );
    let status = a.status(Chad).await?;
    match (saved, aborted) {
        (Ok(receipt), Err(_)) => {
            assert_eq!(receipt.phase, Phase::Committed);
            assert_eq!(status.revision, 1);
            assert_eq!(a.read(Chad, "report.txt").await?, "one outcome");
        }
        (Err(_), Ok(receipt)) => {
            assert_eq!(receipt.phase, Phase::Cancelled);
            assert_eq!(status.revision, 0);
            assert!(status.files.is_empty());
        }
        outcome => panic!("Conflicting results: {outcome:?}"),
    }
    assert_eq!(b.audit(Chad, 10).await?.len(), 1);
    let subsequent = ticket(
        b.prepare(Chad, next.id, status.revision, "duplicate")
            .await?,
    );
    b.abort(&subsequent, Abort::Cancelled).await?;
    Ok(())
}

#[tokio::test]
async fn receipt_failure_rolls_back_every_file_and_releases_the_writer() -> Result<()> {
    let db = database().await?;
    let (mut ledger, _, mut a) = setup(&db).await?;
    let mut b = Workspace::open(db.connect()?).await?;
    seed(&mut ledger, &mut a).await?;
    let job = start(&mut ledger, Chad, "fail receipt").await?;
    let key = ticket(a.prepare(Chad, job, 1, "next").await?);
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER fail_receipt BEFORE UPDATE OF phase ON computer_runs
         WHEN NEW.phase='committed' BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
        )
        .await?;
    assert!(
        committed(&mut a, &key, &reply("never visible"))
            .await
            .is_err()
    );
    assert_eq!(b.read(Chad, "report.txt").await?, "Keep this");
    assert_eq!(b.status(Chad).await?.revision, 1);
    assert!(matches!(
        b.prepare(Chad, job, 1, "next").await?,
        Prepared::Replay(_)
    ));
    b.abort(&key, Abort::Uncertain).await?;
    fault.execute("DROP TRIGGER fail_receipt", ()).await?;
    assert!(committed(&mut a, &key, &reply("late")).await.is_err());
    assert_eq!(a.read(Chad, "report.txt").await?, "Keep this");
    Ok(())
}

#[tokio::test]
async fn reject_stale_versions_corrupt_storage_and_tickets_from_another_profile() -> Result<()> {
    let db = database().await?;
    let other = database().await?;
    let (mut ledger, _, mut a) = setup(&db).await?;
    let (mut foreign, _, mut b) = setup(&other).await?;
    seed(&mut ledger, &mut a).await?;
    seed(&mut foreign, &mut b).await?;
    let job = start(&mut ledger, Chad, "stale").await?;
    assert_eq!(job, start(&mut foreign, Chad, "stale").await?);
    let first = ticket(a.prepare(Chad, job, 1, "input").await?);
    let second = ticket(b.prepare(Chad, job, 1, "input").await?);
    assert!(committed(&mut b, &first, &reply("crossed")).await.is_err());
    assert!(a.abort(&second, Abort::Cancelled).await.is_err());
    let fault = db.connect()?;
    fault
        .execute(
            "UPDATE computer_workspaces SET revision=revision+1 WHERE agent='chad'",
            (),
        )
        .await?;
    assert!(committed(&mut a, &first, &reply("late")).await.is_err());
    assert_eq!(a.read(Chad, "report.txt").await?, "Keep this");
    a.abort(&first, Abort::Uncertain).await?;
    for invalid in [r#"{"x":"one","x":"two"}"#, r#"{"../x":"path"}"#, "bad"] {
        fault
            .execute(
                "UPDATE computer_workspaces SET files=?1 WHERE agent='chad'",
                [invalid],
            )
            .await?;
        assert!(a.status(Chad).await.is_err());
    }
    assert_eq!(
        committed(&mut b, &second, &reply("own data"))
            .await?
            .revision,
        2
    );
    assert_eq!(b.read(Chad, "report.txt").await?, "own data");
    Ok(())
}

#[tokio::test]
async fn upgrading_a_legacy_profile_keeps_prior_jobs_and_opens_empty_workspaces() -> Result<()> {
    let db = database().await?;
    db.connect()?.execute_batch(
        "CREATE TABLE jobs(id INTEGER PRIMARY KEY, request TEXT UNIQUE NOT NULL,
         prompt TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'queued',output TEXT NOT NULL DEFAULT '');
         INSERT INTO jobs VALUES (1,'original','question','complete','prior answer');"
    ).await?;
    let (mut ledger, mut registry, mut store) = setup(&db).await?;
    assert_eq!(store.recover().await?, 0);
    assert_eq!(ledger.get(1).await?.unwrap().output, "prior answer");
    assert!(store.prepare(Chad, 1, 0, "late").await.is_err());
    assert!(store.status(Chad).await?.files.is_empty());
    let alex = registry
        .apply(
            "specialist",
            1,
            &Profile::Create {
                name: "Alex".into(),
                role: "Summarize".into(),
                soul: "Review supplied information.".into(),
            },
        )
        .await?
        .agent;
    let job = start(&mut ledger, alex, "new").await?;
    let key = ticket(store.prepare(alex, job, 0, "new").await?);
    committed(&mut store, &key, &reply("Alex only")).await?;
    assert_eq!(store.read_for(alex, job, "report.txt").await?, "Alex only");
    assert!(store.read_for(Sales, job, "report.txt").await.is_err());
    assert!(store.status(Chad).await?.files.is_empty());
    Ok(())
}

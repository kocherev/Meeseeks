//! Exercise the staged Linux worker through a disposable profile. No device or model is involved.
use anyhow::{Context, Result, bail, ensure};
use meeseeks::{
    computer::{Abort, Dispatch, Phase, Prepared, Ticket, Workspace},
    ledger::Ledger,
    roster::{ProfileSeed, Registry},
};
use meeseeks_device::AgentId::{self, Chad, Sales};

async fn open(path: &str) -> Result<(Ledger, Workspace)> {
    let db = turso::Builder::new_local(path).build().await?;
    let ledger = Ledger::open(db.connect()?).await?;
    Registry::open(db.connect()?, ProfileSeed::Legacy, "Fixture").await?;
    Ok((ledger, Workspace::open(db.connect()?).await?))
}

async fn reserve(
    ledger: &mut Ledger,
    store: &mut Workspace,
    agent: AgentId,
    key: &str,
    revision: i64,
    script: &str,
) -> Result<(i64, Ticket, Dispatch)> {
    let job = ledger
        .accept_for(agent, key, "Synthetic test", None)
        .await?;
    ensure!(ledger.claim_for(agent).await?.map(|j| j.id) == Some(job.id));
    ensure!(
        store.installation().await?.available,
        "Computer unavailable."
    );
    let Prepared::Dispatch { ticket, work } =
        store.prepare(agent, job.id, revision, script).await?
    else {
        bail!("Unexpected replay on first dispatch.");
    };
    Ok((job.id, ticket, work))
}

async fn seed(ledger: &mut Ledger, store: &mut Workspace) -> Result<()> {
    let installation = store.installation().await?;
    let (a, first, alpha) = reserve(ledger, store, Chad, "alpha", 0, "printf alpha > note").await?;
    let (b, second, beta) = reserve(ledger, store, Sales, "beta", 0, "printf beta > note").await?;
    let (left, right) = tokio::try_join!(alpha.run(), beta.run())?;
    ensure!(installation == store.installation().await?);
    ensure!(store.commit(&first, &right).await.is_err());
    let receipt = store.commit(&first, &left).await?;
    ensure!(receipt.phase == Phase::Committed && receipt.revision == 1);
    ensure!(store.commit(&first, &left).await? == receipt);
    ensure!(store.commit(&second, &right).await?.phase == Phase::Committed);
    ensure!(store.read_for(Chad, a, "note").await? == "alpha");
    ensure!(store.read_for(Sales, b, "note").await? == "beta");
    ensure!(store.read_for(Chad, b, "note").await.is_err());
    ledger.finish(a, "complete", "Saved").await?;
    ledger.finish(b, "complete", "Saved").await?;
    println!("Separate files, reply ownership and duplicate commit passed.");
    Ok(())
}

async fn failures(ledger: &mut Ledger, store: &mut Workspace) -> Result<()> {
    let installation = store.installation().await?;
    let script = "printf changed > note; printf diagnostic >&2; exit 7";
    let (id, ticket, work) = reserve(ledger, store, Chad, "failed", 1, script).await?;
    let reply = work.run().await?;
    ensure!(reply.status() == 7 && reply.stderr() == "diagnostic");
    ensure!(installation == store.installation().await?);
    let failed = store.commit(&ticket, &reply).await?;
    ensure!(failed.phase == Phase::Failed && failed.revision == 1);
    ledger.finish(id, "failed", "Nonzero exit").await?;

    let (id, ticket, work) =
        reserve(ledger, store, Chad, "cancel", 1, "printf late > note").await?;
    let late = work.run().await?;
    ensure!(late.status() == 0);
    ensure!(store.abort(&ticket, Abort::Cancelled).await?.phase == Phase::Cancelled);
    ensure!(store.commit(&ticket, &late).await.is_err());
    ledger.finish(id, "failed", "Cancelled").await?;

    let (id, ticket, work) =
        reserve(ledger, store, Chad, "invalid", 1, "busybox mkdir extra").await?;
    ensure!(work.run().await.is_err(), "Invalid export accepted.");
    store.abort(&ticket, Abort::Uncertain).await?;
    ledger.finish(id, "attention", "No valid reply").await?;
    ensure!(store.read(Chad, "note").await? == "alpha");
    ensure!(store.status(Chad).await?.revision == 1);
    println!("Nonzero exit, cancellation and invalid export preserved the last good files.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    ensure!(
        cfg!(target_os = "linux") && std::env::args().skip(1).eq(["--verify-isolated-workspace"]),
        "Use --verify-isolated-workspace on an approved Linux test host."
    );
    let dir = tempfile::tempdir_in("/tmp")?;
    let path = dir.path().join("synthetic.db");
    let path = path.to_str().context("Invalid test directory.")?;
    let script = "printf uncommitted > note";
    let (job, ticket, lost) = {
        let (mut ledger, mut store) = open(path).await?;
        seed(&mut ledger, &mut store).await?;
        failures(&mut ledger, &mut store).await?;
        let (job, ticket, work) = reserve(&mut ledger, &mut store, Chad, "lost", 1, script).await?;
        let lost = work.run().await?;
        ensure!(lost.status() == 0);
        // Reopen after a successful worker exit with no committed reply.
        (job, ticket, lost)
    };
    {
        let (mut ledger, mut store) = open(path).await?;
        ensure!(store.recover().await? == 1 && store.recover().await? == 0);
        let Prepared::Replay(held) = store.prepare(Chad, job, 1, script).await? else {
            bail!("Recovery issued another dispatch.");
        };
        ensure!(held.phase == Phase::Uncertain);
        ensure!(store.commit(&ticket, &lost).await.is_err());
        ledger.recover().await?;
        let installation = store.installation().await?;
        let script = "busybox cat note > copy && busybox rm note";
        let (id, ticket, work) = reserve(&mut ledger, &mut store, Chad, "copy", 1, script).await?;
        let reply = work.run().await?;
        ensure!(installation == store.installation().await?);
        let receipt = store.commit(&ticket, &reply).await?;
        ensure!(receipt.phase == Phase::Committed && receipt.revision == 2);
        ledger.finish(id, "complete", "Replaced").await?;
    }
    let (_, store) = open(path).await?;
    ensure!(store.read(Chad, "copy").await? == "alpha");
    ensure!(store.read(Chad, "note").await.is_err());
    ensure!(store.read(Sales, "note").await? == "beta");
    ensure!(store.audit(Chad, 10).await?.len() == 6);
    ensure!(store.audit(Sales, 10).await?.len() == 1);
    println!("Uncertain receipt, replay protection and persisted replacement passed.");
    Ok(())
}

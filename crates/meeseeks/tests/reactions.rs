use anyhow::Result;
use meeseeks::ledger::Ledger;
use meeseeks_device::{
    PAGE,
    reactions::{Edit, Reaction, Side},
};
use turso::Builder;
use uuid::Uuid;

fn edit(request: &str, side: Side, reaction: Option<Reaction>) -> Edit {
    Edit {
        operation: Uuid::new_v4().to_string(),
        request: request.into(),
        side,
        reaction,
    }
}

#[tokio::test]
async fn retries_after_restart_cannot_replace_a_newer_reaction_or_run_a_job() -> Result<()> {
    let home = tempfile::tempdir()?;
    let database = home.path().join("ledger.db");
    let open = || Builder::new_local(database.to_str().unwrap()).build();
    let first = edit("a", Side::User, Some(Reaction::Heart));
    let second = edit("a", Side::Chad, Some(Reaction::Question));
    let replacement = edit("a", Side::Chad, Some(Reaction::Up));
    let clear = edit("a", Side::User, None);
    {
        let db = open().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        assert!(ledger.react(&first).await.is_err());
        let job = ledger.accept("a", "Synthetic").await?;
        assert!(ledger.react(&first).await?);
        assert!(ledger.react(&second).await.is_err());
        ledger.claim().await?;
        assert!(ledger.react(&second).await.is_err());
        ledger.finish(job.id, "complete", "Answer").await?;
        assert!(ledger.react(&second).await?);
        assert!(ledger.react(&replacement).await?);
        assert!(ledger.react(&clear).await?);
    }
    let db = open().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    assert!(!ledger.react(&first).await?);
    assert!(!ledger.react(&second).await?);
    let mut conflict = second.clone();
    conflict.reaction = None;
    assert!(ledger.react(&conflict).await.is_err());
    let updates = ledger.reactions(0).await?;
    assert_eq!(updates.len(), 4);
    assert_eq!(updates[2].edit, replacement);
    assert_eq!(updates[3].edit, clear);
    assert!(ledger.reactions(4).await?.is_empty());
    assert!(ledger.reactions(5).await.is_err());
    assert!(ledger.reactions(-1).await.is_err());
    assert!(ledger.claim().await?.is_none());
    assert_eq!(ledger.recent(20).await?.len(), 1);
    assert_eq!(ledger.events(0, 20).await?.len(), 3);
    assert_eq!(ledger.get(1).await?.unwrap().output, "Answer");
    Ok(())
}

#[tokio::test]
async fn reactions_page_independently_of_existing_job_history() -> Result<()> {
    let db = Builder::new_local(":memory:").build().await?;
    let conn = db.connect()?;
    conn.execute_batch(
        "CREATE TABLE jobs (id INTEGER PRIMARY KEY, request TEXT UNIQUE,
                            prompt TEXT, status TEXT, output TEXT, image TEXT);
         CREATE TABLE events (seq INTEGER PRIMARY KEY, job INTEGER, status TEXT);
         INSERT INTO jobs VALUES (17,'a','Prompt','complete','Previous answer',NULL);
         INSERT INTO events VALUES (55,17,'complete');",
    )
    .await?;
    let mut ledger = Ledger::open(conn).await?;
    for n in 0..PAGE + 1 {
        let reaction = Reaction::ALL[n as usize % Reaction::ALL.len()];
        ledger.react(&edit("a", Side::User, Some(reaction))).await?;
    }
    let page = ledger.reactions(0).await?;
    assert_eq!(page.len(), PAGE as usize);
    let next = ledger.reactions(page.last().unwrap().seq).await?;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].seq, PAGE + 1);
    assert!(ledger.changes(55).await?.changes.is_empty());
    assert_eq!(ledger.get(17).await?.unwrap().output, "Previous answer");
    Ok(())
}

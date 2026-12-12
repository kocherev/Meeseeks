use anyhow::Result;
use meeseeks::memory::Notebook;
use meeseeks_device::Agent;
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

#[tokio::test]
async fn a_late_retry_cannot_reverse_a_newer_decision_or_revive_a_retired_note() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let first = notes
        .set("company", "target-market", 0, Some("Florida"))
        .await?;
    let replay = notes
        .set("company", "target-market", 0, Some("Florida"))
        .await?;
    assert_eq!(first, replay);
    assert!(
        notes
            .set("company", "target-market", 0, Some("Georgia"))
            .await
            .is_err()
    );
    let revised = notes
        .set("company", "target-market", 1, Some("Georgia"))
        .await?;
    assert_eq!(revised.revision, 2);
    assert_ne!(first.id, revised.id);
    drop(notes);

    let mut notes = Notebook::open(db.connect()?).await?;
    assert!(
        notes
            .set("company", "target-market", 0, Some("Florida"))
            .await
            .is_err()
    );
    assert!(
        notes
            .set("company", "target-market", 1, None)
            .await
            .is_err()
    );
    let current = notes
        .recall(Agent::Chad, "What is our target market?")
        .await?;
    assert_eq!(current, [revised]);
    let tombstone = notes.set("company", "target-market", 2, None).await?;
    assert!(tombstone.text.is_none());
    assert_eq!(
        tombstone,
        notes.set("company", "target-market", 2, None).await?
    );
    assert!(
        notes
            .set("company", "target-market", 1, Some("Georgia"))
            .await
            .is_err()
    );
    assert!(notes.recall(Agent::Chad, "target market").await?.is_empty());
    assert_eq!(notes.list("company").await?, [tombstone]);
    assert!(notes.set("company", "missing", 0, None).await.is_err());
    Ok(())
}

#[tokio::test]
async fn chats_match_whole_terms_and_only_see_their_own_notes_and_shared_facts() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    notes.set("chad", "plan", 0, Some("Chad only")).await?;
    notes.set("sales", "plan", 0, Some("Sales only")).await?;
    notes
        .set("company", "target-market", 0, Some("Both agents"))
        .await?;
    notes
        .set("company", "plan", 0, Some("Less specific"))
        .await?;
    for (agent, allowed, blocked) in [
        (Agent::Chad, "Chad only", "Sales only"),
        (Agent::Sales, "Sales only", "Chad only"),
    ] {
        let question = "PLAN for the target-market?";
        let out = notes.prompt(agent, question).await?;
        assert!(out.contains(question) && out.contains(allowed) && out.contains("Both agents"));
        assert!(!out.contains(blocked) && !out.contains("Less specific"));
        let unrelated = "Any plans for the target secondary market?";
        assert_eq!(notes.prompt(agent, unrelated).await?, unrelated);
    }
    let other = database().await?;
    assert!(
        Notebook::open(other.connect()?)
            .await?
            .recall(Agent::Sales, "plan")
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn the_prompt_budget_counts_encoded_bytes_and_preserves_the_question() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    for i in 0..10 {
        notes
            .set(
                "company",
                &format!("region-{i}"),
                0,
                Some(&"\"".repeat(500)),
            )
            .await?;
    }
    let question = "Region 1 region 2 region 3 region 4 ";
    let text = notes.prompt(Agent::Chad, question).await?;
    assert!(text.contains(question));
    assert!(text.contains("region-1"));
    assert!(text.len() <= question.len() + 1536);
    let preview = notes.recall(Agent::Chad, question).await?;
    assert_eq!(preview.len(), 1, "Show only the notes that fit the prompt");
    assert!(text.contains(&preview[0].key));
    assert_eq!(text, notes.prompt(Agent::Chad, question).await?);
    for (scope, key, value) in [
        ("other", "sample", "hidden"),
        ("chad", "bad key", "no"),
        ("company", "-bad", "no"),
        ("sales", "ok", " "),
        ("chad", "ok", "two\nlines"),
        ("company", "ok", &"💡".repeat(129)),
    ] {
        assert!(notes.set(scope, key, 0, Some(value)).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn longer_topics_win_and_retiring_an_override_restores_the_shared_fact() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    for key in ["rate", "план", "target-market", "renewal-rate"] {
        notes.set("company", key, 0, Some("shared")).await?;
    }
    notes.set("chad", "план", 0, Some("specific")).await?;
    let matches = notes
        .recall(Agent::Chad, "ПЛАН, target market and renewal rate?")
        .await?;
    assert_eq!(
        matches.iter().map(|n| n.key.as_str()).collect::<Vec<_>>(),
        ["target-market", "renewal-rate", "план"]
    );
    assert_eq!(matches[2].scope, "chad");
    notes.set("chad", "план", 1, None).await?;
    let fallback = notes.recall(Agent::Chad, "План?").await?;
    assert_eq!(fallback[0].scope, "company");
    Ok(())
}

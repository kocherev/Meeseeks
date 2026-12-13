use anyhow::Result;
use meeseeks::memory::{Hits, Notebook};
use meeseeks_device::Agent;
use turso::{Builder, Database};

async fn database() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

#[tokio::test]
async fn ranking_targets_only_confirmed_current_documents_for_this_bank() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    notes.set("chad", "policy", 0, Some("Old")).await?;
    let mut old = notes.approve_index("chad", "policy", 1, "here").await?;
    old.tagged = true;
    notes.confirm_index(&old).await?;
    let mut pending = notes.approve_index("chad", "policy", 1, "there").await?;
    assert_eq!(
        notes.search_banks(Agent::Chad, "there").await?,
        [None, None]
    );
    notes.confirm_index(&pending).await?;
    assert!(
        notes.search_banks(Agent::Chad, "there").await?[0]
            .as_ref()
            .unwrap()
            .tags
            .is_empty()
    );
    notes.set("company", "policy", 0, Some("Global")).await?;
    let mut company = notes.approve_index("company", "policy", 1, "here").await?;
    company.tagged = true;
    notes.confirm_index(&company).await?;
    drop(notes);
    let mut notes = Notebook::open(db.connect()?).await?;
    let [own, global] = notes.search_banks(Agent::Chad, "here").await?;
    let own = own.unwrap();
    assert_eq!(own.id, old.bank);
    assert_eq!(own.tags, [old.document.clone()]);
    assert!(global.is_none());
    let [own, global] = notes.search_banks(Agent::Sales, "here").await?;
    assert!(own.is_none());
    assert_eq!(global.unwrap().tags, [company.document]);
    notes.set("chad", "policy", 1, Some("Current")).await?;
    pending.tagged = true;
    assert!(notes.confirm_index(&pending).await.is_err());
    assert_eq!(notes.search_banks(Agent::Chad, "here").await?, [None, None]);
    let mut current = notes.approve_index("chad", "policy", 2, "here").await?;
    current.tagged = true;
    notes.confirm_index(&current).await?;
    let [own, _] = notes.search_banks(Agent::Chad, "here").await?;
    assert_eq!(own.unwrap().tags, [current.document]);
    Ok(())
}

#[tokio::test]
async fn legacy_approvals_survive_upgrade_and_tag_confirmation_is_atomic() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    notes.set("chad", "old", 0, Some("Legacy")).await?;
    let old = notes.approve_index("chad", "old", 1, "first").await?;
    notes.confirm_index(&old).await?;
    notes.set("chad", "pending", 0, Some("Pending")).await?;
    let pending = notes.approve_index("chad", "pending", 1, "first").await?;
    drop(notes);
    let fault = db.connect()?;
    fault.execute("DROP TABLE tagged_documents", ()).await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let kept = notes.approve_index("chad", "old", 1, "first").await?;
    assert!(kept.indexed && !kept.tagged);
    assert_eq!(kept.document, old.document);
    let mut retry = notes.approve_index("chad", "pending", 1, "first").await?;
    assert!(!retry.indexed && !retry.tagged);
    assert_eq!(retry.document, pending.document);
    fault
        .execute_batch(
            "CREATE TRIGGER reject_tags BEFORE INSERT ON tagged_documents
                         BEGIN SELECT RAISE(ABORT,'test tag failure'); END;",
        )
        .await?;
    retry.tagged = true;
    assert!(notes.confirm_index(&retry).await.is_err());
    let failed = notes.approve_index("chad", "pending", 1, "first").await?;
    assert!(!failed.indexed && !failed.tagged);
    fault.execute("DROP TRIGGER reject_tags", ()).await?;
    notes.confirm_index(&retry).await?;
    let confirmed = notes.approve_index("chad", "pending", 1, "first").await?;
    assert!(confirmed.indexed && confirmed.tagged);
    Ok(())
}

#[tokio::test]
async fn old_or_too_many_documents_keep_the_complete_legacy_search() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    for i in 0..64 {
        let key = format!("topic-{i}");
        notes.set("chad", &key, 0, Some("Indexed")).await?;
        let mut item = notes.approve_index("chad", &key, 1, "here").await?;
        item.tagged = true;
        notes.confirm_index(&item).await?;
    }
    let [own, _] = notes.search_banks(Agent::Chad, "here").await?;
    assert_eq!(own.unwrap().tags.len(), 64);
    notes.set("chad", "last", 0, Some("Last")).await?;
    let mut item = notes.approve_index("chad", "last", 1, "here").await?;
    item.tagged = true;
    notes.confirm_index(&item).await?;
    assert!(
        notes.search_banks(Agent::Chad, "here").await?[0]
            .as_ref()
            .unwrap()
            .tags
            .is_empty()
    );
    notes.set("chad", "last", 1, None).await?;
    notes.set("chad", "topic-0", 1, Some("Legacy")).await?;
    let legacy = notes.approve_index("chad", "topic-0", 2, "here").await?;
    notes.confirm_index(&legacy).await?;
    assert!(
        notes.search_banks(Agent::Chad, "here").await?[0]
            .as_ref()
            .unwrap()
            .tags
            .is_empty()
    );
    notes.set("chad", "topic-0", 2, None).await?;
    let [own, _] = notes.search_banks(Agent::Chad, "here").await?;
    assert_eq!(own.unwrap().tags.len(), 63);
    Ok(())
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

#[tokio::test]
async fn search_hits_must_match_the_bank_the_current_version_and_an_explicit_index_request()
-> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let shared = notes
        .set("company", "region", 0, Some("Local shared fact"))
        .await?;
    let chad = notes.set("chad", "plan", 0, Some("Chad only")).await?;
    let sales = notes.set("sales", "plan", 0, Some("Sales only")).await?;
    let private = notes
        .set("sales", "notes", 0, Some("No index approval"))
        .await?;
    let hits = Hits {
        destination: "first".to_string(),
        agent: vec![
            chad.id.clone(),
            shared.id.clone(),
            sales.id.clone(),
            private.id.clone(),
        ],
        company: vec![sales.id.clone(), shared.id.clone()],
    };
    let q = "Which goals are active?";
    assert!(notes.search(Agent::Sales, q, &hits).await?.is_empty());
    assert!(
        notes
            .approve_index("company", "region", 2, "first")
            .await
            .is_err()
    );
    let draft = notes.approve_index("company", "region", 1, "first").await?;
    assert!(!draft.indexed);
    assert!(notes.search(Agent::Sales, q, &hits).await?.is_empty());
    notes.confirm_index(&draft).await?;
    let retry = notes.approve_index("company", "region", 1, "first").await?;
    assert!(retry.indexed);
    assert_eq!(retry.bank, draft.bank);
    assert_eq!(retry.document, shared.id);
    let second = notes.approve_index("sales", "plan", 1, "first").await?;
    notes.confirm_index(&second).await?;
    assert_ne!(second.bank, draft.bank);
    let other = notes.approve_index("chad", "plan", 1, "first").await?;
    notes.confirm_index(&other).await?;
    let selected = notes.search(Agent::Sales, q, &hits).await?;
    assert_eq!(selected, [sales.clone(), shared.clone()]);
    assert_eq!(notes.search(Agent::Chad, q, &hits).await?, [chad, shared]);
    let wrong_banks = Hits {
        destination: "first".to_string(),
        agent: vec![draft.document.clone()],
        company: vec![second.document.clone()],
    };
    assert!(
        notes
            .search(Agent::Sales, q, &wrong_banks)
            .await?
            .is_empty()
    );
    let integrated = notes
        .prompt_with_hits(Agent::Sales, q, &hits)
        .await?
        .expect("approved hit");
    assert!(integrated.contains("Sales only") && integrated.contains("Local shared fact"));
    assert!(!integrated.contains("Chad only") && !integrated.contains("No index approval"));
    notes
        .set("company", "region", 1, Some("New shared fact"))
        .await?;
    notes.set("sales", "plan", 1, None).await?;
    assert!(notes.confirm_index(&draft).await.is_err());
    assert!(notes.confirm_index(&second).await.is_err());
    assert!(notes.search(Agent::Sales, q, &hits).await?.is_empty());
    assert_eq!(
        notes.search(Agent::Sales, "region", &hits).await?[0]
            .text
            .as_deref(),
        Some("New shared fact")
    );
    assert!(
        notes
            .approve_index("sales", "plan", 2, "first")
            .await
            .is_err()
    );
    assert_eq!(notes.banks(Agent::Sales, "first").await?, [None, None]);
    Ok(())
}

#[tokio::test]
async fn a_private_override_skips_shared_search_until_it_is_retired() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let shared = notes.set("company", "region", 0, Some("Shared")).await?;
    let publication = notes.approve_index("company", "region", 1, "first").await?;
    notes.confirm_index(&publication).await?;
    let hits = Hits {
        destination: "first".into(),
        company: vec![shared.id.clone()],
        ..Hits::default()
    };
    let banks = [None, Some(publication.bank)];
    let question = "Where do we work?";
    notes.set("sales", "region", 0, Some("Private")).await?;
    assert_eq!(notes.banks(Agent::Chad, "first").await?, banks);
    assert_eq!(notes.banks(Agent::Sales, "first").await?, [None, None]);
    assert!(
        notes
            .search(Agent::Sales, question, &hits)
            .await?
            .is_empty()
    );
    notes.set("sales", "region", 1, None).await?;
    assert_eq!(notes.banks(Agent::Sales, "first").await?, banks);
    assert_eq!(notes.search(Agent::Sales, question, &hits).await?, [shared]);
    Ok(())
}

#[tokio::test]
async fn old_revisions_cannot_crowd_out_a_later_current_match() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    let mut hits = Hits {
        destination: "first".into(),
        ..Hits::default()
    };
    for (topic, version) in (1..=41).map(|v| ("region", v)).chain([("industry", 1)]) {
        let value = format!("{topic} {version}");
        notes.set("sales", topic, version - 1, Some(&value)).await?;
        let mut publication = notes
            .approve_index("sales", topic, version, "first")
            .await?;
        publication.tagged = true;
        notes.confirm_index(&publication).await?;
        hits.agent.push(publication.document);
    }
    // Forty retired versions filled Hindsight's entire unfiltered page.
    let [own, _] = notes.search_banks(Agent::Sales, "first").await?;
    let tags = own.unwrap().tags;
    assert_eq!(tags.len(), 2);
    assert!(hits.agent[40..].iter().all(|id| tags.contains(id)));
    let result = notes
        .search(Agent::Sales, "Where do we work?", &hits)
        .await?;
    assert_eq!(result.len(), 2);
    assert_eq!((result[0].key.as_str(), result[0].revision), ("region", 41));
    assert_eq!(result[1].key, "industry");
    Ok(())
}

#[tokio::test]
async fn the_same_company_scope_uses_distinct_banks_on_two_independent_profiles() -> Result<()> {
    let db = database().await?;
    let mut original = Notebook::open(db.connect()?).await?;
    original.set("company", "review", 0, Some("Monday")).await?;
    let intent = original
        .approve_index("company", "review", 1, "first")
        .await?;
    drop(original);
    let mut original = Notebook::open(db.connect()?).await?;
    let resumed = original
        .approve_index("company", "review", 1, "first")
        .await?;
    assert_eq!(resumed.bank, intent.bank);
    assert_eq!(resumed.document, intent.document);
    assert!(!resumed.indexed);
    let db2 = database().await?;
    let mut second = Notebook::open(db2.connect()?).await?;
    second.set("company", "review", 0, Some("Monday")).await?;
    let fresh = second
        .approve_index("company", "review", 1, "first")
        .await?;
    assert_ne!(fresh.bank, intent.bank);
    assert_ne!(fresh.document, intent.document);
    Ok(())
}

#[tokio::test]
async fn a_retry_or_server_restart_cannot_grant_more_permission_for_a_queued_search() -> Result<()>
{
    use meeseeks::ledger::Ledger;
    let db = database().await?;
    let mut ledger = Ledger::open(db.connect()?).await?;
    let legacy = ledger.accept("chat", "/recall topic").await?;
    let permitted = ledger
        .accept_lookup(Agent::Chad, "lookup", "/recall topic", "first")
        .await?;
    drop(ledger);
    let mut ledger = Ledger::open(db.connect()?).await?;
    ledger
        .accept_lookup(Agent::Chad, "chat", "/recall topic", "first")
        .await?;
    ledger
        .accept_lookup(Agent::Chad, "lookup", "/recall topic", "second")
        .await?;
    assert!(!ledger.allows_lookup(legacy.id, "first").await?);
    assert!(!ledger.allows_lookup(permitted.id, "second").await?);
    assert!(ledger.allows_lookup(permitted.id, "first").await?);
    Ok(())
}

#[tokio::test]
async fn both_agents_keep_room_for_shared_results_after_local_validation() -> Result<()> {
    let db = database().await?;
    let mut notebook = Notebook::open(db.connect()?).await?;
    let mut publish = async |scope: &str, key: &str| -> Result<String> {
        notebook.set(scope, key, 0, Some(scope)).await?;
        let item = notebook.approve_index(scope, key, 1, "first").await?;
        notebook.confirm_index(&item).await?;
        Ok(item.document)
    };
    let shared = publish("company", "closing-time").await?;
    let mut candidates = Vec::new();
    for agent in Agent::ALL {
        for key in ["lead", "rate", "handoff"] {
            candidates.push(publish(agent.id(), key).await?);
        }
    }
    let hits = Hits {
        destination: "first".into(),
        agent: candidates.clone(),
        company: [candidates, vec![shared]].concat(),
    };
    for agent in Agent::ALL {
        let selected = notebook
            .search(agent, "When does the office close?", &hits)
            .await?;
        let scopes: Vec<_> = selected.iter().map(|n| n.scope.as_str()).collect();
        assert_eq!(scopes, [agent.id(), "company", agent.id()]);
        let exact = notebook.search(agent, "Closing time", &hits).await?;
        assert_eq!(exact[0].scope, "company");
        assert_eq!(exact.iter().filter(|n| n.key == "closing-time").count(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn reserving_banks_does_not_publish_notes_or_enable_search() -> Result<()> {
    let db = database().await?;
    let mut notes = Notebook::open(db.connect()?).await?;
    notes.set("sales", "region", 0, Some("Private")).await?;
    let ids = notes.reserve_banks("server").await?;
    drop(notes);
    let mut notes = Notebook::open(db.connect()?).await?;
    assert_eq!(ids, notes.reserve_banks("server").await?);
    assert_eq!(ids.len(), Agent::ALL.len() + 1);
    let other = notes.reserve_banks("replacement").await?;
    assert!(other.iter().all(|id| !ids.contains(id)));
    for (agent, id) in Agent::ALL.into_iter().zip(&ids) {
        assert!(id.ends_with(&format!("-{}", agent.id())));
        assert_eq!(notes.banks(agent, "server").await?, [None, None]);
    }
    assert!(ids.last().unwrap().ends_with("-company"));
    let intent = notes.approve_index("sales", "region", 1, "server").await?;
    assert!(ids.contains(&intent.bank));
    assert!(!intent.indexed);
    Ok(())
}

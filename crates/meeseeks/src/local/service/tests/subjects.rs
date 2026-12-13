use super::*;
use meeseeks_device::roster::Action;

const ACME: &str = "We now quote in euros for Acme.";
const KEY: &str = "acme-currency";

async fn edit(service: &Service, action: Action) -> Result<Agent> {
    let mut store = service.store.lock().await;
    let revision = store.roster.revision;
    Ok(store
        .edit(&format!("edit-{revision}"), revision, &action, None)
        .await?
        .0
        .agent)
}

fn alex() -> Action {
    Action::Create {
        name: "Alex".into(),
        role: "Specialist".into(),
        soul: "Review quotes.".into(),
    }
}

async fn setup(dir: &Path) -> Result<(Arc<Service>, Agent)> {
    let service = test_service(dir).await?;
    let alex = edit(&service, alex()).await?;
    let mut store = service.store.lock().await;
    for (key, text) in [
        (KEY, ACME),
        ("beta-currency", "We bill in dollars for Beta."),
        ("onboarding", "We charge $500 for onboarding."),
    ] {
        store.notes.set("chad", key, 0, Some(text)).await?;
    }
    drop(store);
    Ok((service, alex))
}

async fn compose(service: &Service, agent: Agent, prompt: &str) -> Result<Request> {
    let store = service.store.lock().await;
    let id = uuid::Uuid::new_v4().to_string();
    let request = if store.roster.main == agent {
        Request::submission_with_agent_tools(agent, id, prompt.into(), None)
    } else {
        Request::submission(agent, id, prompt.into(), None)
    };
    Ok(request
        .with_context(store.context_settings()?.grant(agent).unwrap())
        .with_delegation(&store.roster))
}

async fn message(service: &Service, prompt: &str, args: Value) -> Result<bool> {
    invoke(service, compose(service, Agent::Chad, prompt).await?, args).await
}

async fn invoke(service: &Service, submit: Request, args: Value) -> Result<bool> {
    let Request::Submit { agent, .. } = submit else {
        unreachable!()
    };
    service.handle(submit, None).await?;
    turn(service, agent, args).await
}

async fn turn(service: &Service, agent: Agent, args: Value) -> Result<bool> {
    let mut store = service.store.lock().await;
    let job = store.ledger.claim_for(agent).await?.unwrap();
    let (active, _cancel) = Active::start(job.id, store.ledger.context_revision(job.agent).await?);
    active.bind("test", "turn");
    store.active.insert(job.agent, active);
    let result = service
        .memory_tool(&mut store, "test", "turn", &args)
        .await?;
    let retry = service.memory_tool(&mut store, "test", "turn", &args).await;
    if store.active[&job.agent].withdrawal.is_some() {
        assert!(retry.is_err());
    } else {
        assert_eq!(result, retry?);
        if result["ok"] == true {
            let mut changed = args.clone();
            changed["expected_revision"] = json!(args["expected_revision"].as_i64().unwrap() + 1);
            let second = service
                .memory_tool(&mut store, "test", "turn", &changed)
                .await?;
            assert_eq!(second["ok"], false);
        }
    }
    store.active.remove(&job.agent);
    store.ledger.finish(job.id, "complete", "Ready").await?;
    Ok(result["ok"] == true)
}

#[tokio::test]
async fn a_stale_message_cannot_pick_a_new_agent_with_the_same_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, original) = setup(dir.path()).await?;
    let prompt = "Share the Acme currency memory with Alex.";
    let delayed = compose(&service, Agent::Chad, prompt).await?;
    let queued = compose(&service, Agent::Chad, prompt).await?;
    service.handle(queued, None).await?;
    edit(
        &service,
        Action::Edit {
            id: original,
            name: Some("Robin".into()),
            role: None,
        },
    )
    .await?;
    let replacement = edit(&service, alex()).await?;
    assert_ne!(original, replacement);
    let share = json!({"action":"share","key":KEY,"expected_revision":1,"recipient":replacement});
    assert!(!turn(&service, Agent::Chad, share.clone()).await?);
    assert!(!invoke(&service, delayed, share.clone()).await?);
    let old = serde_json::from_value(json!({
        "op":"submit","request":"legacy","prompt":prompt,"agent":"chad","reminder_tools":true,"context":{"version":2}
    }))?;
    assert!(!invoke(&service, old, share.clone()).await?);
    assert!(
        service
            .store
            .lock()
            .await
            .notes
            .visible(replacement)
            .await?
            .is_empty()
    );
    let mut pinned = compose(&service, Agent::Chad, prompt).await?;
    if let Request::Submit {
        context: Some(grant),
        ..
    } = &mut pinned
    {
        grant.version = meeseeks_device::context::DELEGATION;
        grant.capability_revision = None;
    }
    assert!(invoke(&service, pinned, share).await?);
    Ok(())
}

#[tokio::test]
async fn a_specialists_grant_expires_across_archive_and_restore() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, sender) = setup(dir.path()).await?;
    let prompt = "Share the Acme currency memory with Chad.";
    let delayed = compose(&service, sender, prompt).await?;
    edit(&service, Action::Archive { id: sender }).await?;
    edit(&service, Action::Restore { id: sender }).await?;
    service
        .store
        .lock()
        .await
        .notes
        .set(sender.id(), "acme-quotes", 0, Some(ACME))
        .await?;
    let share =
        json!({"action":"share","key":"acme-quotes","expected_revision":1,"recipient":"chad"});
    assert!(!invoke(&service, delayed, share.clone()).await?);
    let current = compose(&service, sender, prompt).await?;
    assert!(invoke(&service, current, share).await?);
    let notes = service
        .store
        .lock()
        .await
        .notes
        .visible(Agent::Chad)
        .await?;
    assert!(
        notes
            .iter()
            .any(|n| n.scope == sender.id() && n.text.as_deref() == Some(ACME))
    );
    Ok(())
}

#[tokio::test]
async fn a_single_letter_can_distinguish_clients() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, alex) = setup(dir.path()).await?;
    let mut store = service.store.lock().await;
    store
        .notes
        .set(
            "chad",
            "client-onboarding",
            0,
            Some("Client B requires onboarding at the factory with a notebook."),
        )
        .await?;
    drop(store);
    let share =
        json!({"action":"share","key":"client-onboarding","expected_revision":1,"recipient":alex});
    for prompt in [
        "Share the saved factory with Alex.",
        "Share the saved notebook with Alex.",
        "Share the Client A onboarding memory with Alex.",
    ] {
        assert!(!message(&service, prompt, share.clone()).await?, "{prompt}");
    }
    assert!(
        message(
            &service,
            "Share the Client B onboarding memory with Alex.",
            share
        )
        .await?
    );
    Ok(())
}

#[tokio::test]
async fn sharing_requires_a_unique_fact_and_the_named_recipient() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, alex) = setup(dir.path()).await?;
    let share = json!({"action":"share","key":KEY,"expected_revision":1,"recipient":alex});
    for prompt in [
        "Share the quote with Alex.",
        "Share the saved quote with Alex.",
        "‘Share the Acme currency memory with Alex.’",
        "Share the onboarding memory with Alex.",
        "Share the Beta currency memory with Alex.",
        "Share the currency memory with Alex.",
        "Share that memory with Alex.",
    ] {
        assert!(!message(&service, prompt, share.clone()).await?, "{prompt}");
    }
    let visible = async || service.store.lock().await.notes.visible(alex).await;
    assert!(visible().await?.is_empty());
    let prompt = "Can you please share the Acme quoting currency memory with Alex?";
    assert!(message(&service, prompt, share.clone()).await?);
    assert_eq!(visible().await?[0].text.as_deref(), Some(ACME));
    assert!(!message(&service, prompt, share).await?);
    let revoke = json!({"action":"unshare","key":KEY,"expected_revision":2,"recipient":alex});
    for prompt in [
        "Stop sharing the Alex currency memory with Sales.",
        "Stop sharing the Beta currency memory with Alex.",
    ] {
        assert!(
            !message(&service, prompt, revoke.clone()).await?,
            "{prompt}"
        );
    }
    assert_eq!(visible().await?.len(), 1);
    assert!(
        message(
            &service,
            "Stop sharing the Acme currency memory with Alex.",
            revoke
        )
        .await?
    );
    assert!(visible().await?.is_empty());
    let reshare = json!({"action":"share","key":KEY,"expected_revision":3,"recipient":alex});
    assert!(
        message(
            &service,
            "Please share the quote preference with Alex.",
            reshare
        )
        .await?
    );
    let revoke = json!({"action":"unshare","key":KEY,"expected_revision":4,"recipient":alex});
    assert!(
        message(
            &service,
            "Revoke Alex’s access to the Acme currency memory.",
            revoke
        )
        .await?
    );
    assert!(visible().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn forget_cannot_be_redirected_to_another_note() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, _) = setup(dir.path()).await?;
    let forget = json!({"action":"forget","key":KEY,"expected_revision":1});
    for prompt in [
        "Delete the quote.",
        "Delete the saved quote.",
        "Forget the quote.",
        "Forget my onboarding memory.",
        "Forget the currency.",
        "Forget that memory.",
        "Forget my saved memory about the currency we use to quote Beta.",
    ] {
        assert!(
            !message(&service, prompt, forget.clone()).await?,
            "{prompt}"
        );
    }
    assert!(
        message(
            &service,
            "Forget my saved memory about the currency we use to quote Acme.",
            forget
        )
        .await?
    );
    let store = service.store.lock().await;
    assert!(
        store
            .notes
            .history(Agent::Chad, KEY)
            .await?
            .iter()
            .all(|revision| revision.note.text.is_none())
    );
    assert_eq!(store.notes.visible(Agent::Chad).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_recent_reference_only_identifies_the_immediately_preceding_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, alex) = setup(dir.path()).await?;
    let undo = json!({"action":"undo","key":KEY,"expected_revision":1});
    assert!(!message(&service, "Undo the invoice.", undo.clone()).await?);
    let prompt = "Undo that memory change.";
    let save = json!({"action":"save","key":"meetings","expected_revision":0,"text":"I prefer morning meetings.","excerpt":"I prefer morning meetings."});
    assert!(message(&service, "Remember that I prefer morning meetings.", save).await?);
    assert!(!message(&service, prompt, undo).await?);
    let undo = json!({"action":"undo","key":"meetings","expected_revision":1});
    assert!(!message(&service, prompt, undo).await?);
    let share = json!({"action":"share","key":KEY,"expected_revision":1,"recipient":alex});
    assert!(message(&service, "Share the Acme currency memory with Alex.", share).await?);
    let undo = json!({"action":"undo","key":KEY,"expected_revision":2});
    assert!(message(&service, prompt, undo).await?);
    let store = service.store.lock().await;
    assert!(store.notes.visible(alex).await?.is_empty());
    assert_eq!(store.notes.get("chad", KEY).await?.unwrap().revision, 3);
    Ok(())
}

#[tokio::test]
async fn the_model_cannot_supply_another_subject_or_an_unrelated_key() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (service, alex) = setup(dir.path()).await?;
    let mut store = service.store.lock().await;
    store
        .notes
        .set(
            "chad",
            "parcel-weight",
            0,
            Some("Parcels for Northwind weigh five pounds."),
        )
        .await?;
    store
        .notes
        .set(
            "chad",
            "travel-budget",
            0,
            Some("I prefer afternoon meetings."),
        )
        .await?;
    drop(store);
    let weight =
        json!({"action":"share","key":"parcel-weight","expected_revision":1,"recipient":alex});
    assert!(
        !message(
            &service,
            "Share Northwind's currency memory with Alex.",
            weight.clone()
        )
        .await?
    );
    assert!(
        !message(
            &service,
            "Share the Northwind currency memory with Alex.",
            weight
        )
        .await?
    );
    let share =
        json!({"action":"share","key":"travel-budget","expected_revision":1,"recipient":alex});
    assert!(
        !message(
            &service,
            "Share the travel budget memory with Alex.",
            share.clone()
        )
        .await?
    );
    let prompt = "Share my meeting preference with Alex.";
    for field in [
        json!({"reason":"preference"}),
        json!({"excerpt":"I prefer afternoon meetings."}),
        json!({"job":1}),
    ] {
        let mut bad = share.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(field.as_object().unwrap().clone());
        assert!(!message(&service, prompt, bad).await?);
    }
    assert!(message(&service, prompt, share).await?);
    let unshare =
        json!({"action":"unshare","key":"travel-budget","expected_revision":2,"recipient":alex});
    assert!(message(&service, "Stop sharing that memory with Alex.", unshare).await?);
    let forget = json!({"action":"forget","key":"travel-budget","expected_revision":3});
    assert!(message(&service, "Forget that memory.", forget.clone()).await?);
    assert!(!message(&service, "Forget that memory.", forget).await?);
    let store = service.store.lock().await;
    assert!(store.notes.visible(alex).await?.is_empty());
    assert!(
        store
            .notes
            .get("chad", "travel-budget")
            .await?
            .unwrap()
            .text
            .is_none()
    );
    Ok(())
}

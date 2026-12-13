use super::*;

const DECISION: &str = "We charge $500 for onboarding.";
const CHANGE: &str = "Actually, we're increasing it to $750.";
const RESULT: &str = "We charge $750 for onboarding.";

async fn capture(service: &Service, version: i64, enabled: bool) -> Result<()> {
    let value = service.handle(Request::MemoryOwner {
        agent: Agent::Chad, request: None,
        arguments: json!({"action":"capture","enabled":enabled,"expected_revision":version})
    }, None).await?;
    assert_eq!(value["enabled"], enabled);
    Ok(())
}

async fn message(service: &Service, text: &str, version: Option<i64>, call: Value) -> Result<bool> {
    send(service, text, 5, version, call).await
}

async fn send(
    service: &Service,
    text: &str,
    protocol: u8,
    version: Option<i64>,
    call: Value,
) -> Result<bool> {
    let request = serde_json::from_value(
        json!({"op":"submit","request":uuid::Uuid::new_v4().to_string(),
        "prompt":text,"agent":"chad","reminder_tools":true,
        "context":{"version":protocol,"capture_revision":version}}),
    )?;
    service.handle(request, None).await?;
    let mut store = service.store.lock().await;
    let job = store.ledger.claim().await?.unwrap();
    let (active, _cancel) = Active::start(job.id, store.ledger.context_revision(job.agent).await?);
    active.bind("chat", "turn");
    store.active.insert(job.agent, active);
    let saved = if call.is_null() {
        false
    } else {
        let first = service
            .memory_tool(&mut store, "chat", "turn", &call)
            .await?;
        let retry = service
            .memory_tool(&mut store, "chat", "turn", &call)
            .await?;
        assert_eq!(first, retry);
        first["ok"] == true
    };
    store.active.remove(&job.agent);
    store.ledger.finish(job.id, "complete", "Ready").await?;
    Ok(saved)
}

async fn setup(dir: &Path) -> Result<Arc<Service>> {
    seed(dir, DECISION).await
}

async fn seed(dir: &Path, original: &str) -> Result<Arc<Service>> {
    let service = test_service(dir).await?;
    capture(&service, 0, true).await?;
    assert!(
        message(
            &service,
            original,
            Some(1),
            json!({"action":"save","expected_revision":0,
        "key":"onboarding","reason":"business_rule","text":original,"excerpt":original})
        )
        .await?
    );
    Ok(service)
}

fn correct(text: &str, excerpt: &str, reason: &str) -> Value {
    json!({"action":"correct","key":"onboarding","expected_revision":1,
        "reason":reason,"text":text,"excerpt":excerpt})
}

#[tokio::test]
async fn an_adjacent_correction_keeps_the_subject_and_both_sources() -> Result<()> {
    for proposed in [CHANGE, RESULT] {
        let dir = tempfile::tempdir()?;
        let service = setup(dir.path()).await?;
        assert!(
            message(
                &service,
                CHANGE,
                Some(1),
                correct(proposed, CHANGE, "decision")
            )
            .await?
        );
        drop(service);
        let service = test_service(dir.path()).await?;
        let store = service.store.lock().await;
        let entries = store.notes.history(Agent::Chad, "onboarding").await?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].note.text.as_deref(), Some(RESULT));
        assert_eq!(entries[0].excerpt.as_deref(), Some(CHANGE));
        assert_eq!(entries[0].job, Some(2));
        assert_eq!(entries[1].excerpt.as_deref(), Some(DECISION));
        assert_eq!(entries[1].job, Some(1));
    }
    Ok(())
}

#[tokio::test]
async fn actually_does_not_bypass_consent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = setup(dir.path()).await?;
    capture(&service, 1, false).await?;
    let claim = "Actually, we charge $800 for onboarding.";
    assert!(!message(&service, claim, None, correct(claim, claim, "requested")).await?);
    Ok(())
}

#[tokio::test]
async fn unrelated_messages_and_unverified_text_cannot_change_an_amount() -> Result<()> {
    for (intervening, amount) in [(true, RESULT), (false, "We charge $750 for renewal.")] {
        let dir = tempfile::tempdir()?;
        let service = setup(dir.path()).await?;
        if intervening {
            message(&service, "Let's discuss other costs.", Some(1), Value::Null).await?;
        }
        assert!(
            !message(
                &service,
                CHANGE,
                Some(1),
                correct(amount, CHANGE, "business_rule")
            )
            .await?
        );
        let store = service.store.lock().await;
        assert_eq!(
            store
                .notes
                .get("chad", "onboarding")
                .await?
                .unwrap()
                .revision,
            1
        );
    }
    Ok(())
}

#[tokio::test]
async fn no_follow_up_across_a_history_boundary_or_without_a_grant() -> Result<()> {
    for protocol in [1, 5] {
        let dir = tempfile::tempdir()?;
        let service = setup(dir.path()).await?;
        if protocol == 5 {
            let store = service.store.lock().await;
            meeseeks::ledger::advance_history_floor(&store.profile.db, Agent::Chad, 1).await?;
        }
        assert!(
            !send(
                &service,
                CHANGE,
                protocol,
                Some(1),
                correct(CHANGE, CHANGE, "decision")
            )
            .await?
        );
        let store = service.store.lock().await;
        assert_eq!(
            store
                .notes
                .get("chad", "onboarding")
                .await?
                .unwrap()
                .text
                .as_deref(),
            Some(DECISION)
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_chat_price_change_cannot_replace_another_charge_or_customer() -> Result<()> {
    for (original, proposed) in [
        (DECISION, "Actually, we charge $750 for renewal."),
        (DECISION, "We charge €750 for onboarding."),
        (DECISION, "We're lowering the onboarding fee to $750."),
        (DECISION, "For Acme we charge $750 for onboarding."),
        ("We charge $500 for Acme onboarding.", RESULT),
        (
            "We charge $500 for onboarding for Client A.",
            "We charge $750 for onboarding for Client.",
        ),
        ("We charge $500 for Plan A.", "We charge $750 for Plan."),
        (
            "We charge $500 for Acme onboarding.",
            "We charge $750 for Beta onboarding.",
        ),
        (
            "We charge $500 for onboarding in Canada.",
            "We charge $750 for onboarding in Europe.",
        ),
        (
            "We charge $500 for onboarding billed annually.",
            "We charge $750 for onboarding billed monthly.",
        ),
        ("We charge $500 for onboarding.", "We prefer blue folders."),
    ] {
        let dir = tempfile::tempdir()?;
        let service = seed(dir.path(), original).await?;
        let reason = if proposed.contains("prefer") {
            "preference"
        } else {
            "business_rule"
        };
        assert!(
            !message(
                &service,
                proposed,
                Some(1),
                correct(proposed, proposed, reason)
            )
            .await?,
            "{original} => {proposed}"
        );
        capture(&service, 1, false).await?;
        let requested = proposed.strip_prefix("Actually, ").unwrap_or(proposed);
        let prompt = format!("Update my memory: {requested}");
        assert!(
            !message(
                &service,
                &prompt,
                None,
                correct(requested, requested, "requested")
            )
            .await?,
            "{original} => {prompt}"
        );
        let store = service.store.lock().await;
        assert_eq!(
            store
                .notes
                .get("chad", "onboarding")
                .await?
                .unwrap()
                .text
                .as_deref(),
            Some(original)
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_explicit_correction_preserves_the_customer_before_the_price() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let original = "For Acme we charge $500 for onboarding.";
    service
        .store
        .lock()
        .await
        .notes
        .set("chad", "onboarding", 0, Some(original))
        .await?;
    let updated = "For Acme we charge $750 for onboarding.";
    for (text, accepted) in [
        ("For Beta we charge $750 for onboarding.", false),
        (RESULT, false),
        (updated, true),
    ] {
        let prompt = format!("Remember that {text}");
        let call = correct(text, text, "requested");
        assert_eq!(
            send(&service, &prompt, 1, None, call).await?,
            accepted,
            "{text}"
        );
    }
    let store = service.store.lock().await;
    let saved = store.notes.get("chad", "onboarding").await?.unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.text.as_deref(), Some(updated));
    Ok(())
}

#[tokio::test]
async fn changing_a_price_cannot_keep_a_conflicting_verb() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let previous = "We're lowering the onboarding fee to $500.";
    let service = seed(dir.path(), previous).await?;
    assert!(
        !message(
            &service,
            CHANGE,
            Some(1),
            correct(CHANGE, CHANGE, "decision")
        )
        .await?
    );
    let store = service.store.lock().await;
    assert_eq!(
        store
            .notes
            .get("chad", "onboarding")
            .await?
            .unwrap()
            .text
            .as_deref(),
        Some(previous)
    );
    Ok(())
}

#[tokio::test]
async fn a_named_correction_keeps_the_same_service_and_customer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = seed(
        dir.path(),
        "We've decided to charge $500 for Acme onboarding.",
    )
    .await?;
    let updated = "Actually, we're increasing the Acme onboarding fee to $750.";
    assert!(
        message(
            &service,
            updated,
            Some(1),
            correct(updated, updated, "business_rule")
        )
        .await?
    );
    let store = service.store.lock().await;
    assert_eq!(
        store
            .notes
            .get("chad", "onboarding")
            .await?
            .unwrap()
            .text
            .as_deref(),
        Some(updated)
    );
    Ok(())
}

#[tokio::test]
async fn editing_a_quote_is_not_a_memory_instruction() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = setup(dir.path()).await?;
    capture(&service, 1, false).await?;
    for request in [
        "Update the quote for Acme to $750.",
        "Change the proposal to $750.",
        "Correct the price on the quote.",
    ] {
        assert!(
            !message(
                &service,
                request,
                None,
                correct(request, request, "requested")
            )
            .await?,
            "{request}"
        );
    }
    let edit = "Update my memory: We charge $750 for onboarding.";
    assert!(message(&service, edit, None, correct(RESULT, RESULT, "requested")).await?);
    let store = service.store.lock().await;
    assert_eq!(
        store
            .notes
            .get("chad", "onboarding")
            .await?
            .unwrap()
            .text
            .as_deref(),
        Some(RESULT)
    );
    Ok(())
}

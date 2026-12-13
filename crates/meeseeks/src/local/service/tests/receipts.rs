use super::*;
use std::os::unix::fs::PermissionsExt;

fn install() -> Value {
    json!({"action":"skill","expected_revision":0,
        "change":{"action":"install","id":"table-check","version":"1.0.0"}})
}

async fn check_retry(service: &Service, action: &Value) -> Result<()> {
    let call = async |args: &Value| service.library_tool("chat", "turn", args).await;
    let before = service.store.lock().await.context_settings()?.revision;
    let receipt = call(action).await?;
    assert_eq!(receipt["ok"], true);
    assert!(
        service
            .library_tool("chat", "different", action)
            .await
            .is_err()
    );
    let mut other = action.clone();
    other["expected_revision"] = json!(action["expected_revision"].as_i64().unwrap() + 1);
    assert!(call(&other).await.is_err());
    assert!(call(&json!({"action":"list"})).await.is_err());
    assert_eq!(call(action).await?, receipt);
    assert_eq!(
        service.store.lock().await.context_settings()?.revision,
        before + 1
    );
    Ok(())
}

#[tokio::test]
async fn exact_skill_receipt_survives_a_lost_reply_in_this_turn_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let before = service.store.lock().await.context_settings()?.revision;
    let grant = json!({"version":4,"roster_revision":1,"capability_revision":before});
    let cancel = active_owner(&service, "Install table check.", 2, grant).await?;
    check_retry(&service, &install()).await?;
    drop(cancel);
    assert!(
        service
            .library_tool("chat", "turn", &install())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_stale_turn_cannot_make_a_first_write_with_a_new_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let before = service.store.lock().await.context_settings()?.revision;
    let grant = json!({"version":4,"roster_revision":1,"capability_revision":before});
    let _cancel = active_owner(&service, "Install table check.", 2, grant).await?;
    let owner: Request = serde_json::from_value(json!({
        "op":"library_owner","request":"other","operation":{"kind":"skill","expected_revision":0,
        "change":{"action":"install","id":"decision-brief","version":"1.0.0"}}
    }))?;
    service.handle(owner, None).await?;
    let mut attempt = install();
    attempt["expected_revision"] = json!(1);
    assert!(
        service
            .library_tool("chat", "turn", &attempt)
            .await
            .is_err()
    );
    assert_eq!(service.store.lock().await.library.revision(), 1);
    Ok(())
}

#[tokio::test]
async fn exact_connection_receipt_survives_only_while_the_policy_is_current() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let feeds = tempfile::tempdir()?;
    let root = feeds.path().canonicalize()?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let policy = root.join("approvals.json");
    fs::write(
        &policy,
        json!({"revision":1,"feeds":[
            {"id":"prices","label":"Prices","agents":["chad"],"source":"file"}
        ]})
        .to_string(),
    )?;
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o600))?;
    let mut store = service.store.lock().await;
    store.library = library::Library::open(&store.profile, Some(root)).await?;
    let grant = json!({"version":4,"roster_revision":1,
        "capability_revision":store.context_settings()?.revision});
    drop(store);
    let _cancel = active_owner(
        &service,
        "Disable the prices connection for Chad.",
        2,
        grant,
    )
    .await?;
    let action = json!({"action":"connection","expected_revision":1,
        "change":{"agent":"chad","id":"prices","enabled":false}});
    check_retry(&service, &action).await?;
    fs::write(policy, r#"{"revision":2,"feeds":[]}"#)?;
    assert!(service.library_tool("chat", "turn", &action).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_lost_reply_cannot_outlive_pairing_or_the_main_role() -> Result<()> {
    use meeseeks_device::roster::Action;
    for revoke in [true, false] {
        let dir = tempfile::tempdir()?;
        let service = test_service(dir.path()).await?;
        let mut store = service.store.lock().await;
        let device = "a".repeat(64);
        store.devices.pair(&device).await?;
        let create = Action::Create {
            name: "Alex".into(),
            role: "Buyer".into(),
            soul: "Review quotes.".into(),
        };
        let (alex, _) = store.edit("alex", 1, &create, None).await?;
        let request = Request::submission_with_agent_tools(
            Agent::Chad,
            "install".into(),
            "Install table check.".into(),
            None,
        )
        .with_context(store.context_settings()?.grant(Agent::Chad).unwrap())
        .with_delegation(&store.roster);
        drop(store);
        service
            .handle(
                request,
                Some(gateway::DeviceCall {
                    id: &device,
                    roster: true,
                    context: true,
                }),
            )
            .await?;
        let mut store = service.store.lock().await;
        let job = store.ledger.claim().await?.unwrap();
        let (active, _cancel) =
            Active::start(job.id, store.ledger.context_revision(job.agent).await?);
        active.bind("chat", "turn");
        store.active.insert(job.agent, active);
        drop(store);
        let call = async || service.library_tool("chat", "turn", &install()).await;
        let receipt = call().await?;
        assert_eq!(receipt["ok"], true);
        assert_eq!(call().await?, receipt);
        let mut store = service.store.lock().await;
        if revoke {
            store.revoke(&device).await?;
        } else {
            store
                .edit(
                    "main",
                    alex.revision,
                    &Action::SetMain { id: alex.agent },
                    None,
                )
                .await?;
        }
        drop(store);
        assert!(call().await.is_err());
    }
    Ok(())
}

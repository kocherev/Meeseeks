mod agent_requests;
mod corrections;
mod receipts;
mod subjects;

use super::*;

pub(super) async fn test_service(home: &Path) -> Result<Arc<Service>> {
    let profile = Profile::open(&home.canonicalize()?).await?;
    let db = &profile.db;
    Ok(Arc::new(Service {
        scripts: Default::default(),
        hindsight: None,
        indexing: Default::default(),
        endpoint: None,
        store: Mutex::new(Store {
            roster: profile.registry.snapshot().await?,
            ledger: Ledger::open(db.clone()).await?,
            library: library::Library::open(&profile, None).await?,
            computer: computer::Computer::open(db.clone()).await?,
            workers: Default::default(),
            policies: Default::default(),
            notes: Notebook::open(db.clone()).await?,
            invitations: invitations::Invitations::open(db.clone()).await?,
            devices: Devices::open(db.clone()).await?,
            push: push::Outbox::open(db.clone(), true).await?,
            profile,
            active: Default::default(),
            stopping: None,
        }),
        roster_changed: Default::default(),
        reminders: Notify::new(),
        changed: watch::channel(()).0,
        device_waiters: tokio::sync::Semaphore::new(gateway::MAX_WAITERS),
    }))
}

#[tokio::test]
async fn new_grants_see_a_replaced_computer_before_the_first_tool_call() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let db = service.store.lock().await.profile.db.clone();
    let initial = service.store.lock().await.context_settings()?.revision;
    // Simulate an installation change recorded since Core last read the socket.
    let replace = || db.execute("UPDATE computer_installation SET revision=revision+1", ());
    replace().await?;
    let page = service
        .handle(
            serde_json::from_value(json!({"op":"updates","after":0,"follow":false}))?,
            None,
        )
        .await?;
    assert_eq!(page["context"]["revision"], initial + 1);
    replace().await?;
    let settings = service
        .handle(
            Request::MemoryOwner {
                agent: Agent::Chad,
                request: None,
                arguments: json!({"action":"settings"}),
            },
            None,
        )
        .await?;
    assert_eq!(settings["context_revision"], initial + 2);
    replace().await?;
    for (request, revision, expected) in [
        ("old", initial + 2, None),
        ("fresh", initial + 3, Some(initial + 3)),
    ] {
        let submit = serde_json::from_value(
            json!({"op":"submit","request":request,"prompt":"Check the file","agent":"chad","reminder_tools":true,
            "context":{"version":5,"capability_revision":revision}}),
        )?;
        service.handle(submit, None).await?;
        let mut store = service.store.lock().await;
        let job = store.ledger.claim().await?.unwrap();
        let (_, grant) = store.ledger.context_origin(job.id).await?;
        assert_eq!(grant.capability_revision, expected);
        store.ledger.finish(job.id, "complete", "Tested").await?;
    }
    Ok(())
}

const CREATE: &str = "Create Alex with the Quote Comparison skill.";

fn creation() -> Value {
    json!({"action":"create","expected_revision":1,"name":"Alex","role":"Supplier research",
    "soul":"Compare supplied quotes.","initial_skill":{
        "id":"quote-comparison","version":"1.0.0","expected_revision":0
    }})
}

async fn active_owner(
    service: &Service,
    prompt: &str,
    tools: u8,
    grant: Value,
) -> Result<watch::Receiver<bool>> {
    let submit = serde_json::from_value(json!({"op":"submit","request":"create","prompt":prompt,
        "agent":"chad","reminder_tools":true,"agent_tools":tools,"context":grant}))?;
    service.handle(submit, None).await?;
    let mut store = service.store.lock().await;
    let job = store.ledger.claim().await?.unwrap();
    let (active, cancel) = Active::start(job.id, store.ledger.context_revision(job.agent).await?);
    active.bind("chat", "turn");
    store.active.insert(job.agent, active);
    Ok(cancel)
}

fn agents(arguments: Value) -> Request {
    Request::AgentTool {
        thread: "chat".into(),
        turn: "turn".into(),
        arguments,
    }
}

#[tokio::test]
async fn starter_skill_commits_both_revisions_and_replays_the_same_receipts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let before = service.store.lock().await.context_settings()?.revision;
    let grant = json!({"version":4,"roster_revision":1,"capability_revision":before});
    let _cancel = active_owner(&service, CREATE, 2, grant).await?;
    let result = service.handle(agents(creation()), None).await?;
    assert_eq!(result["ok"], true, "{result}");
    let data: Value = serde_json::from_str(result["message"].as_str().unwrap())?;
    let agent = &data["receipt"]["agent"];
    assert_eq!(data["receipt"]["revision"], 2);
    assert_eq!(data["initial_skill"]["agent"], *agent);
    assert_eq!(data["initial_skill"]["actor"], "chad");
    assert_eq!(data["initial_skill"]["revision"], 1);
    assert_eq!(data["initial_skill"]["group"], "General");
    assert_eq!(service.handle(agents(creation()), None).await?, result);
    let mut different = creation();
    different["soul"] = json!("Change the saved role.");
    assert_eq!(service.handle(agents(different), None).await?["ok"], false);
    let store = service.store.lock().await;
    assert_eq!(store.context_settings()?.revision, before + 2);
    assert_eq!(store.roster.agents.len(), 2);
    assert_eq!(store.roster.agents[1].id.id(), agent.as_str().unwrap());
    assert_eq!(
        store
            .ledger
            .library_sources()
            .await?
            .get(&Agent::Chad)
            .map(Vec::as_slice),
        Some([meeseeks::ledger::LibrarySource::Management].as_slice())
    );
    Ok(())
}

#[tokio::test]
async fn starter_skill_cannot_fall_back_to_plain_creation_or_borrow_a_later_grant() -> Result<()> {
    for (version, tools, stale) in [(3, 2, false), (4, 1, false), (4, 2, true), (4, 2, false)] {
        let dir = tempfile::tempdir()?;
        let service = test_service(dir.path()).await?;
        let before = service.store.lock().await.context_settings()?.revision;
        let mut grant = json!({"version":version});
        if tools == 2 {
            grant["roster_revision"] = json!(1);
        }
        if version >= 4 {
            grant["capability_revision"] = json!(before);
        }
        let _cancel = active_owner(&service, CREATE, tools, grant).await?;
        if stale {
            // The grant was valid at enqueue. The computer changed before the tool ran.
            let db = service.store.lock().await.profile.db.clone();
            db.execute("UPDATE computer_installation SET revision=revision+1", ())
                .await?;
        }
        let mut plain = creation();
        plain.as_object_mut().unwrap().remove("initial_skill");
        assert_eq!(service.handle(agents(plain), None).await?["ok"], false);
        if version == 4 && tools == 2 && !stale {
            for field in [
                Value::Null,
                json!([]),
                json!({"id":"shipping","version":"1.0.0","expected_revision":0}),
                json!({"id":"quote-comparison","version":"1.0.0","expected_revision":1}),
                json!({"id":"quote-comparison","version":"1.0.0","expected_revision":0,"agent":"chad"}),
            ] {
                let mut bad = creation();
                bad["initial_skill"] = field;
                assert_eq!(service.handle(agents(bad), None).await?["ok"], false);
            }
        } else {
            assert!(
                !service
                    .handle(agents(creation()), None)
                    .await
                    .is_ok_and(|reply| reply["ok"] == true)
            );
        }
        let store = service.store.lock().await;
        assert_eq!(store.profile.registry.snapshot().await?.revision, 1);
        assert_eq!(store.library.revision(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn starter_skill_counts_toward_the_same_library_call_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let pin = service.store.lock().await.context_settings()?.revision;
    let grant = json!({"version":4,"roster_revision":1,"capability_revision":pin});
    let _cancel = active_owner(&service, CREATE, 2, grant).await?;
    for _ in 0..12 {
        let list = Request::LibraryTool {
            thread: "chat".into(),
            turn: "turn".into(),
            arguments: json!({"action":"catalog"}),
        };
        assert_eq!(service.handle(list, None).await?["ok"], true);
    }
    assert!(
        !service
            .handle(agents(creation()), None)
            .await
            .is_ok_and(|reply| reply["ok"] == true)
    );
    assert_eq!(service.store.lock().await.roster.revision, 1);
    Ok(())
}

#[tokio::test]
async fn legacy_agent_chat_can_still_create_a_role_without_a_starter_skill() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let _cancel = active_owner(
        &service,
        "Create Alex to compare supplier quotes.",
        1,
        Value::Null,
    )
    .await?;
    let mut plain = creation();
    plain.as_object_mut().unwrap().remove("initial_skill");
    let result = service.handle(agents(plain), None).await?;
    assert_eq!(result["ok"], true, "{result}");
    let data: Value = serde_json::from_str(result["message"].as_str().unwrap())?;
    assert!(data.get("initial_skill").is_none());
    assert_eq!(data["profile"]["name"], "Alex");
    let store = service.store.lock().await;
    assert_eq!(store.profile.registry.snapshot().await?.revision, 2);
    assert_eq!(store.library.revision(), 0);
    Ok(())
}

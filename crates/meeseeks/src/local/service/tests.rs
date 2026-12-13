use super::*;
mod corrections;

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

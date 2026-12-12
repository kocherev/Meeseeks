use super::*;

async fn blocked_drafts() -> Result<(tempfile::TempDir, Device)> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    {
        let device = Device::open(&dir).await?;
        device.draft("First").await?;
        device.remember_agents(&Agent::ALL).await?;
    }
    {
        let db = turso::Builder::new_local(dir.join("cache.db").to_str().unwrap())
            .build()
            .await?;
        db.connect()?
            .execute_batch(
                "CREATE TRIGGER full BEFORE UPDATE OF draft ON agents
             WHEN NEW.draft IN ('Second', 'Latest') OR (NEW.draft='' AND OLD.draft='Removed by the user') BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .await?;
    }
    let device = Device::open(&dir).await?;
    Ok((home, device))
}

#[tokio::test]
async fn a_revoked_device_recovers_the_newest_draft_even_if_storage_failed() -> Result<()> {
    let (home, device) = blocked_drafts().await?;
    device
        .draft_for(Agent::Sales, "Removed by the user")
        .await?;
    let mut state = Conversation::open(&device).await?;
    state.next = Instant::now() + Duration::from_secs(30);
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(Command::Draft("Second".into()))?;
    tx.send(Command::Draft("Latest".into()))?;
    tx.send(Command::Select(Agent::Sales))?;
    tx.send(Command::Draft(String::new()))?;
    drop(tx);
    state.listen(&device, &mut rx, &|_| {}).await?;
    assert!(device.retire(state.unsaved).await?);
    let archive = fs::read_dir(home.path())?
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("unsent-"))
        .unwrap()
        .path();
    assert_eq!(fs::read_to_string(archive.join("draft.txt"))?, "Latest");
    assert!(!archive.join("draft-sales.txt").exists());
    Ok(())
}

#[tokio::test]
async fn a_draft_write_failure_is_local_and_the_last_saved_copy_survives() -> Result<()> {
    let (_home, device) = blocked_drafts().await?;
    let mut state = Conversation::open(&device).await?;
    state.view.connected = true;
    state.next = Instant::now() + Duration::from_secs(30);
    let (tx, mut rx) = mpsc::unbounded_channel();
    tx.send(Command::Draft("Second".into()))?;
    tx.send(Command::Select(Agent::Sales))?;
    tx.send(Command::Select(Agent::Chad))?;
    tx.send(Command::SaveDraft("Second".into()))?;
    tx.send(Command::SaveDraft("Third".into()))?;
    drop(tx);
    let (report, results) = std::sync::mpsc::channel();
    state
        .listen(&device, &mut rx, &move |view| report.send(view).unwrap())
        .await?;
    let views: Vec<_> = results.try_iter().collect();
    assert!(
        views[0].connected,
        "A storage failure was reported as offline"
    );
    assert_eq!(views[0].draft, "First");
    assert!(views[0].draft_unsaved);
    assert_eq!(views[1].agent, Agent::Sales);
    assert!(!views[1].draft_unsaved);
    assert!(views[2].draft_unsaved);
    assert_eq!(views[3].notice, Some(Notice::DraftSaveFailed));
    assert_eq!(views[4].draft, "Third");
    assert!(!views[4].draft_unsaved && views[4].notice.is_none());
    assert_eq!(device.read_draft(Agent::Chad).await?, "Third");
    save_draft(
        &device,
        &mut state.view,
        &mut state.unsaved,
        "Second".into(),
    )
    .await;
    state.enqueue(&device, "Second".into(), None).await;
    assert!(state.view.send_failed && state.view.draft_unsaved);
    assert!(device.pending(crate::Commands::ALL).await?.is_none());
    state.enqueue(&device, "Fourth".into(), None).await;
    assert!(!state.view.draft_unsaved);
    assert_eq!(device.read_draft(Agent::Chad).await?, "");
    assert_eq!(device.timeline(1).await?[0].prompt, "Fourth");
    Ok(())
}

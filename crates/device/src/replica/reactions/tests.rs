use super::*;
use crate::{pairing, reactions::Reaction, read_private};
use std::fs;
use uuid::Uuid;

fn edit(side: Side, reaction: Option<Reaction>) -> Edit {
    Edit {
        operation: Uuid::new_v4().to_string(),
        request: "a".into(),
        side,
        reaction,
    }
}

async fn turn(device: &Device) -> Result<Message> {
    let mut turns: Vec<Message> = device
        .timeline(1)
        .await?
        .into_iter()
        .map(Message::from)
        .collect();
    device.load_reactions(&mut turns).await?;
    Ok(turns.pop().unwrap())
}

#[tokio::test]
async fn pending_edits_overlay_existing_history_and_survive_revision_gaps() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    {
        let db = turso::Builder::new_local(dir.join("cache.db").to_str().unwrap())
            .build()
            .await?;
        db.connect()?
            .execute_batch(
                r#"CREATE TABLE inbox(seq INTEGER PRIMARY KEY,job INTEGER,status TEXT,result TEXT);
               INSERT INTO inbox VALUES(9,3,'complete',
                 '{"id":3,"request":"a","prompt":"Prompt","status":"complete","output":"Answer"}');
               CREATE TABLE settings(id INTEGER PRIMARY KEY,draft TEXT,alerts INTEGER);
               INSERT INTO settings VALUES(1,'Draft',1);"#,
            )
            .await?;
    }
    let first = edit(Side::User, Some(Reaction::Up));
    let later = edit(Side::User, Some(Reaction::Down));
    let other = edit(Side::Chad, Some(Reaction::Laugh));
    let clear = edit(Side::Chad, None);
    {
        let device = Device::open(&dir).await?;
        assert_eq!(device.preferences().await?, ("Draft".to_owned(), true));
        device.queue_reaction(&first).await?;
        device.queue_reaction(&later).await?;
        assert_eq!(device.pending_reaction().await?, Some(first.clone()));
        device.confirm_reaction(&first).await?;
        assert_eq!(device.pending_reaction().await?, Some(later.clone()));
    }
    let device = Device::open(&dir).await?;
    assert_eq!(turn(&device).await?.reactions.user, Some(Reaction::Down));
    let first = Revision {
        seq: 1,
        edit: first,
    };
    let second = Revision {
        seq: 2,
        edit: other,
    };
    let third = Revision {
        seq: 3,
        edit: later,
    };
    let fourth = Revision {
        seq: 4,
        edit: clear,
    };
    device
        .apply_reactions(vec![first.clone(), second.clone()])
        .await?;
    let shown = turn(&device).await?;
    assert_eq!(shown.reactions.user, Some(Reaction::Down));
    assert_eq!(shown.reactions.chad, Some(Reaction::Laugh));
    assert!(
        device
            .apply_reactions(vec![
                third.clone(),
                Revision {
                    seq: 5,
                    edit: fourth.edit.clone()
                }
            ])
            .await
            .is_err()
    );
    assert_eq!(device.reaction_cursor().await?, 2);
    assert!(device.pending_reaction().await?.is_some());
    device
        .apply_reactions(vec![first, second, third, fourth])
        .await?;
    assert_eq!(device.reaction_cursor().await?, 4);
    assert!(device.pending_reaction().await?.is_none());
    let shown = turn(&device).await?;
    assert_eq!(shown.reactions.user, Some(Reaction::Down));
    assert_eq!(shown.reactions.chad, None);
    assert_eq!(shown.output, "Answer");
    assert_eq!(device.cursor().await?, 9);
    Ok(())
}

#[tokio::test]
async fn revocation_keeps_unsent_edits_out_of_the_next_pairing() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("device");
    pairing::local(&dir, home.path())?;
    let device = Device::open(&dir).await?;
    let pending = edit(Side::User, Some(Reaction::Heart));
    device.queue_reaction(&pending).await?;
    assert!(
        device
            .request_logout()
            .await
            .unwrap_err()
            .to_string()
            .contains("unsent")
    );
    assert!(device.retire(Default::default()).await?);
    let recovery = fs::read_dir(home.path())?
        .flatten()
        .find(|f| f.file_name().to_string_lossy().starts_with("unsent-"))
        .unwrap();
    assert_eq!(
        read_private::<Edit>(&recovery.path().join("reaction-1.json"))?,
        pending
    );
    // The session prepares a fresh pairing only after the old directory is empty.
    assert!(fs::read_dir(&dir)?.next().is_none());
    fs::remove_dir(&dir)?;
    pairing::local(&dir, home.path())?;
    let fresh = Device::open(&dir).await?;
    assert!(fresh.pending_reaction().await?.is_none());
    Ok(())
}

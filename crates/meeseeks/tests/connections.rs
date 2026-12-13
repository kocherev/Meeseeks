#![cfg(unix)]
use anyhow::Result;
use meeseeks::{
    connections::{Action, Actor, Connections},
    roster::{ProfileSeed, Registry},
};
use meeseeks_device::{
    AgentId::{Chad, Sales},
    roster::Action as Profile,
};
use serde_json::{Value, json};
use std::{
    fs::{self, Permissions},
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turso::{Builder, Database};

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir_in("/tmp")?;
        let dir = temp.path().canonicalize()?;
        let root = dir.join("external");
        let home = dir.join("profile");
        for path in [&root, &home] {
            fs::create_dir(path)?;
            fs::set_permissions(path, Permissions::from_mode(0o700))?;
        }
        Ok(Self {
            _temp: temp,
            root,
            home,
        })
    }

    async fn db(&self) -> Result<Database> {
        let path = self.home.join("profile.db");
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
        Ok(db)
    }

    async fn open(&self, db: &Database) -> Result<Connections> {
        Connections::open(db.connect()?, Some(self.root.clone()), &self.home).await
    }

    fn put(&self, file: &str, value: Value) -> Result<()> {
        write_atomic(&self.root.join(file), &serde_json::to_vec(&value)?)
    }

    fn approve(&self, revision: i64, source: &str) -> Result<()> {
        self.put("approvals.json", policy(revision, source))
    }

    fn prices(&self, price: &str) -> Result<()> {
        self.put("prices.json", sample(price))
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.as_file()
        .set_permissions(Permissions::from_mode(0o600))?;
    tmp.write_all(data)?;
    tmp.persist(path)?;
    Ok(())
}

fn policy(revision: i64, source: &str) -> Value {
    json!({"revision": revision,"feeds":[
        {"id":"prices","label":"Approved prices","agents":["sales"],"source":source},
        {"id":"meetings","label":"Team calendar","agents":["chad"],"source":"file"}
    ]})
}

fn sample(price: &str) -> Value {
    json!({"as_of_ms": 1760000000000i64,"records":[
        {"key":"A1","title":"Blue widget","value":price},
        {"key":"B2","title":"Green widget","value":"USD 20 per box"}
    ]})
}

fn toggle(enabled: bool) -> Action {
    Action {
        agent: Sales,
        id: "prices".into(),
        enabled,
    }
}

#[tokio::test]
async fn approved_feeds_default_on_and_search_only_current_scoped_records() -> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    let disabled = Connections::open(db.connect()?, None, &f.home).await?;
    assert!(disabled.access(Sales).await?.feeds.is_empty());
    f.approve(1, "file")?;
    let store = f.open(&db).await?;
    let sales = store.access(Sales).await?;
    let chad = store.access(Chad).await?;
    assert_eq!(sales.capabilities(), ["lookup.prices"]);
    assert_eq!(chad.capabilities(), ["lookup.meetings"]);
    assert_ne!(sales.generation, chad.generation);
    assert!(
        store
            .lookup(Sales, &sales.generation, "prices", "blue")
            .await
            .is_err()
    );
    f.prices("USD 12 per box")?;
    for id in [
        "Prices",
        "prices.json",
        "../prices",
        "meetings",
        "prices/..",
        "%00",
    ] {
        assert!(
            store
                .lookup(Sales, &sales.generation, id, "A1")
                .await
                .is_err()
        );
    }
    assert!(
        store
            .lookup(Chad, &sales.generation, "prices", "A1")
            .await
            .is_err()
    );
    assert!(
        store
            .lookup(Sales, &chad.generation, "prices", "A1")
            .await
            .is_err()
    );
    let result = store
        .lookup(Sales, &sales.generation, "prices", "USD BLUE")
        .await?;
    assert_eq!(result.source, sales.feeds[0]);
    assert_eq!(result.as_of_ms, 1760000000000);
    assert_eq!(result.records.len(), 1);
    assert_eq!(result.records[0].value, "USD 12 per box");
    assert!(!result.truncated);
    f.prices("USD 14 per box")?;
    let result = store
        .lookup(Sales, &sales.generation, "prices", "a1")
        .await?;
    assert_eq!(result.records[0].value, "USD 14 per box");
    assert!(
        store
            .lookup(Sales, &sales.generation, "prices", "unavailable")
            .await?
            .records
            .is_empty()
    );
    for output in [
        serde_json::to_string(&sales)?,
        serde_json::to_string(&result)?,
    ] {
        for hidden in [
            "meetings",
            "Team calendar",
            "external",
            "prices.json",
            "agents",
            "file",
            "/tmp",
        ] {
            assert!(!output.contains(hidden));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_toggle_never_expands_access_and_off_on_expires_queued_and_pending_reads() -> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "file")?;
    f.prices("USD 12 per box")?;
    let actor = Actor::Main(Chad);
    let mut store = f.open(&db).await?;
    let sales = store.access(Sales).await?;
    let chad = store.access(Chad).await?;
    let snapshot = store.snapshot(actor).await?;
    assert_eq!(snapshot.approval_revision, 1);
    assert_eq!(snapshot.approvals.len(), 2);
    assert!(snapshot.approvals.iter().all(|item| item.enabled));
    let rev = snapshot.revision;
    let pending = store
        .prepare(Sales, &sales.generation, "prices", "a1")
        .await?;
    assert!(store.snapshot(Actor::Main(Sales)).await.is_err());
    let extra = Action {
        agent: Chad,
        ..toggle(true)
    };
    assert!(store.apply(actor, "add", rev, &extra).await.is_err());
    assert!(
        store
            .apply(Actor::Main(Sales), "off", rev, &toggle(false))
            .await
            .is_err()
    );
    let off = store.apply(actor, "off", rev, &toggle(false)).await?;
    assert_eq!(off.actor, Some(Chad));
    assert!(!off.enabled);
    assert!(store.access(Sales).await?.feeds.is_empty());
    assert!(store.apply(actor, "off", rev, &toggle(true)).await.is_err());
    assert!(store.apply(actor, "on", rev, &toggle(true)).await.is_err());
    let on = store
        .apply(Actor::Owner, "on", off.revision, &toggle(true))
        .await?;
    assert_eq!(store.apply(actor, "off", rev, &toggle(false)).await?, off);
    assert_eq!(store.audit(actor, 10).await?, [on, off]);
    assert!(store.finish(pending.read().await?).await.is_err());
    assert!(
        store
            .lookup(Sales, &sales.generation, "prices", "a1")
            .await
            .is_err()
    );
    let fresh = store.access(Sales).await?;
    assert_ne!(sales.generation, fresh.generation);
    assert_eq!(store.access(Chad).await?, chad);
    assert_eq!(
        store
            .lookup(Sales, &fresh.generation, "prices", "blue")
            .await?
            .records
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn outages_revisions_and_restarts_cannot_restore_expired_access() -> Result<()> {
    let f = Fixture::new()?;
    f.approve(8, "file")?;
    f.prices("USD 15")?;
    let previous;
    let owner = Actor::Owner;
    let receipt;
    let rev;
    {
        let db = f.db().await?;
        let mut store = f.open(&db).await?;
        previous = store.access(Sales).await?;
        rev = store.snapshot(owner).await?.revision;
        receipt = store.apply(owner, "off", rev, &toggle(false)).await?;
        f.put("approvals.json", json!({"revision":9,"feeds":[]}))?;
        assert!(store.access(Sales).await?.feeds.is_empty());
        assert!(
            store
                .apply(owner, "stale", receipt.revision, &toggle(true))
                .await
                .is_err()
        );
    }
    let db = f.db().await?;
    let mut store = f.open(&db).await?;
    f.approve(8, "file")?;
    assert!(store.access(Sales).await.is_err());
    f.approve(9, "file")?;
    assert!(store.access(Sales).await.is_err());
    f.approve(10, "file")?;
    assert!(store.access(Sales).await?.feeds.is_empty());
    assert_eq!(
        store.apply(owner, "off", rev, &toggle(false)).await?,
        receipt
    );
    let now = store.snapshot(owner).await?.revision;
    store.apply(owner, "on", now, &toggle(true)).await?;
    let refreshed = store.access(Sales).await?;
    assert_ne!(previous.generation, refreshed.generation);
    let saved = store
        .prepare(Sales, &refreshed.generation, "prices", "a1")
        .await?
        .read()
        .await?;
    fs::remove_file(f.root.join("approvals.json"))?;
    assert!(store.access(Sales).await.is_err());
    f.approve(10, "file")?;
    assert!(store.finish(saved).await.is_err());
    let recovered = store.access(Sales).await?;
    assert_ne!(recovered.generation, refreshed.generation);
    assert_eq!(
        store
            .lookup(Sales, &recovered.generation, "prices", "a1")
            .await?
            .records[0]
            .value,
        "USD 15"
    );
    Ok(())
}

fn listener(f: &Fixture) -> Result<tokio::net::UnixListener> {
    let path = f.root.join("prices.sock");
    let bridge = tokio::net::UnixListener::bind(&path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(bridge)
}

#[tokio::test]
async fn a_private_bridge_receives_no_input_and_revocation_during_a_read_discards_data()
-> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "bridge")?;
    let bridge = listener(&f)?;
    let mut store = f.open(&db).await?;
    let access = store.access(Sales).await?;
    let actor = Actor::Main(Chad);
    let rev = store.snapshot(actor).await?.revision;
    for revoke in [false, true] {
        let pending = store
            .prepare(Sales, &access.generation, "prices", "blue widget")
            .await?;
        let task = tokio::spawn(pending.read());
        let (mut socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(2), bridge.accept()).await??;
        let mut received = Vec::new();
        socket.read_to_end(&mut received).await?;
        assert!(received.is_empty());
        if revoke {
            store.apply(actor, "stop", rev, &toggle(false)).await?;
        }
        socket
            .write_all(format!("{}\n", sample("USD 24 per box")).as_bytes())
            .await?;
        socket.shutdown().await?;
        let result = store.finish(task.await??).await;
        if revoke {
            assert!(result.is_err());
        } else {
            assert_eq!(result?.records[0].value, "USD 24 per box");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_stalled_bridge_cannot_hold_the_store_or_block_a_following_lookup() -> Result<()> {
    use tokio::time::{Duration, timeout};
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "bridge")?;
    let bridge = listener(&f)?;
    let store = f.open(&db).await?;
    let access = store.access(Sales).await?;
    let pending = store
        .prepare(Sales, &access.generation, "prices", "A1")
        .await?;
    let task = tokio::spawn(pending.read());
    let (_stalled, _) = timeout(Duration::from_secs(2), bridge.accept()).await??;
    assert_eq!(store.access(Sales).await?, access);
    assert!(timeout(Duration::from_secs(3), task).await??.is_err());
    let lookup = store.lookup(Sales, &access.generation, "prices", "A1");
    let fresh = async {
        let (mut socket, _) = bridge.accept().await?;
        socket
            .write_all(format!("{}\n", sample("USD 13")).as_bytes())
            .await?;
        Ok::<_, anyhow::Error>(())
    };
    let (result, ()) = timeout(Duration::from_secs(3), async {
        tokio::try_join!(lookup, fresh)
    })
    .await??;
    assert_eq!(result.records[0].value, "USD 13");
    Ok(())
}

#[tokio::test]
async fn changing_the_main_agent_or_archiving_an_agent_takes_effect_immediately() -> Result<()> {
    use meeseeks::ledger::Ledger;
    let f = Fixture::new()?;
    let db = f.db().await?;
    Ledger::open(db.connect()?).await?;
    let mut registry = Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
    let alex = registry
        .apply(
            "create",
            1,
            &Profile::Create {
                name: "Alex".into(),
                role: "Purchasing".into(),
                soul: "Compare prices.".into(),
            },
        )
        .await?
        .agent;
    let mut config = policy(1, "file");
    config["feeds"][0]["agents"] = json!([alex, "sales"]);
    f.put("approvals.json", config)?;
    f.prices("USD 15")?;
    let mut store = f.open(&db).await?;
    let actor = Actor::Main(Chad);
    let rev = store.snapshot(actor).await?.revision;
    let off = store.apply(actor, "off", rev, &toggle(false)).await?;
    let pin = store.access(alex).await?;
    let read = store
        .prepare(alex, &pin.generation, "prices", "A1")
        .await?
        .read()
        .await?;
    registry
        .apply("transfer", 2, &Profile::SetMain { id: Sales })
        .await?;
    assert!(store.snapshot(actor).await.is_err());
    assert!(store.audit(actor, 1).await.is_err());
    assert!(
        store
            .apply(actor, "off", rev, &toggle(false))
            .await
            .is_err()
    );
    assert_eq!(store.audit(Actor::Main(Sales), 1).await?, [off]);
    registry
        .apply("archive", 3, &Profile::Archive { id: alex })
        .await?;
    assert!(store.access(alex).await.is_err());
    let snapshot = store.snapshot(Actor::Main(Sales)).await?;
    assert!(!snapshot.approvals.iter().any(|a| a.agent == alex));
    assert!(
        store
            .apply(
                Actor::Owner,
                "disable-archived",
                snapshot.revision,
                &Action {
                    agent: alex,
                    ..toggle(false)
                }
            )
            .await
            .is_err()
    );
    registry
        .apply("restore", 4, &Profile::Restore { id: alex })
        .await?;
    assert!(store.finish(read).await.is_err());
    assert_ne!(store.access(alex).await?.generation, pin.generation);
    Ok(())
}

#[tokio::test]
async fn a_failed_receipt_rolls_back_switch_and_revision_and_competing_changes_serialize()
-> Result<()> {
    let f = Fixture::new()?;
    f.approve(1, "file")?;
    let db = f.db().await?;
    let mut a = f.open(&db).await?;
    let mut b = f.open(&db).await?;
    let owner = Actor::Owner;
    let initial = a.snapshot(owner).await?;
    let rev = initial.revision;
    let original = a.access(Sales).await?;
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_switch BEFORE INSERT ON connection_changes
        BEGIN SELECT RAISE(ABORT,'receipt interrupted'); END;",
        )
        .await?;
    assert!(a.apply(owner, "one", rev, &toggle(false)).await.is_err());
    fault.execute("DROP TRIGGER reject_switch", ()).await?;
    assert_eq!(b.snapshot(owner).await?, initial);
    assert_eq!(b.access(Sales).await?, original);
    let action = toggle(false);
    let (left, right) = tokio::join!(
        a.apply(owner, "one", rev, &action),
        b.apply(owner, "one", rev, &action)
    );
    let saved = left?;
    assert_eq!(right?, saved);
    let revision = saved.revision;
    let restore = toggle(true);
    let other = Action {
        agent: Chad,
        id: "meetings".into(),
        enabled: false,
    };
    let (left, right) = tokio::join!(
        a.apply(owner, "two", revision, &restore),
        b.apply(owner, "three", revision, &other)
    );
    assert_ne!(left.is_ok(), right.is_ok());
    assert_eq!(a.audit(owner, 10).await?.len(), 2);
    assert!(a.audit(owner, 0).await.is_err());
    assert!(b.audit(owner, 101).await.is_err());
    Ok(())
}

#[tokio::test]
async fn duplicate_aliases_and_unreviewed_sources_fail_closed_without_leaking_input() -> Result<()>
{
    let f = Fixture::new()?;
    let db = f.db().await?;
    let store = f.open(&db).await?;
    let policy1 = policy(1, "file");
    let mut samples = vec![policy(0, "file"), policy(1, "http"), policy(-1, "file")];
    for (key, value) in [
        ("id", json!("approvals")),
        ("id", json!("../outside")),
        ("id", json!("Prices")),
        ("id", json!("x%2fy")),
        ("id", json!("x..y")),
        ("id", json!("a--b")),
        ("id", json!("a".repeat(49))),
        ("label", json!("/private/location")),
        ("label", json!("a\nb")),
        ("source", json!("unix:///secret")),
        ("path", json!("/private/location")),
        ("token", json!("sensitive-value")),
        ("agents", json!([])),
        ("agents", json!(["Sales"])),
        ("agents", json!(["sales", "sales"])),
        ("agents", json!(["*"])),
    ] {
        let mut config = policy1.clone();
        config["feeds"][0][key] = value;
        samples.push(config);
    }
    let mut duplicate = policy1.clone();
    duplicate["feeds"][1]["id"] = json!("prices");
    samples.push(duplicate);
    for config in samples {
        f.put("approvals.json", config)?;
        let error = store.access(Sales).await.unwrap_err();
        let output = format!("{error:#}");
        for hidden in [
            "sensitive-value",
            "/private",
            "secret",
            "/tmp",
            "token",
            "external",
            "http",
            "prices",
        ] {
            assert!(!output.contains(hidden));
        }
    }
    let mut forged = serde_json::to_value(toggle(true))?;
    forged["actor"] = json!("owner");
    assert!(serde_json::from_value::<Action>(forged).is_err());
    f.approve(1, "file")?;
    assert_eq!(store.access(Sales).await?.capabilities(), ["lookup.prices"]);
    Ok(())
}

#[tokio::test]
async fn exact_private_files_only_without_profile_paths_links_or_aliases() -> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "file")?;
    f.prices("USD 25")?;
    let alias = f.home.parent().unwrap().join("alternate");
    symlink(&f.root, &alias)?;
    for path in [
        f.home.clone(),
        f.root.join("."),
        alias,
        PathBuf::from("relative"),
    ] {
        assert!(
            Connections::open(db.connect()?, Some(path), &f.home)
                .await
                .is_err()
        );
    }
    let store = f.open(&db).await?;
    let generation = store.access(Sales).await?.generation;
    let lookup = || store.lookup(Sales, &generation, "prices", "a1");
    let data = f.root.join("prices.json");
    let saved = f.root.join("saved");
    fs::set_permissions(&data, Permissions::from_mode(0o640))?;
    assert!(lookup().await.is_err());
    fs::set_permissions(&data, Permissions::from_mode(0o600))?;
    fs::hard_link(&data, &saved)?;
    assert!(lookup().await.is_err());
    fs::remove_file(&data)?;
    symlink(&saved, &data)?;
    assert!(lookup().await.is_err());
    fs::remove_file(&data)?;
    fs::rename(&saved, f.root.join("PRICES.JSON"))?;
    assert!(lookup().await.is_err());
    fs::set_permissions(&f.root, Permissions::from_mode(0o755))?;
    assert!(store.access(Sales).await.is_err());
    fs::set_permissions(&f.root, Permissions::from_mode(0o700))?;
    let manifest = f.root.join("approvals.json");
    fs::rename(&manifest, &saved)?;
    symlink(&saved, &manifest)?;
    assert!(store.access(Sales).await.is_err());
    Ok(())
}

#[tokio::test]
async fn search_is_bounded_and_rejects_invalid_entries_even_after_the_first_page() -> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "file")?;
    let store = f.open(&db).await?;
    let access = store.access(Sales).await?;
    let lookup = || store.lookup(Sales, &access.generation, "prices", "a1");
    let mut data = sample("USD 15");
    let rows = data["records"].as_array_mut().unwrap();
    for i in 0..12 {
        rows.insert(
            0,
            json!({"key":format!("a1-{i}"),"title":"Model A1","value":"USD 42"}),
        );
    }
    f.put("prices.json", data.clone())?;
    let result = lookup().await?;
    assert_eq!(result.records.len(), 8);
    assert_eq!(result.records[0].key, "A1");
    assert!(result.truncated);
    for query in ["", "  ", "a\nb", "a b c d e f g h i", &"x".repeat(129)] {
        assert!(
            store
                .lookup(Sales, &access.generation, "prices", query)
                .await
                .is_err()
        );
    }
    for (key, value) in [
        ("key", json!("a1")),
        ("key", json!("../A")),
        ("value", json!("\u{202e}invisible")),
        ("value", json!("x".repeat(481))),
        ("title", json!("")),
        ("title", json!("line\ntwo")),
        ("action", json!("grant")),
        ("token", json!("test-hidden")),
    ] {
        let mut bad = data.clone();
        bad["records"].as_array_mut().unwrap().last_mut().unwrap()[key] = value;
        f.put("prices.json", bad)?;
        let error = lookup().await.unwrap_err();
        assert!(!format!("{error:#}").contains("test-hidden"));
    }
    let path = f.root.join("prices.json");
    for invalid in [vec![0xff], vec![b' '; 256 * 1024 + 1], b"{".to_vec()] {
        write_atomic(&path, &invalid)?;
        assert!(lookup().await.is_err());
    }
    f.prices("USD 12")?;
    assert_eq!(lookup().await?.records[0].value, "USD 12");
    Ok(())
}

#[tokio::test]
async fn generation_binds_profile_and_operator_revision_even_with_identical_effective_access()
-> Result<()> {
    let a = Fixture::new()?;
    let b = Fixture::new()?;
    let db = a.db().await?;
    let other_db = b.db().await?;
    a.approve(1, "file")?;
    a.prices("USD 10")?;
    let mut store = a.open(&db).await?;
    let other = a.open(&other_db).await?;
    let access = store.access(Sales).await?;
    let snapshot = store.snapshot(Actor::Owner).await?;
    let pending = store
        .prepare(Sales, &access.generation, "prices", "a1")
        .await?
        .read()
        .await?;
    assert!(other.finish(pending).await.is_err());
    let revoked = store
        .prepare(Sales, &access.generation, "prices", "a1")
        .await?
        .read()
        .await?;
    a.put("approvals.json", json!({"revision":2,"feeds":[]}))?;
    assert!(store.finish(revoked).await.is_err());
    a.approve(3, "file")?;
    assert!(
        store
            .apply(Actor::Owner, "stale", snapshot.revision, &toggle(false))
            .await
            .is_err()
    );
    let renewed = store.access(Sales).await?;
    assert_eq!(access.feeds, renewed.feeds);
    assert_ne!(access.generation, renewed.generation);
    assert!(
        store
            .lookup(Sales, &access.generation, "prices", "a1")
            .await
            .is_err()
    );
    a.approve(4, "file")?;
    assert_ne!(store.access(Sales).await?.generation, renewed.generation);
    Ok(())
}

#[tokio::test]
async fn a_bridge_requires_one_complete_private_message_and_never_falls_back_to_a_file()
-> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    f.approve(1, "bridge")?;
    f.prices("Must not use this file")?;
    let store = f.open(&db).await?;
    let access = store.access(Sales).await?;
    let lookup = || store.lookup(Sales, &access.generation, "prices", "A1");
    assert!(lookup().await.is_err());
    let bridge = listener(&f)?;
    let path = f.root.join("prices.sock");
    fs::set_permissions(&path, Permissions::from_mode(0o660))?;
    assert!(lookup().await.is_err());
    fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    let valid = sample("USD 20").to_string();
    for bytes in [
        valid.clone(),
        format!("{valid}\n{valid}\n"),
        format!("{valid}{}\n", " ".repeat(256 * 1024)),
        format!("{valid}\n"),
    ] {
        let send = async {
            let (mut peer, _) = bridge.accept().await?;
            peer.write_all(bytes.as_bytes()).await?;
            Ok::<_, anyhow::Error>(())
        };
        let (result, sent) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(lookup(), send)
        })
        .await?;
        if bytes == format!("{valid}\n") {
            sent?;
            assert_eq!(result?.records[0].value, "USD 20");
        } else {
            assert!(result.is_err());
        }
    }
    Ok(())
}

#[tokio::test]
async fn queued_access_expires_once_on_a_policy_outage_and_again_on_recovery() -> Result<()> {
    let f = Fixture::new()?;
    let db = f.db().await?;
    let mut store = f.open(&db).await?;
    let before = store.revision().await?;
    assert!(store.access(Sales).await.is_err());
    f.approve(1, "file")?;
    let ready = store.revision().await?;
    assert!(ready > before);
    f.prices("USD 42")?;
    assert_eq!(store.revision().await?, ready);
    let receipt = store
        .apply(Actor::Owner, "off", ready, &toggle(false))
        .await?;
    assert_eq!(store.revision().await?, receipt.revision);
    f.put("approvals.json", json!({}))?;
    let unavailable = store.revision().await?;
    assert!(unavailable > receipt.revision);
    assert_eq!(store.revision().await?, unavailable);
    assert!(store.access(Sales).await.is_err());
    f.approve(1, "file")?;
    assert!(store.revision().await? > unavailable);
    assert!(store.access(Sales).await?.feeds.is_empty());
    Ok(())
}

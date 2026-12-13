use anyhow::Result;
use meeseeks::{
    ledger::Ledger,
    roster::{ProfileSeed, Registry},
    skills::{Action, Actor, Library, Package, catalog},
};
use meeseeks_device::{
    AgentId::{self, Chad, Sales},
    fingerprint,
    roster::Action as Profile,
};
use turso::{Builder, Database};

const QUOTES: &str = "quote-comparison";
const FIRST: &str = "1.0.0";

async fn setup(db: &Database) -> Result<(Registry, Library)> {
    let registry = Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
    Ok((registry, Library::open(db.connect()?).await?))
}

async fn memory() -> Result<Database> {
    Ok(Builder::new_local(":memory:").build().await?)
}

fn add(agent: AgentId) -> Action {
    Action::Add {
        id: QUOTES.into(),
        version: FIRST.into(),
        agent,
        group: "Purchasing".into(),
    }
}

fn package(version: &str, body: &str, access: &[&str]) -> Package {
    let content = format!(
        "---\nname: shipping\ndescription: Compare shipping times.\nlicense: MIT\n---\n{body}\n"
    );
    Package {
        id: "shipping".into(),
        version: version.into(),
        source: "local:operations".into(),
        license: "MIT".into(),
        digest: fingerprint(&content),
        access: access.iter().map(|s| (*s).into()).collect(),
        content,
    }
}

fn assign(agent: AgentId, version: &str, group: &str) -> Action {
    Action::Assign {
        agent,
        id: "shipping".into(),
        version: version.into(),
        group: group.into(),
    }
}

#[tokio::test]
async fn catalog_add_is_one_scoped_change_and_never_exposes_unassigned_instructions() -> Result<()>
{
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let main = Actor::Main(Chad);
    assert_eq!(library.snapshot(main).await?.revision, 0);
    assert_eq!(library.revision().await?, 0);
    assert!(library.snapshot(Actor::Main(Sales)).await.is_err());
    assert!(
        library
            .apply(Actor::Main(Sales), "add", 0, &add(Sales))
            .await
            .is_err()
    );
    let receipt = library.apply(main, "add", 0, &add(Sales)).await?;
    assert_eq!(receipt.revision, 1);
    assert_eq!(receipt.agent, Some(Sales));
    assert_eq!(receipt.actor, Some(Chad));
    assert_eq!(library.apply(main, "add", 0, &add(Sales)).await?, receipt);
    assert!(library.apply(main, "add", 0, &add(Chad)).await.is_err());
    assert!(library.apply(main, "stale", 0, &add(Chad)).await.is_err());
    assert_eq!(library.revision().await?, receipt.revision);
    let snapshot = library.snapshot(Actor::Owner).await?;
    assert_eq!(snapshot.installed.len(), 1);
    assert_eq!(snapshot.assignments.len(), 1);
    let assigned = library.list(Sales, &[]).await?;
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].group, "Purchasing");
    let skill = library.read(Sales, QUOTES, FIRST, &[]).await?;
    assert_eq!(skill.entry, assigned[0]);
    assert_eq!(fingerprint(&skill.content), receipt.digest);
    assert!(!serde_json::to_string(&assigned)?.contains("content"));
    assert!(library.list(Chad, &[]).await?.is_empty());
    assert!(library.read(Chad, QUOTES, FIRST, &[]).await.is_err());
    assert!(library.read(Sales, QUOTES, "2.0.0", &[]).await.is_err());
    assert_eq!(library.audit(main, 50).await?, [receipt]);
    assert!(library.audit(Actor::Main(Sales), 1).await.is_err());
    Ok(())
}

#[tokio::test]
async fn imports_stage_pinned_versions_and_agent_updates_preserve_disabled_state() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let main = Actor::Main(Chad);
    let first = package(FIRST, "Check business days.", &[]);
    let second = package(
        "2.0.0",
        "Check requested dates and costs.",
        &["quote-totals", "files.read"],
    );
    library.import("v1", 0, &first).await?;
    assert!(library.list(Sales, &[]).await?.is_empty());
    library
        .apply(main, "ours", 1, &assign(Chad, FIRST, "Logistics"))
        .await?;
    library
        .apply(main, "theirs", 2, &assign(Sales, FIRST, "Orders"))
        .await?;
    library.import("v2", 3, &second).await?;
    assert_eq!(
        library.read(Sales, "shipping", FIRST, &[]).await?.content,
        first.content
    );
    assert!(
        library
            .read(Sales, "shipping", "2.0.0", &second.access)
            .await
            .is_err()
    );
    let toggle = |enabled| Action::SetEnabled {
        agent: Sales,
        id: "shipping".into(),
        enabled,
    };
    library.apply(main, "pause", 4, &toggle(false)).await?;
    library
        .apply(main, "update", 5, &assign(Sales, "2.0.0", "Fulfillment"))
        .await?;
    assert!(library.list(Sales, &second.access).await?.is_empty());
    assert!(
        library
            .read(Sales, "shipping", "2.0.0", &second.access)
            .await
            .is_err()
    );
    library.apply(main, "resume", 6, &toggle(true)).await?;
    assert_eq!(
        library.list(Sales, &second.access).await?[0].group,
        "Fulfillment"
    );
    assert_eq!(
        library
            .read(Sales, "shipping", "2.0.0", &second.access)
            .await?
            .content,
        second.content
    );
    for revoked in [
        vec![],
        vec!["files.read".into()],
        vec!["quote-totals".into(), "files.*".into()],
    ] {
        assert!(library.list(Sales, &revoked).await?.is_empty());
        assert!(
            library
                .read(Sales, "shipping", "2.0.0", &revoked)
                .await
                .is_err()
        );
    }
    assert!(library.read(Sales, "shipping", FIRST, &[]).await.is_err());
    library
        .apply(main, "rollback", 7, &assign(Sales, FIRST, "Orders"))
        .await?;
    assert_eq!(
        library.read(Sales, "shipping", FIRST, &[]).await?.content,
        first.content
    );
    assert_eq!(library.list(Chad, &[]).await?[0].group, "Logistics");
    assert_eq!(
        library.read(Chad, "shipping", FIRST, &[]).await?.content,
        first.content
    );
    Ok(())
}

#[tokio::test]
async fn uninstall_cannot_affect_other_agents_or_release_a_reviewed_identity() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let approved = package(FIRST, "Check business days.", &[]);
    let original = library.import("import", 0, &approved).await?;
    let who = Actor::Owner;
    library
        .apply(who, "one", 1, &assign(Chad, FIRST, "Orders"))
        .await?;
    library
        .apply(who, "two", 2, &assign(Sales, FIRST, "Orders"))
        .await?;
    let remove = |agent| Action::Remove {
        agent,
        id: "shipping".into(),
    };
    let queued = library.list(Sales, &[]).await?.remove(0);
    library.apply(who, "off-sales", 3, &remove(Sales)).await?;
    assert!(
        library
            .read(Sales, &queued.id, &queued.version, &[])
            .await
            .is_err()
    );
    let uninstall = Action::Uninstall {
        id: "shipping".into(),
        version: FIRST.into(),
    };
    assert!(library.apply(who, "erase", 4, &uninstall).await.is_err());
    assert!(library.list(Sales, &[]).await?.is_empty());
    assert_eq!(library.list(Chad, &[]).await?.len(), 1);
    library.apply(who, "off-chad", 4, &remove(Chad)).await?;
    library.apply(who, "erase", 5, &uninstall).await?;
    assert_eq!(library.import("import", 0, &approved).await?, original);
    assert!(library.snapshot(who).await?.installed.is_empty());
    let conflicting = package(FIRST, "Use a different policy.", &[]);
    assert!(library.import("same-name", 6, &conflicting).await.is_err());
    let changed = Package {
        version: "2.0.0".into(),
        source: "local:other".into(),
        ..approved.clone()
    };
    assert!(library.import("source", 6, &changed).await.is_err());
    let broadened = Package {
        access: vec!["computer".into()],
        ..approved.clone()
    };
    assert!(library.import("broader", 6, &broadened).await.is_err());
    assert_eq!(library.import("restore", 6, &approved).await?.revision, 7);
    assert!(library.list(Chad, &[]).await?.is_empty());
    assert_eq!(library.audit(who, 2).await?[1].action, "uninstall");
    Ok(())
}

#[tokio::test]
async fn current_roster_controls_management_archives_and_direct_reads() -> Result<()> {
    let db = memory().await?;
    Ledger::open(db.connect()?).await?;
    let (mut registry, mut library) = setup(&db).await?;
    let main = Actor::Main(Chad);
    assert!(
        library
            .apply(main, "missing", 0, &add(AgentId::generate()))
            .await
            .is_err()
    );
    assert!(library.snapshot(main).await?.installed.is_empty());
    let alex = registry
        .apply(
            "new",
            1,
            &Profile::Create {
                name: "Alex".into(),
                role: "Sourcing".into(),
                soul: "Compare estimates.".into(),
            },
        )
        .await?
        .agent;
    library.apply(main, "add", 0, &add(alex)).await?;
    registry
        .apply("handoff", 2, &Profile::SetMain { id: Sales })
        .await?;
    assert!(library.apply(main, "add", 0, &add(alex)).await.is_err());
    assert!(library.snapshot(main).await.is_err());
    assert_eq!(library.snapshot(Actor::Main(Sales)).await?.revision, 1);
    registry
        .apply("archive", 3, &Profile::Archive { id: alex })
        .await?;
    assert!(library.read(alex, QUOTES, FIRST, &[]).await.is_err());
    assert!(library.list(alex, &[]).await?.is_empty());
    assert!(
        library
            .apply(Actor::Owner, "again", 1, &add(alex))
            .await
            .is_err()
    );
    library
        .apply(
            Actor::Owner,
            "remove",
            1,
            &Action::Remove {
                agent: alex,
                id: QUOTES.into(),
            },
        )
        .await?;
    registry
        .apply("restore", 4, &Profile::Restore { id: alex })
        .await?;
    assert!(library.list(alex, &[]).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn each_catalog_item_is_reviewable_locally_and_import_cannot_impersonate_it() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let available = catalog();
    assert!(available.len() >= 2);
    for (n, manifest) in available.iter().enumerate() {
        assert!(manifest.access.is_empty());
        let action = Action::Install {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
        };
        library
            .apply(Actor::Owner, &format!("install-{n}"), n as i64, &action)
            .await?;
        let mut fake = package(FIRST, "Outside instructions.", &[]);
        fake.id = manifest.id.clone();
        fake.content = fake
            .content
            .replace("name: shipping", &format!("name: {}", fake.id));
        fake.digest = fingerprint(&fake.content);
        assert!(
            library
                .import("reserved", n as i64 + 1, &fake)
                .await
                .is_err()
        );
    }
    assert!(library.list(Chad, &[]).await?.is_empty());
    assert_eq!(
        library.snapshot(Actor::Owner).await?.installed.len(),
        available.len()
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_change_cannot_leave_a_partial_install_or_lock_another_writer() -> Result<()> {
    let db = memory().await?;
    let (_, mut first) = setup(&db).await?;
    let mut second = Library::open(db.connect()?).await?;
    let fault = db.connect()?;
    fault
        .execute_batch(
            "CREATE TRIGGER reject_receipt BEFORE INSERT ON skill_changes
         BEGIN SELECT RAISE(ABORT,'simulated receipt failure'); END;",
        )
        .await?;
    assert!(
        first
            .apply(Actor::Owner, "add", 0, &add(Sales))
            .await
            .is_err()
    );
    fault.execute("DROP TRIGGER reject_receipt", ()).await?;
    let state = second.snapshot(Actor::Owner).await?;
    assert!(state.installed.is_empty() && state.assignments.is_empty() && state.revision == 0);
    let saved = second.apply(Actor::Owner, "add", 0, &add(Sales)).await?;
    assert_eq!(first.audit(Actor::Owner, 1).await?, [saved]);
    Ok(())
}

#[tokio::test]
async fn competing_versions_and_retries_have_one_durable_outcome() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("skills.db");
    let (first, second) = {
        let db = Builder::new_local(path.to_str().unwrap()).build().await?;
        let (_, mut a) = setup(&db).await?;
        let mut b = Library::open(db.connect()?).await?;
        let action = add(Sales);
        let (left, right) = tokio::join!(
            a.apply(Actor::Owner, "add", 0, &action),
            b.apply(Actor::Owner, "add", 0, &action)
        );
        let receipt = left?;
        assert_eq!(receipt, right?);
        let disable = Action::SetEnabled {
            agent: Sales,
            id: QUOTES.into(),
            enabled: false,
        };
        let remove = Action::Remove {
            agent: Sales,
            id: QUOTES.into(),
        };
        let (l, r) = tokio::join!(
            a.apply(Actor::Owner, "off", 1, &disable),
            b.apply(Actor::Owner, "remove", 1, &remove)
        );
        let winner = match (l, r) {
            (Ok(w), Err(_)) | (Err(_), Ok(w)) => w,
            outcome => panic!("Expected one change, got {outcome:?}"),
        };
        (receipt, winner)
    };
    let db = Builder::new_local(path.to_str().unwrap()).build().await?;
    let mut reopened = Library::open(db.connect()?).await?;
    assert_eq!(
        reopened.apply(Actor::Owner, "add", 0, &add(Sales)).await?,
        first
    );
    assert_eq!(reopened.audit(Actor::Owner, 10).await?, [second, first]);
    assert!(reopened.list(Sales, &[]).await?.is_empty());
    assert!(reopened.read(Sales, QUOTES, FIRST, &[]).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_damaged_upgrade_cannot_displace_a_working_version() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let v1 = package(FIRST, "Review supplied facts.", &[]);
    let v2 = package("2.0.0", "Summarize supplied facts.", &["lookup"]);
    library.import("initial", 0, &v1).await?;
    library
        .apply(Actor::Owner, "assign", 1, &assign(Sales, FIRST, "Review"))
        .await?;
    library.import("candidate", 2, &v2).await?;
    let fault = db.connect()?;
    fault
        .execute(
            "UPDATE skill_editions SET content='altered' WHERE version='2.0.0'",
            (),
        )
        .await?;
    assert!(
        library
            .apply(Actor::Owner, "pin", 3, &assign(Sales, "2.0.0", "Review"))
            .await
            .is_err()
    );
    assert_eq!(
        library.read(Sales, "shipping", FIRST, &[]).await?.content,
        v1.content
    );
    fault
        .execute(
            "UPDATE skill_editions SET content='changed after assignment' WHERE version='1.0.0'",
            (),
        )
        .await?;
    assert!(library.read(Sales, "shipping", FIRST, &[]).await.is_err());
    let toggle = |enabled| Action::SetEnabled {
        agent: Sales,
        id: "shipping".into(),
        enabled,
    };
    library
        .apply(Actor::Owner, "off", 3, &toggle(false))
        .await?;
    assert!(
        library
            .apply(Actor::Owner, "on", 4, &toggle(true))
            .await
            .is_err()
    );
    library
        .apply(
            Actor::Owner,
            "remove",
            4,
            &Action::Remove {
                agent: Sales,
                id: "shipping".into(),
            },
        )
        .await?;
    fault
        .execute(
            "UPDATE skill_editions SET content=?1 WHERE version='2.0.0'",
            [v2.content],
        )
        .await?;
    library
        .apply(Actor::Owner, "pin", 5, &assign(Sales, "2.0.0", "Review"))
        .await?;
    assert!(
        library
            .read(Sales, "shipping", "2.0.0", &v2.access)
            .await
            .is_ok()
    );
    fault
        .execute(
            "UPDATE skill_editions SET manifest=replace(manifest,'[\"lookup\"]','[]')
         WHERE version='2.0.0'",
            (),
        )
        .await?;
    assert!(library.read(Sales, "shipping", "2.0.0", &[]).await.is_err());
    assert!(
        library
            .read(Sales, "shipping", "2.0.0", &v2.access)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn capacity_limits_preserve_existing_skills_and_allow_reuse() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let who = Actor::Main(Chad);
    for i in 0..32 {
        let mut item = package(FIRST, "Review the dates.", &[]);
        item.id = format!("skill-{i}");
        item.content = item
            .content
            .replace("name: shipping", &format!("name: {}", item.id));
        item.digest = fingerprint(&item.content);
        library.import(&format!("import-{i}"), 2 * i, &item).await?;
        let pin = Action::Assign {
            agent: Sales,
            id: item.id,
            version: item.version,
            group: "Review".into(),
        };
        library
            .apply(who, &format!("pin-{i}"), 2 * i + 1, &pin)
            .await?;
    }
    assert!(library.apply(who, "extra", 64, &add(Sales)).await.is_err());
    assert_eq!(library.snapshot(who).await?.installed.len(), 32);
    assert_eq!(library.list(Sales, &[]).await?.len(), 32);
    library.apply(who, "ours", 64, &add(Chad)).await?;
    let remove = Action::Remove {
        agent: Sales,
        id: "skill-0".into(),
    };
    library.apply(who, "free", 65, &remove).await?;
    for i in 0..95 {
        let edition = package(&format!("2.0.{i}"), "Review dates.", &[]);
        library
            .import(&format!("stage-{i}"), 66 + i, &edition)
            .await?;
    }
    assert!(
        library
            .import("full", 161, &package("3.0.0", "No room.", &[]))
            .await
            .is_err()
    );
    library.apply(who, "extra", 161, &add(Sales)).await?;
    let snapshot = library.snapshot(who).await?;
    assert_eq!(snapshot.installed.len(), 128);
    assert_eq!(snapshot.assignments.len(), 33);
    assert_eq!(
        library.read(Sales, QUOTES, FIRST, &[]).await?,
        library.read(Chad, QUOTES, FIRST, &[]).await?
    );
    Ok(())
}

#[tokio::test]
async fn reject_unsafe_metadata_unknown_front_matter_and_forged_tool_grants() -> Result<()> {
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let reviewed = package(FIRST, "Compare the supplied rows.", &["files.read"]);
    let mut bad = Vec::new();
    for (from, to) in [
        ("name: shipping", "name: other"),
        ("name: shipping", "name: shipping\nname: shipping"),
        ("license: MIT", "license: Other"),
        ("license: MIT", "allowed-tools: *"),
        ("license: MIT", "access: computer"),
        ("Compare the supplied rows.", " "),
        ("Compare the supplied rows.", "Avoid \u{202e}ambiguity."),
        ("Compare shipping times.", ""),
        ("Compare shipping times.", "|"),
    ] {
        let content = reviewed.content.replace(from, to);
        bad.push(Package {
            digest: fingerprint(&content),
            content,
            ..reviewed.clone()
        });
    }
    for source in [
        "meeseeks",
        "file:///private",
        "local:../admin",
        "https://operator@example.invalid/repo",
        "https://example.invalid/repo?sig=private",
    ] {
        bad.push(Package {
            source: source.into(),
            ..reviewed.clone()
        });
    }
    for version in [
        "latest",
        "1.0",
        "1.0.0/extra",
        "1.0.-1",
        "01.2.3",
        "1.2.3\n",
    ] {
        bad.push(Package {
            version: version.into(),
            ..reviewed.clone()
        });
    }
    for name in [
        "*",
        "files.*",
        "files..read",
        "exec/anything",
        "Files",
        "foo bar",
        "-a",
    ] {
        bad.push(Package {
            access: vec![name.into()],
            ..reviewed.clone()
        });
    }
    bad.push(Package {
        digest: "f".repeat(64),
        ..reviewed.clone()
    });
    bad.push(Package {
        access: vec!["lookup".into(), "lookup".into()],
        ..reviewed.clone()
    });
    bad.push(Package {
        access: (0..9).map(|i| format!("tool-{i}")).collect(),
        ..reviewed.clone()
    });
    bad.push(Package {
        license: "unreviewed".into(),
        ..reviewed.clone()
    });
    for (n, invalid) in bad.iter().enumerate() {
        assert!(
            library.import("retry", 0, invalid).await.is_err(),
            "Invalid case {n} accepted"
        );
    }
    for extra in ["access", "content", "source", "actor", "digest"] {
        let mut forged = serde_json::to_value(add(Sales))?;
        forged[extra] = serde_json::json!("forged");
        assert!(serde_json::from_value::<Action>(forged).is_err());
    }
    let mut value = serde_json::to_value(&reviewed)?;
    value["action"] = serde_json::json!("import");
    assert!(serde_json::from_value::<Action>(value).is_err());
    assert_eq!(library.snapshot(Actor::Owner).await?.revision, 0);
    library.import("retry", 0, &reviewed).await?;
    Ok(())
}

#[tokio::test]
async fn imports_keep_exact_bytes_and_bound_groups_and_history() -> Result<()> {
    use meeseeks::skills::MAX_SKILL_BYTES;
    let db = memory().await?;
    let (_, mut library) = setup(&db).await?;
    let mut reviewed = package(FIRST, "Check the cost.", &[]);
    reviewed.source = "https://example.invalid/team/shipping".into();
    reviewed.content = reviewed.content.replace('\n', "\r\n");
    reviewed
        .content
        .push_str(&"x".repeat(MAX_SKILL_BYTES - reviewed.content.len()));
    reviewed.digest = fingerprint(&reviewed.content);
    let mut oversize = reviewed.clone();
    oversize.content.push('x');
    oversize.digest = fingerprint(&oversize.content);
    assert!(library.import("initial", 0, &oversize).await.is_err());
    library.import("initial", 0, &reviewed).await?;
    let group = "é".repeat(24);
    for invalid in ["", " leading", "a\nb", &format!("{group}a")] {
        assert!(
            library
                .apply(Actor::Owner, "choose", 1, &assign(Chad, FIRST, invalid))
                .await
                .is_err()
        );
    }
    library
        .apply(Actor::Owner, "choose", 1, &assign(Chad, FIRST, &group))
        .await?;
    assert_eq!(
        library.read(Chad, "shipping", FIRST, &[]).await?.content,
        reviewed.content
    );
    assert!(library.audit(Actor::Owner, 101).await.is_err());
    assert!(library.audit(Actor::Owner, 0).await.is_err());
    Ok(())
}

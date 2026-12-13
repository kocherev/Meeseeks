use super::*;
use meeseeks_device::roster::Action;

async fn append(service: &Service, action: Action) -> Result<Agent> {
    let mut store = service.store.lock().await;
    let rev = store.roster.revision;
    Ok(store
        .edit(&format!("setup-{rev}"), rev, &action, None)
        .await?
        .0
        .agent)
}

fn alex() -> Action {
    Action::Create {
        name: "Alex".into(),
        role: "Buyer".into(),
        soul: "Review prices.".into(),
    }
}

fn pinned(revision: i64) -> Value {
    json!({"version":5,"roster_revision":revision})
}

#[tokio::test]
async fn an_inquiry_cannot_authorize_an_unrelated_roster_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let id = append(&service, alex()).await?;
    let _cancel = active_owner(&service, "Who is my main agent?", 2, pinned(2)).await?;
    assert_eq!(
        service
            .handle(agents(json!({"action":"list"})), None)
            .await?["ok"],
        true
    );
    for change in [
        json!({"action":"create","name":"Lex","role":"Sales","soul":"Review."}),
        json!({"action":"edit","id":id,"role":"Sales"}),
        json!({"action":"archive","id":id}),
        json!({"action":"set_main","id":id}),
        json!({"action":"set_soul","id":id,"soul":"Change."}),
    ] {
        let mut args = change;
        args["expected_revision"] = json!(2);
        assert_eq!(
            service.handle(agents(args.clone()), None).await?["ok"],
            false,
            "{args}"
        );
    }
    let store = service.store.lock().await;
    assert_eq!(store.profile.registry.snapshot().await?.revision, 2);
    Ok(())
}

#[tokio::test]
async fn a_reused_name_cannot_redirect_a_queued_roster_edit() -> Result<()> {
    for delayed in [false, true] {
        let dir = tempfile::tempdir()?;
        let service = test_service(dir.path()).await?;
        let original = append(&service, alex()).await?;
        let request = || active_owner(&service, "Archive Alex.", 2, pinned(2));
        let mut cancel = if delayed {
            None
        } else {
            Some(request().await?)
        };
        append(
            &service,
            Action::Edit {
                id: original,
                name: Some("Robin".into()),
                role: None,
            },
        )
        .await?;
        let replacement = append(&service, alex()).await?;
        assert_ne!(original, replacement);
        if delayed {
            cancel = Some(request().await?);
        }
        let edit = agents(json!({"action":"archive","id":replacement,"expected_revision":4}));
        assert!(
            !service
                .handle(edit, None)
                .await
                .is_ok_and(|r| r["ok"] == true),
            "delayed = {delayed}"
        );
        let store = service.store.lock().await;
        let roster = store.profile.registry.snapshot().await?;
        assert_eq!(roster.revision, 4);
        assert!(!roster.profile(replacement).unwrap().archived);
        drop(cancel);
    }
    Ok(())
}

#[tokio::test]
async fn a_rename_can_recover_its_receipt_but_cannot_change_the_result() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let id = append(&service, alex()).await?;
    let _cancel = active_owner(
        &service,
        "Rename Alex to Lex and change the role to Supplier analyst.",
        2,
        pinned(2),
    )
    .await?;
    let edit = |name: &str| {
        agents(
            json!({"action":"edit","id":id,"expected_revision":2,"name":name,"role":"Supplier analyst"}),
        )
    };
    assert_eq!(service.handle(edit("Sam"), None).await?["ok"], false);
    let result = service.handle(edit("Lex"), None).await?;
    assert_eq!(result["ok"], true);
    assert_eq!(service.handle(edit("Lex"), None).await?, result);
    assert_eq!(service.handle(edit("Sam"), None).await?["ok"], false);
    let store = service.store.lock().await;
    let roster = store.profile.registry.snapshot().await?;
    assert_eq!(roster.revision, 3);
    assert_eq!(roster.profile(id).unwrap().name, "Lex");
    Ok(())
}

#[tokio::test]
async fn only_a_current_request_can_edit_an_existing_profile() -> Result<()> {
    for (tools, grant, allowed) in [
        (1, Value::Null, false),
        (1, json!({"version":2}), false),
        (2, pinned(2), true),
    ] {
        let dir = tempfile::tempdir()?;
        let service = test_service(dir.path()).await?;
        let id = append(&service, alex()).await?;
        let _cancel = active_owner(&service, "Chad, could you archive Alex?", tools, grant).await?;
        let change = agents(json!({"action":"archive","id":id,"expected_revision":2}));
        let reply = service.handle(change, None).await?;
        assert_eq!(reply["ok"], allowed, "{reply}");
        let store = service.store.lock().await;
        assert_eq!(
            store
                .profile
                .registry
                .snapshot()
                .await?
                .profile(id)
                .unwrap()
                .archived,
            allowed
        );
    }
    Ok(())
}

#[tokio::test]
async fn conversational_creation_saves_only_the_named_specialist_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service = test_service(dir.path()).await?;
    let prompt = "Interesting. Let's see what you can do: \nCreate an agent called Alex. \
                  Review supplier quotes, compare fees and challenge estimates. Be direct.";
    let _cancel = active_owner(&service, prompt, 2, pinned(1)).await?;
    let create = |name: &str| {
        agents(json!({"action":"create","expected_revision":1,"name":name,
                      "role":"Buyer","soul":"Review prices."}))
    };
    let rejected = service.handle(create("Sam"), None).await?;
    assert_eq!(rejected["ok"], false);
    assert!(
        rejected["message"]
            .as_str()
            .unwrap()
            .contains("proposed name")
    );
    let result = service.handle(create("Alex"), None).await?;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(service.handle(create("Alex"), None).await?, result);
    let store = service.store.lock().await;
    let roster = store.profile.registry.snapshot().await?;
    assert_eq!(roster.revision, 2);
    assert_eq!(roster.agents.len(), 2);
    assert_eq!(roster.agents[1].name, "Alex");
    assert_eq!(roster.agents[1].role, "Buyer");
    assert_eq!(store.library.revision(), 0);
    Ok(())
}

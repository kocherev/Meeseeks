use anyhow::Result;
use meeseeks_device::{
    Agent, AgentId, Request,
    roster::{Action, AgentProfile, Roster},
};
use serde_json::{Value, json};

#[test]
fn identities_round_trip_without_implicitly_granting_agent_tools() -> Result<()> {
    for agent in Agent::ALL {
        assert_eq!(serde_json::to_value(agent)?, agent.id());
        assert_eq!(agent.id().parse::<AgentId>()?, agent);
    }
    let generated = AgentId::generate();
    let wire = serde_json::to_value(generated)?;
    assert_eq!(wire, generated.id());
    assert_eq!(serde_json::from_value::<AgentId>(wire.clone())?, generated);
    assert_eq!(generated.id().parse::<AgentId>()?, generated);
    assert!(!Agent::ALL.contains(&generated));
    let mut submit = json!({"op":"submit", "request":"r1", "agent":"chad", "prompt":"Hello"});
    assert!(serde_json::from_value::<Request>(submit.clone()).is_ok());
    submit["agent"] = wire;
    assert!(matches!(serde_json::from_value::<Request>(submit)?,
        Request::Submit{agent, agent_tools:0,..} if agent == generated));
    Ok(())
}

#[test]
fn invalid_ids_and_extra_grants_are_rejected() {
    let valid = "a0123456789abcdef01234567";
    assert!(valid.parse::<AgentId>().is_ok());
    for invalid in [
        "",
        "Chad",
        "saLes",
        "company",
        "../chad",
        ".",
        "sales ",
        "a0123456789ABCDEF01234567",
        "a0123456789abcdef0123456/",
        "a0123456789abcdef0123456",
        "a0123456789abcdef012345678",
    ] {
        assert!(invalid.parse::<AgentId>().is_err(), "{invalid:?}");
        assert!(serde_json::from_value::<AgentId>(json!(invalid)).is_err());
    }
    let mut create =
        json!({"action":"create", "name":"Scout", "role":"Research", "soul":"Compare quotes."});
    assert!(serde_json::from_value::<Action>(create.clone()).is_ok());
    create["main"] = json!(true);
    assert!(serde_json::from_value::<Action>(create).is_err());
}

#[test]
fn a_roster_lists_names_and_revisions_without_soul_text() -> Result<()> {
    let id = AgentId::generate();
    let profile = AgentProfile {
        id,
        name: "Scout".into(),
        role: "Research".into(),
        archived: false,
        soul_revision: 2,
    };
    let roster = Roster {
        revision: 5,
        main: id,
        agents: vec![profile],
    };
    let wire: Value = serde_json::to_value(&roster)?;
    assert_eq!(
        wire,
        json!({"revision":5,"main":id,"agents":[{"id":id,"name":"Scout","role":"Research","archived":false,"soul_revision":2}]})
    );
    assert_eq!(serde_json::from_value::<Roster>(wire)?, roster);
    Ok(())
}

#[test]
fn even_a_full_roster_fits_in_32_kib_of_update_metadata() -> Result<()> {
    use meeseeks_device::roster::{MAX_NAME_CHARS, MAX_PROFILES, MAX_ROLE_CHARS};
    use meeseeks_device::{
        Activity, CHANGES_LIMIT, Commands, FRAGMENT_LIMIT, Fragment, RESPONSE_LIMIT, Updates,
    };
    let agents: Vec<_> = (0..MAX_PROFILES)
        .map(|_| AgentProfile {
            id: AgentId::generate(),
            name: "🦆".repeat(MAX_NAME_CHARS),
            role: "🐥".repeat(MAX_ROLE_CHARS),
            archived: false,
            soul_revision: i64::MAX,
        })
        .collect();
    let full = Roster {
        revision: i64::MAX,
        main: agents[0].id,
        agents,
    };
    assert!(serde_json::to_vec(&full)?.len() <= 32 * 1024);
    let page = Updates {
        context: Some(meeseeks_device::context::Settings {
            version: u8::MAX,
            revision: i64::MAX,
            agents: full
                .active()
                .map(|agent| meeseeks_device::context::Policy {
                    agent,
                    enabled: false,
                    revision: i64::MAX,
                })
                .collect(),
        }),
        activity: Some(full.active().map(|id| (id, Activity::Thinking)).collect()),
        agents: full.active().collect(),
        roster: Some(full),
        commands: Commands::ALL,
        live: Some(Fragment {
            id: i64::MAX,
            offset: usize::MAX,
            text: "\0".repeat(FRAGMENT_LIMIT),
        }),
        ..Updates::default()
    };
    assert!(serde_json::to_vec(&page)?.len() + CHANGES_LIMIT <= RESPONSE_LIMIT);
    Ok(())
}

#[test]
fn management_messages_are_opt_in_and_old_messages_carry_no_agent_grant() -> Result<()> {
    use meeseeks_device::Updates;
    let agent = Agent::generate();
    let request: Request = serde_json::from_value(json!({
        "op":"submit", "request":"old", "prompt":"Hello"
    }))?;
    assert!(matches!(
        request,
        Request::Submit {
            agent: Agent::Chad,
            agent_tools: 0,
            ..
        }
    ));
    assert!(serde_json::to_value(request)?.get("agent_tools").is_none());
    let regular = Request::submission(agent, "new".into(), "Hello".into(), None);
    assert!(serde_json::to_value(regular)?.get("agent_tools").is_none());
    for (prompt, image, grant) in [
        ("Create a researcher", None, 1),
        ("/remind in 10m Join", None, 0),
        ("brief.md\nCreate a researcher", None, 0),
        ("Attached", Some("synthetic".to_owned()), 0),
    ] {
        let submit =
            Request::submission_with_agent_tools(agent, "new".into(), prompt.into(), image);
        assert!(matches!(submit, Request::Submit{agent_tools,..} if agent_tools == grant));
    }
    let edit: Request = serde_json::from_value(json!({
        "op":"roster_edit","request":"edit","expected_revision":3,
        "action":{"action":"set_main","id":agent}
    }))?;
    assert!(matches!(edit,Request::RosterEdit{action:Action::SetMain{id},..} if id == agent));
    let old: Updates = serde_json::from_value(json!({"changes":[],"more":false}))?;
    assert!(old.roster.is_none());
    assert!(matches!(
        serde_json::from_value::<Request>(json!({"op":"roster"}))?,
        Request::Roster
    ));
    let old_request: Request =
        serde_json::from_value(json!({"op":"updates","after":0,"follow":true}))?;
    assert!(
        serde_json::to_value(old_request)?
            .get("roster_revision")
            .is_none()
    );
    Ok(())
}

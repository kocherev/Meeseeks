use anyhow::Result;
use meeseeks_device::{
    Agent, AgentId, Request,
    roster::{Action, AgentProfile, Roster},
};
use serde_json::{Value, json};

#[test]
fn identities_round_trip_without_expanding_legacy_submission_authority() -> Result<()> {
    for agent in Agent::ALL {
        let id = AgentId::from(agent);
        assert_eq!(Agent::try_from(id)?, agent);
        assert_eq!(serde_json::to_value(id)?, agent.id());
    }
    let generated = AgentId::generate();
    let wire = serde_json::to_value(generated)?;
    assert_eq!(wire, generated.id());
    assert_eq!(serde_json::from_value::<AgentId>(wire.clone())?, generated);
    assert_eq!(generated.id().parse::<AgentId>()?, generated);
    assert!(Agent::try_from(generated).is_err());
    let mut submit = json!({"op":"submit", "request":"r1", "agent":"chad", "prompt":"Hello"});
    assert!(serde_json::from_value::<Request>(submit.clone()).is_ok());
    submit["agent"] = wire;
    assert!(serde_json::from_value::<Request>(submit).is_err());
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
    Ok(())
}

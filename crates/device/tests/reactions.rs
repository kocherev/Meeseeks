use meeseeks_device::{Request, Updates};
use serde_json::json;

#[test]
fn a_reaction_is_an_explicit_edit_with_a_stable_identifier() {
    let mut edit = json!({
        "op":"react","operation":"040b5c8b-23f4-4444-a684-ee003f9f98e6",
        "request":"turn-3","side":"chad","reaction":"up"
    });
    for reaction in ["up", "down", "heart", "laugh", "surprised", "question"] {
        edit["reaction"] = reaction.into();
        let request: Request = serde_json::from_value(edit.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), edit);
    }
    edit["reaction"] = json!(null);
    let clear: Request = serde_json::from_value(edit.clone()).unwrap();
    assert_eq!(serde_json::to_value(clear).unwrap(), edit);
    let mut missing = edit.clone();
    missing.as_object_mut().unwrap().remove("reaction");
    assert!(serde_json::from_value::<Request>(missing).is_err());
    for (name, value) in [("reaction", "unknown"), ("side", "everyone")] {
        let mut bad = edit.clone();
        bad[name] = value.into();
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }
}

#[test]
fn legacy_polls_omit_the_optional_cursor_and_ignore_new_response_fields() {
    #[derive(serde::Deserialize)]
    struct Legacy {
        changes: Vec<meeseeks_device::Change>,
        more: bool,
        live: Option<meeseeks_device::Fragment>,
    }
    let wire = json!({"op":"updates","after":7,"follow":false,"seen":null,"stream":true});
    let request: Request = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(request).unwrap(), wire);
    let mut reply: Updates = serde_json::from_value(json!({
        "changes":[],"more":false,"live":null
    }))
    .unwrap();
    assert!(reply.reactions.is_none());
    reply.reactions = Some(Vec::new());
    let legacy: Legacy = serde_json::from_value(serde_json::to_value(reply).unwrap()).unwrap();
    assert!(legacy.changes.is_empty() && !legacy.more && legacy.live.is_none());
}

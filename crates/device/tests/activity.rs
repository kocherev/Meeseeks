use meeseeks_device::{Request, Updates};
use serde_json::{from_value, json, to_value};

#[test]
fn activity_round_trips_without_streaming_or_persisting_reply_text() {
    let states = json!([["chad", "viewing"], ["sales", "doing"]]);
    let request: Request =
        from_value(json!({"op":"updates","after":7,"follow":true,"activity":states})).unwrap();
    let value = to_value(request).unwrap();
    assert_eq!(value["activity"], states);
    assert_eq!(value["stream"], false);
    let reply: Updates = from_value(json!({"changes":[],"more":false,"activity":states})).unwrap();
    assert!(reply.live.is_none());
    assert_eq!(to_value(reply).unwrap()["activity"], states);
    let old: Updates = from_value(json!({"changes":[],"more":false})).unwrap();
    assert!(to_value(old).unwrap().get("activity").is_none());
}

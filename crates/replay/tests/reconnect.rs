use replay::{Cursor, Decision};
use std::num::NonZeroU64;

fn event(sequence: u64) -> NonZeroU64 {
    NonZeroU64::new(sequence).expect("event numbering starts at one")
}

#[test]
fn a_fresh_device_requests_history_before_showing_a_late_event() {
    let empty = Cursor::default();
    assert_eq!(empty.classify(event(4)), Decision::ReplayAfter(empty));
    assert_eq!(
        empty.classify(event(1)),
        Decision::Apply { next: Cursor(1) }
    );
}

#[test]
fn reconnect_keeps_the_gap_open_and_applies_replayed_events_once() {
    let mut cursor = Cursor(2);
    let mut applied = Vec::new();
    let mut requested = Vec::new();

    for id in [2, 5, 3, 3, 4, 5, 1] {
        match cursor.classify(event(id)) {
            Decision::Duplicate => {}
            Decision::Apply { next } => {
                applied.push(id);
                cursor = next;
            }
            Decision::ReplayAfter(after) => requested.push(after),
        }
    }

    assert_eq!(requested, [Cursor(2)]);
    assert_eq!(applied, [3, 4, 5]);
    assert_eq!(cursor, Cursor(5));
}

#[test]
fn classification_does_not_advance_an_uncommitted_cursor() {
    let durable = Cursor(7);
    let event = event(8);
    let Decision::Apply { next } = durable.classify(event) else {
        panic!("the next event should be applied");
    };
    assert_eq!(durable.classify(event), Decision::Apply { next });
    assert_eq!(next.classify(event), Decision::Duplicate);
}

#[test]
fn sequence_numbers_never_wrap() {
    assert_eq!(Cursor(u64::MAX).classify(event(1)), Decision::Duplicate);
    assert_eq!(
        Cursor(u64::MAX - 1).classify(event(u64::MAX)),
        Decision::Apply {
            next: Cursor(u64::MAX)
        }
    );
}

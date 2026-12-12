use meeseeks_device::{AlertScope, session::Snapshot};

#[test]
fn an_alert_selects_only_its_job_in_the_original_opted_in_pairing() {
    let original = AlertScope::for_device("synthetic-A");
    let route = original.route(7);
    assert_eq!(route.len(), 64);
    assert!(
        route
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let mut view = Snapshot {
        paired: true,
        notifications: true,
        alert_scope: Some(original),
        ..Snapshot::default()
    };
    // A cold start can precede both network access and APNs registration.
    assert!(view.accepts_alert(7, &route));
    assert!(!view.accepts_alert(8, &route));
    assert!(!view.accepts_alert(7, ""));
    assert!(!view.accepts_alert(0, &original.route(0)));
    view.notifications = false;
    assert!(!view.accepts_alert(7, &route));
    view.notifications = true;
    view.paired = false;
    assert!(!view.accepts_alert(7, &route));
    view.paired = true;
    view.alert_scope = None;
    assert!(!view.accepts_alert(7, &route));
    let fresh = AlertScope::for_device("synthetic-B");
    view.alert_scope = Some(fresh);
    assert!(!view.accepts_alert(7, &route));
    assert!(view.accepts_alert(7, &fresh.route(7)));
}

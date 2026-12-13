use super::*;

#[test]
fn a_two_agent_roster_keeps_chad_for_legacy_servers_and_fits_both_screen_sizes() {
    let mut rt = open(920., 750., 1);
    rect(&rt, "agent-chad");
    assert!(rt.presented("agent-sales").is_none());
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                agents: Agent::ALL.to_vec(),
                ..sync()
            },
            tx,
        );
    });
    for (w, h, area) in [
        (920., 750., [0.; 4]),
        (466., 678., [0., 84., 20., 0.]),
        (320., 568., [20., 0., 0., 0.]),
        (951., 669., [0., 84., 20., 0.]),
    ] {
        rt.set_viewport((w, h), 2.);
        rt.set_safe_area(area);
        rt.set_system_text_scale(2.);
        if w < 700. {
            rt.update(Chat::show_roster);
        }
        settle(&mut rt);
        let [x, y, width, height] = rect(&rt, "roster");
        let a = rect(&rt, "agent-chad");
        let b = rect(&rt, "agent-sales");
        for [left, top, bw, bh] in [a, b] {
            assert!(left >= x && left + bw <= x + width && bw >= 44.);
            assert!(top >= y && top + bh <= y + height && bh >= 44.);
        }
        assert!(a[0] + a[2] <= b[0] || a[1] + a[3] <= b[1]);
    }
}

#[test]
fn switching_agents_keeps_drafts_attachments_receipts_and_alerts_in_the_right_chat() {
    use meeseeks_device::{Change, Device, Job, pairing};
    use std::{sync::mpsc, time::Duration};

    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("device");
    pairing::local(&dir, home.path()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let db = Device::open(&dir).await.unwrap();
        db.remember_agents(&Agent::ALL).await.unwrap();
        db.draft_for(Agent::Sales, "Sales draft").await.unwrap();
        db.notifications(true).await.unwrap();
        db.apply(
            (1..=201)
                .map(|seq| Change {
                    hidden: false,
                    seq,
                    job: Job {
                        id: seq,
                        agent: Agent::Sales,
                        request: format!("sales-{seq}"),
                        prompt: "Are these qualified?".into(),
                        output: "Five are.".into(),
                        status: "complete".into(),
                        has_image: false,
                    },
                })
                .collect(),
        )
        .await
        .unwrap();
    });
    let (tx, rx) = mpsc::channel();
    let mut rt = open(920., 750., 0);
    rt.state.session = Some(Session::start(home.path().into(), move |data| {
        let _ = tx.send(data);
    }));
    let wait = Duration::from_secs(5);
    let next = |rt: &mut Runtime<Chat>| {
        let data = rx.recv_timeout(wait).unwrap();
        rt.update(|s, tx| s.update(data, tx));
        settle(rt);
    };
    next(&mut rt);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("apple/Icon.png");
    let thumbnail = ImageCache::new(std::sync::Arc::new(|| {})).file_scaled(&path, 48., 2.);
    thumbnail.wait().unwrap();
    rt.state.attachment = Some((crate::chat::ImageSource::File(path.clone()), thumbnail));
    assert!(rt.accessibility_action("message", Action::Focus, None));
    rt.paste("Chad draft");
    settle(&mut rt);
    let mut old = rt.state.latest.clone();
    old.notice = Some(session::Notice::AgentUnavailable);
    tap(&mut rt, "agent-sales");
    rt.update(|s, tx| s.update(old.clone(), tx));
    assert!(!rt.state.can_send());
    rt.accessibility_action("message", Action::Focus, None);
    rt.paste("Wrong agent");
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "Chad draft");
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Sales);
    assert_eq!(rt.state.draft.text, "Sales draft");
    assert!(rt.state.attachment.is_none());
    rect(&rt, "sales-201");
    tap(&mut rt, "send");
    old.sent = Some("Sales draft".into());
    rt.update(|s, tx| s.update(old, tx));
    assert!(rt.state.latest.notice.is_none());
    assert_eq!(rt.state.pending.as_deref(), Some("Sales draft"));
    tap(&mut rt, "agent-chad");
    next(&mut rt);
    assert!(rt.state.draft.text.is_empty());
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Chad);
    assert_eq!(rt.state.draft.text, "Chad draft");
    assert_eq!(rt.state.attachment.as_ref().unwrap().0.path(), path);
    assert!(rt.state.latest.jobs.is_empty());
    let scope = rt.state.latest.alert_scope.unwrap();
    let open_alert = |job| {
        Event::OpenJob(notifications::Destination {
            job,
            route: scope.route(job),
        })
    };
    rt.update(|s, tx| s.notification(open_alert(500), tx));
    next(&mut rt);
    assert!(rt.state.reveal.is_some() && rt.state.can_send());
    rt.update(|s, tx| s.notification(open_alert(1), tx));
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Sales);
    assert!(rt.state.requested_older.is_some());
    next(&mut rt);
    assert!(rt.state.reveal.is_none());
    assert!(rt.state.attachment.is_none());
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(rt.state.latest.jobs.last().unwrap().prompt, "Sales draft");
    rect(&rt, "sales-1");
    drop(rt);
    assert!(matches!(
        rx.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[cfg(feature = "preview")]
#[test]
fn a_queued_send_from_the_old_view_cannot_submit_the_new_agents_draft() {
    let mut rt = open(920., 750., 0);
    rt.update(|s, tx| {
        s.apply(preview::conversation(Agent::Chad));
        s.draft = TextEdit::new("Chad draft");
        s.select(Agent::Sales, tx);
        s.draft = TextEdit::new("Sales draft");
        s.select(Agent::Chad, tx);
    });
    settle(&mut rt);
    assert!(rt.accessibility_action("send", Action::Click, None));
    rt.update(|s, tx| s.select(Agent::Sales, tx));
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "Sales draft");
    assert!(
        rt.state.error.is_none(),
        "A stale tap reached the Sales session"
    );
    assert!(rt.accessibility_action("send", Action::Click, None));
    settle(&mut rt);
    assert!(
        rt.state.error.is_some(),
        "The current button must reach the offline session"
    );
}

#[cfg(feature = "preview")]
#[test]
fn returning_file_picker_and_agent_removed_from_the_roster_cannot_redirect_a_draft() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("note.md");
    std::fs::write(&path, "Chad only.").unwrap();
    let mut rt = open(920., 750., 1);
    rt.update(|s, _| s.apply(preview::conversation(Agent::Chad)));
    settle(&mut rt);
    assert!(rt.accessibility_action("file", Action::Click, None));
    rt.frame(0.1);
    rt.update(|s, tx| s.select(Agent::Sales, tx));
    rt.resolve_file_dialog(Some(path)).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Sales);
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.accessibility_action("message", Action::Focus, None));
    rt.paste("Sales only.");
    rt.frame(0.1);
    assert_eq!(rt.state.draft.text, "Sales only.");
    assert!(rt.state.can_send());
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                agent: Agent::Sales,
                ..sync()
            },
            tx,
        )
    });
    settle(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Sales);
    assert_eq!(rt.state.draft.text, "Sales only.");
    assert!(!rt.state.can_send());
    rect(&rt, "notice");
    tap(&mut rt, "agent-chad");
    assert_eq!(rt.state.latest.agent, Agent::Chad);
    assert!(rt.state.draft.text.is_empty());
    rt.update(|s, tx| {
        s.update(Snapshot::default(), tx);
        s.update(preview::conversation(Agent::Chad), tx);
        s.select(Agent::Sales, tx);
    });
    assert!(rt.state.draft.text.is_empty());
}

#[cfg(feature = "preview")]
#[test]
fn sales_and_chad_restore_independent_character_choices_using_the_original_chad_file() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("character");
    let chad = "Star\nGlass\nBlue\n";
    std::fs::write(&file, chad).unwrap();
    let mut rt = open(920., 750., 0);
    rt.update(|s, _| {
        s.preferences = Some(file.clone());
        s.looks = settings::load_appearances(&file);
        s.apply(preview::conversation(Agent::Chad));
    });
    settle(&mut rt);
    assert_eq!(rt.state.appearance().encode(), chad);
    tap(&mut rt, "agent-sales");
    assert_ne!(rt.state.appearance().encode(), chad);
    for key in ["profile", "face-3", "color-2", "material-item-1", "done"] {
        assert!(rt.accessibility_action(key, Action::Click, None), "{key}");
        rt.frame(0.1);
    }
    let restored = settings::load_appearances(&file);
    assert_eq!(restored[&Agent::Sales].encode(), "Mug\nFlat\nAmber\n");
    assert_eq!(restored[&Agent::Chad].encode(), chad);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), chad);
    tap(&mut rt, "agent-chad");
    for key in ["profile", "face-24", "material-item-1", "color-4", "done"] {
        select(&mut rt, key);
    }
    let restored = settings::load_appearances(&file);
    assert_eq!(restored[&Agent::Chad].encode(), "Meeseeks\nFlat\nTeal\n");
    assert_eq!(restored[&Agent::Sales].encode(), "Mug\nFlat\nAmber\n");
}

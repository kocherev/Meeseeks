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
fn one_finish_survives_reopening_without_changing_agent_shapes_or_colors() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("character");
    let chad = "Star\nGlass\nBlue\n";
    let sales = home.path().join("character-sales");
    std::fs::write(&sales, "Sprout\nFlat\nPink\n").unwrap();
    let mut rt = open(920., 750., 0);
    rt.state.looks = settings::load_appearances(&file);
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFlat\nBlue\n");
    std::fs::write(&file, chad).unwrap();
    rt.update(|s, _| {
        s.preferences = Some(file.clone());
        s.looks = settings::load_appearances(&file);
        s.apply(preview::conversation(Agent::Chad));
    });
    settle(&mut rt);
    assert_eq!(rt.state.appearance().encode(), chad);
    tap(&mut rt, "agent-sales");
    assert_eq!(rt.state.appearance().encode(), "Sprout\nGlass\nPink\n");
    for key in ["profile", "face-3", "color-2", "material-item-1", "done"] {
        select(&mut rt, key);
    }
    rt.state.looks = settings::load_appearances(&file);
    assert_eq!(rt.state.appearance().encode(), "Mug\nFlat\nAmber\n");
    tap(&mut rt, "agent-chad");
    assert_eq!(rt.state.appearance().encode(), "Star\nFlat\nBlue\n");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "Star\nFlat\nBlue\n"
    );
    for key in ["profile", "face-24", "material-item-0", "color-4", "done"] {
        select(&mut rt, key);
    }
    rt.state.looks = settings::load_appearances(&file);
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFluffy\nTeal\n");
    tap(&mut rt, "agent-sales");
    assert_eq!(rt.state.appearance().encode(), "Mug\nFluffy\nAmber\n");
}

#[cfg(feature = "preview")]
#[test]
fn one_finish_covers_pinned_unpinned_and_new_characters() {
    let mut rt = open(920., 750., 0);
    rt.update(|s, _| {
        s.board = roster::Board::examples();
        s.apply(preview::conversation(Agent::Chad));
    });
    rt.frame(0.1);
    let check = |rt: &Runtime<Chat>, material: usize| {
        let finishes = rt
            .effect_slots()
            .map(|slot| slot.data[1] as usize / character::COLORS.len())
            .collect::<Vec<_>>();
        let agents = Agent::ALL.len() + rt.state.board.locals.len();
        assert!(finishes.len() > agents, "{finishes:?}");
        assert!(finishes.iter().all(|&m| m == material), "{finishes:?}");
    };
    for (key, material) in [("agent-chad", 1), ("agent-local-2", 2), ("agent-sales", 0)] {
        select(&mut rt, key);
        select(&mut rt, "profile");
        select(&mut rt, &format!("material-item-{material}"));
        check(&rt, material);
        select(&mut rt, "done");
        check(&rt, material);
    }
    select(&mut rt, "agent-local-2");
    assert_eq!(rt.state.appearance().encode(), "Camera\nFluffy\nPink\n");
    for key in ["profile", "material-item-1", "done", "add-agent"] {
        select(&mut rt, key);
    }
    rt.update(|s, _| s.board.name = TextEdit::new("Willow"));
    rt.frame(0.1);
    select(&mut rt, "create-agent");
    assert_eq!(rt.state.board.locals.len(), 9);
    select(&mut rt, "agent-local-8");
    assert_eq!(rt.state.appearance().material, 1);
    check(&rt, 1);
}

#[cfg(feature = "preview")]
#[test]
fn preview_agents_drag_between_sections_without_losing_a_draft() {
    use rune::TouchPhase;
    let mut rt = open(402., 874., 4);
    rt.set_safe_area([59., 0., 34., 0.]);
    rt.update(|s, tx| {
        s.latest.agents = Agent::ALL.to_vec();
        s.board = roster::Board::examples();
        s.draft = TextEdit::new("Keep this draft");
        s.show_roster(tx);
    });
    settle(&mut rt);
    let [ax, ay, aw, _] = rect(&rt, "settings");
    let [px, py, _, _] = rect(&rt, "add-agent");
    assert!(ax + aw < px && ay == py);
    let pixel = "agent-local-2";
    let chad = "agent-chad";
    assert_eq!(rt.state.board.pinned.len(), 4);
    assert_eq!(rt.state.board.locals.len(), 8);
    assert!(rt.presented("recent-0").is_none());
    let drag = |rt: &mut Runtime<Chat>, target: &str, end: TouchPhase| {
        let [x, y, _, h] = rect(rt, pixel);
        let [dx, dy, dw, dh] = rect(rt, target);
        rt.touch(1, TouchPhase::Started, x + 24., y + h / 2., 0.);
        for _ in 0..40 {
            rt.frame(1. / 60.);
        }
        assert!(rt.state.board.lifted.is_some());
        rt.touch(1, TouchPhase::Moved, dx + dw / 2., dy + dh / 2., 0.8);
        rt.frame(0.02);
        rt.touch(1, end, dx + dw / 2., dy + dh / 2., 0.9);
        settle(rt);
        assert!(rt.state.board.lifted.is_none());
        assert!(rt.state.page == Page::Roster);
        assert_eq!(rt.state.draft.text, "Keep this draft");
    };
    drag(&mut rt, chad, TouchPhase::Cancelled);
    assert_eq!(rt.state.board.pinned.len(), 4);
    drag(&mut rt, chad, TouchPhase::Ended);
    assert_eq!(rt.state.board.pinned.len(), 5);
    assert!(rect(&rt, pixel)[1] < rect(&rt, "unpinned")[1]);
    drag(&mut rt, "agent-local-3", TouchPhase::Ended);
    assert_eq!(rt.state.board.pinned.len(), 4);
    assert!(rect(&rt, pixel)[1] > rect(&rt, "unpinned")[1]);
    tap(&mut rt, "add-agent");
    rt.paste("Chad");
    settle(&mut rt);
    tap(&mut rt, "create-agent");
    assert_eq!(rt.state.board.locals.len(), 8);
    rt.update(|s, _| s.board.name = TextEdit::new("Willow"));
    settle(&mut rt);
    tap(&mut rt, "create-agent");
    assert_eq!(rt.state.board.locals.len(), 9);
    assert!(rt.accessibility_action("agent-local-8", Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.state.bot().name(&rt.state), "Willow");
    assert!(rt.state.draft.text.is_empty());
    rt.update(|s, _| s.draft = TextEdit::new("Local draft"));
    assert!(!rt.state.can_send());
    tap(&mut rt, "back");
    tap(&mut rt, chad);
    assert_eq!(rt.state.draft.text, "Keep this draft");
}

#[test]
fn agents_only_navigation_keeps_the_fold_control_fixed() {
    let mut rt = open(1030., 718., 12);
    settle(&mut rt);
    let toggle = rect(&rt, "toggle-sidebar");
    tap(&mut rt, "toggle-sidebar");
    assert_eq!(rect(&rt, "toggle-sidebar"), toggle);
    tap(&mut rt, "toggle-sidebar");
    assert_eq!(rect(&rt, "toggle-sidebar"), toggle);
    assert!(rt.presented("search").is_none());
    assert!(rt.presented("recent-0").is_none());
    let [_, y, _, height] = rect(&rt, "thread");
    let [_, top, _, header] = rect(&rt, "header");
    assert!(y <= top + 1.);
    assert!(rect(&rt, "header-blur")[3] > header);
    assert!(rt.presented("dock-blur").is_none());
    assert!(y + height <= rect(&rt, "dock")[1] + 1.);
    for key in ["header", "dock", "composer"] {
        let edge = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap();
        assert_eq!(edge.backdrop_blur, 0.);
    }
    rt.set_system_reduced_transparency(true);
    settle(&mut rt);
    assert!(rt.elements().iter().all(|el| el.backdrop_blur == 0.));
}

#[test]
fn scrolling_keeps_messages_under_both_glass_edges_and_clear_at_rest() {
    let mut rt = open(393., 852., 24);
    rt.set_safe_area([59., 0., 34., 0.]);
    settle(&mut rt);
    for key in ["header-blur", "header-core", "dock-blur", "dock-core"] {
        let band = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("Missing {key}"));
        assert!(band.backdrop_blur > 0.);
        assert_eq!(band.rect[2], rect(&rt, "thread")[2]);
    }
    let [_, y, _, h] = rect(&rt, "header-blur");
    let [_, top, _, header] = rect(&rt, "header");
    assert!(y <= 1.);
    assert!(y + h > top + header);
    assert!(rect(&rt, "header-core")[3] < h);
    assert!(rect(&rt, "dock-core")[1] > rect(&rt, "dock-blur")[1]);
    assert!(rect(&rt, "dock-blur")[1] < rect(&rt, "dock")[1]);
    let [_, y, _, h] = rect(&rt, "chad-local-24");
    assert!(y + h <= rect(&rt, "dock")[1]);
    rt.update(|_, tx| tx.scroll_to_y("thread", 0.));
    settle(&mut rt);
    assert!(!rt.state.at_bottom);
    let [_, start, _, height] = rect(&rt, "thread");
    let [_, top, _, header] = rect(&rt, "header");
    let [_, jump, _, button] = rect(&rt, "latest");
    assert!(start <= top + 1.);
    assert!(rect(&rt, "user-local-1")[1] >= top + header);
    assert!(start + height > jump + button);
    rt.set_system_reduced_transparency(true);
    // Let the scroll viewport finish its spring after the inset change.
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    let [_, start, _, height] = rect(&rt, "thread");
    assert!(rt.elements().iter().all(|el| el.backdrop_blur == 0.));
    assert!(start >= top + header);
    assert!(start + height <= rect(&rt, "dock")[1] + 1.);
}

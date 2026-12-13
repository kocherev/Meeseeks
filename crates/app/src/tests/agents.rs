use super::*;
use meeseeks_device::roster::{AgentProfile, Roster};

fn roster_with_main(main: Agent) -> Roster {
    Roster {
        revision: 2,
        main,
        agents: vec![
            AgentProfile {
                id: Agent::Chad,
                name: "Robin".into(),
                role: "Coordinator".into(),
                archived: false,
                soul_revision: 1,
            },
            AgentProfile {
                id: main,
                name: "Écho".into(),
                role: "Researcher".into(),
                archived: false,
                soul_revision: 2,
            },
        ],
    }
}

#[test]
fn a_cached_custom_main_opens_its_own_draft_and_accepts_alerts_after_switching() {
    use meeseeks_device::{Change, Device, Job, pairing};
    use std::{sync::mpsc, time::Duration};

    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("device");
    let main = Agent::generate();
    pairing::local(&dir, home.path()).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let db = Device::open(&dir).await.unwrap();
            db.remember_roster(&roster_with_main(main)).await.unwrap();
            db.draft_for(main, "Research draft").await.unwrap();
            db.draft_for(Agent::Chad, "Coordinator draft")
                .await
                .unwrap();
            db.notifications(true).await.unwrap();
            db.apply(vec![Change {
                hidden: false,
                seq: 1,
                job: Job {
                    id: 1,
                    agent: main,
                    request: "research-1".into(),
                    prompt: "What changed?".into(),
                    output: "Nothing yet.".into(),
                    status: "complete".into(),
                    has_image: false,
                },
            }])
            .await
            .unwrap();
        });
    let base = home.path().join("character");
    std::fs::write(&base, "Star\nGlass\nBlue\n").unwrap();
    let file = home.path().join(format!("character-{}", main.id()));
    std::fs::write(file, "Book\nFlat\nPink\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let state = Chat {
        session: Some(Session::start(home.path().into(), move |data| {
            let _ = tx.send(data);
        })),
        looks: settings::load_appearances(&base),
        preferences: Some(base),
        ..Default::default()
    };
    let mut rt = Runtime::new(state, view, (920., 750.), Env::new(false, 2.));
    let next = |rt: &mut Runtime<Chat>| {
        let data = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        rt.update(|s, tx| s.update(data, tx));
        settle(rt);
    };
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, main);
    assert_eq!(rt.state.draft.text, "Research draft");
    assert_eq!(rt.state.appearance().encode(), "Book\nGlass\nPink\n");
    assert_eq!(rt.state.bot().name(&rt.state), "Écho");
    assert_eq!(rt.state.bot().role(&rt.state), "Researcher");
    rect(&rt, &format!("agent-{}", main.id()));
    assert!(rt.presented("agent-sales").is_none());
    tap(&mut rt, "agent-chad");
    next(&mut rt);
    assert_eq!(rt.state.bot().name(&rt.state), "Robin");
    assert_eq!(rt.state.draft.text, "Coordinator draft");
    assert!(rt.state.latest.jobs.is_empty());
    let route = rt.state.latest.alert_scope.unwrap().route(1);
    rt.update(|s, tx| {
        s.notification(
            Event::OpenJob(notifications::Destination { job: 1, route }),
            tx,
        )
    });
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, main);
    assert_eq!(rt.state.draft.text, "Research draft");
    rect(&rt, "research-1");

    // A fresh pairing can see provisional Chad first. The actor must still supply
    // the actual main's draft and history before we show that conversation.
    rt.set_viewport((393., 852.), 2.);
    rt.update(|s, tx| {
        s.update(Snapshot::default(), tx);
        s.page = Page::Roster;
        s.update(sync(), tx);
        s.update(
            Snapshot {
                agents: vec![Agent::Chad, main],
                roster: Some(roster_with_main(main)),
                ..sync()
            },
            tx,
        );
    });
    assert!(rt.state.blocked() && rt.state.draft.text.is_empty());
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, main);
    assert_eq!(rt.state.draft.text, "Research draft");
    assert!(rt.state.page == Page::Roster);
    tap(&mut rt, &format!("agent-{}", main.id()));
    rect(&rt, "research-1");
}

#[test]
fn a_custom_id_without_roster_metadata_cannot_open_a_legacy_chat() {
    let id = Agent::generate();
    let mut s = Chat::default();
    s.apply(Snapshot {
        agent: id,
        agents: vec![id],
        draft: "Private".into(),
        ..sync()
    });
    assert!(roster::bots(&s).next().is_none());
    assert_eq!(s.bot().name(&s), "Agent");
    assert!(!s.can_send());
}

#[test]
fn an_archived_chat_keeps_its_label_unsent_work_and_recoverable_draft() {
    let main = Agent::generate();
    let roster = roster_with_main(main);
    let mut state = Chat::default();
    state.apply(Snapshot {
        agent: main,
        agents: roster.active().collect(),
        roster: Some(roster),
        draft: "Untouched draft".into(),
        jobs: vec![Message {
            id: None,
            status: "local".into(),
            prompt: "/recall project".into(),
            output: String::new(),
            ..job(1)
        }],
        busy_agents: vec![main],
        ..sync()
    });
    let mut rt = Runtime::new(state, view, (393., 852.), Env::new(false, 2.));
    settle(&mut rt);
    assert!(rt.state.can_send());
    rt.update(|s, tx| {
        let mut data = s.latest.clone();
        let roster = data.roster.as_mut().unwrap();
        roster.revision += 1;
        roster.main = Agent::Chad;
        roster.agents[1].name = "Archive".into();
        roster.agents[1].archived = true;
        data.agents = roster.active().collect();
        s.update(data, tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.latest.agent, main);
    assert_eq!(rt.state.bot().name(&rt.state), "Archive");
    assert_eq!(rt.state.draft.text, "Untouched draft");
    assert!(!rt.state.can_send());
    assert_eq!(roster::mood(&rt.state, main), meeseeks_studio::Mode::Idle);
    rect(&rt, "state-local-1");
    assert!(rt.presented("recovery-local-1").is_none());
    rt.update(|s, _| {
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Default::default()
        })
    });
    settle(&mut rt);
    rect(&rt, &format!("copy-{}", main.id()));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.label.as_deref() == Some("Copy Archive draft"))
    );
}

#[test]
fn a_full_length_identity_leaves_room_for_navigation_and_settings() {
    let text_rect = |rt: &Runtime<Chat>, label: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(label) && !e.exiting)
            .unwrap()
            .rect
    };
    let main = Agent::generate();
    let mut roster = roster_with_main(main);
    let name = "界".repeat(meeseeks_device::roster::MAX_NAME_CHARS);
    let role = "W".repeat(meeseeks_device::roster::MAX_ROLE_CHARS);
    roster.agents[1].name = name.clone();
    roster.agents[1].role = role.clone();
    let mut rt = open(320., 568., 0);
    rt.set_system_text_scale(2.);
    rt.update(|s, _| {
        s.apply(Snapshot {
            agent: main,
            agents: roster.active().collect(),
            roster: Some(roster),
            ..sync()
        });
    });
    settle(&mut rt);
    let back = rect(&rt, "back");
    let profile = rect(&rt, "profile");
    assert!(
        profile[0] >= back[0] + back[2] && profile[0] + profile[2] <= 320.,
        "{profile:?}"
    );
    let title = text_rect(&rt, &name);
    assert!(
        title[0] >= profile[0] && title[0] + title[2] <= profile[0] + profile[2],
        "{title:?}"
    );
    assert!(rect(&rt, "avatar")[0] >= profile[0]);
    rt.update(Chat::show_settings);
    settle(&mut rt);
    for label in [&name, &role] {
        let text = text_rect(&rt, label);
        assert!(text[0] >= 0. && text[0] + text[2] <= 320., "{text:?}");
    }
    rt.update(|s, _| {
        s.draft = TextEdit::new("Keep me");
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Default::default()
        });
    });
    settle(&mut rt);
    let copy = rect(&rt, &format!("copy-{}", main.id()));
    assert!(copy[0] >= 0. && copy[0] + copy[2] <= 320., "{copy:?}");
    let title = text_rect(&rt, &format!("Copy {name} draft"));
    assert!(
        title[0] >= copy[0] && title[0] + title[2] <= copy[0] + copy[2],
        "{title:?}"
    );
}

#[test]
fn only_an_untouched_chad_only_profile_skips_the_phone_roster() {
    for (with_draft, navigated) in [(false, false), (true, false), (false, true)] {
        let mut rt = open(393., 852., 0);
        rt.update(|s, tx| {
            s.page = Page::Roster;
            if navigated {
                s.select(Agent::Chad, tx);
                s.show_roster(tx);
            }
            if with_draft {
                s.draft = TextEdit::new("Keep this");
            }
            let mut roster = roster_with_main(Agent::generate());
            roster.main = Agent::Chad;
            roster.agents.truncate(1);
            s.update(
                Snapshot {
                    agents: vec![Agent::Chad],
                    roster: Some(roster),
                    ..sync()
                },
                tx,
            );
        });
        assert_eq!(rt.state.page == Page::Roster, with_draft || navigated);
        rt.update(|s, tx| {
            s.show_roster(tx);
            s.update(s.latest.clone(), tx);
        });
        assert!(rt.state.page == Page::Roster);
    }
}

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
        db.apply(vec![Change {
            hidden: true,
            seq: 202,
            job: Job {
                id: 202,
                agent: Agent::Sales,
                request: "reminder:task:1:1:202".into(),
                prompt: "Check totals".into(),
                output: "No change".into(),
                status: "complete".into(),
                has_image: false,
            },
        }])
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
    rt.update(|s, tx| s.notification(open_alert(202), tx));
    next(&mut rt);
    assert_eq!(rt.state.latest.agent, Agent::Chad);
    assert!(rt.state.reveal.is_none() && rt.state.requested_older.is_none());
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

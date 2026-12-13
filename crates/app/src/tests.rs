mod agents;
mod recovery;

use super::*;
use crate::session::{Message, Snapshot};
use meeseeks_device::Agent;
use rune::{Env, Runtime, TextEdit, accesskit::Action};

fn job(index: usize) -> Message {
    Message {
        id: Some(index as i64),
        request: format!("local-{index}"),
        prompt: format!("What is the status of batch {index}?"),
        output: "Five matches. **No outreach sent.**".to_owned(),
        status: "complete".to_owned(),
        has_image: false,
        reactions: Default::default(),
    }
}

fn alert(job: i64) -> Event {
    let route = meeseeks_device::AlertScope::for_device("synthetic-A").route(job);
    Event::OpenJob(notifications::Destination { job, route })
}

fn subscribed() -> Snapshot {
    Snapshot {
        notifications: true,
        alert_scope: Some(meeseeks_device::AlertScope::for_device("synthetic-A")),
        ..sync()
    }
}

fn sync() -> Snapshot {
    Snapshot {
        paired: true,
        connected: true,
        ..Snapshot::default()
    }
}

fn open(width: f32, height: f32, jobs: usize) -> Runtime<Chat> {
    let mut state = Chat::default();
    state.apply(Snapshot {
        jobs: (1..=jobs).map(job).collect(),
        ..sync()
    });
    let mut rt = Runtime::new(state, view, (width, height), Env::new(false, 2.));
    rt.frame(0.);
    rt
}

#[test]
fn stale_sync_cannot_erase_a_newer_draft() {
    let mut state = Chat::default();
    state.apply(Snapshot {
        draft: "saved".into(),
        ..sync()
    });
    assert_eq!(state.draft.text, "saved");
    state.pending = Some("saved".into());
    state.draft = TextEdit::new("another idea");
    state.apply(Snapshot {
        sent: Some("saved".into()),
        ..sync()
    });
    assert_eq!(state.draft.text, "another idea");
    assert!(state.pending.is_none());
    state.apply(Snapshot::default());
    assert!(state.draft.text.is_empty());
}

#[test]
fn messages_travel_with_the_keyboard_in_both_directions() {
    let mut rt = open(402., 874., 12);
    rt.set_safe_area([59., 0., 34., 0.]);
    settle(&mut rt);
    settle(&mut rt);
    let y = |rt: &Runtime<Chat>| rect(rt, "chad-local-12")[1];
    let rest = y(&rt);
    let gap = rect(&rt, "dock")[1] - rest;
    let raised = rest - (328. - 34.);
    for (inset, end) in [(328., raised), (0., rest)] {
        let start = y(&rt);
        rt.set_keyboard_inset(inset);
        rt.frame(0.);
        for frame in 1..=18 {
            rt.frame(1. / 60.);
            let bubble = y(&rt);
            assert!(
                (rect(&rt, "dock")[1] - bubble - gap).abs() < 1.,
                "gap changed at frame {frame}"
            );
            if frame == 4 {
                assert!(bubble > start.min(end) && bubble < start.max(end));
            }
        }
        assert!((y(&rt) - end).abs() < 1.);
    }
    rt.set_keyboard_inset(328.);
    rt.frame(0.);
    rt.frame(0.05);
    let midway = y(&rt);
    rt.set_keyboard_inset(0.);
    rt.frame(0.);
    assert!((y(&rt) - midway).abs() < 1.);
    settle(&mut rt);
    assert!((y(&rt) - rest).abs() < 1.);

    rt.set_system_reduced_motion(true);
    rt.set_keyboard_inset(328.);
    rt.frame(0.);
    assert!((y(&rt) - raised).abs() < 1.);
}

#[test]
fn keyboard_dismissal_follows_the_displayed_bar_after_a_late_frame() {
    let mut rt = open(402., 874., 12);
    rt.set_safe_area([59., 0., 34., 0.]);
    rt.set_keyboard_inset(328.);
    settle(&mut rt);
    settle(&mut rt);
    let y = |rt: &Runtime<Chat>| rt.presented("chad-local-12").unwrap().0[1];
    let raised = y(&rt);
    rt.set_keyboard_inset(0.);
    rt.frame(0.);
    // The native bar has already moved by the time Rune draws its first frame.
    for shown in [198., 102., 39., 9., 0.] {
        assert_eq!(
            rt.state.keyboard.get().unwrap().sample(Some(shown)),
            shown > 0.
        );
        rt.frame(1. / 60.);
        let travel = y(&rt) - raised;
        assert!((travel - (294. - shown)).abs() < 1., "{travel} at {shown}");
    }
    // If the native bar disappears while reopening, land at the new target.
    rt.set_keyboard_inset(328.);
    rt.frame(0.);
    assert!(rt.state.keyboard.get().unwrap().sample(Some(100.)));
    rt.frame(1. / 60.);
    assert!((y(&rt) - raised - 194.).abs() < 1.);
    assert!(!rt.state.keyboard.get().unwrap().sample(None));
    rt.frame(1. / 60.);
    assert!((y(&rt) - raised).abs() < 1.);
}

#[test]
fn dismissing_the_keyboard_keeps_the_last_reply_above_the_draft_before_lift() {
    let mut rt = open(402., 874., 12);
    rt.set_safe_area([59., 0., 34., 0.]);
    rt.set_touch_controls(true);
    rt.set_keyboard_inset(328.);
    settle(&mut rt);
    settle(&mut rt);
    let reply = |rt: &Runtime<Chat>| rt.presented("chad-local-12").unwrap().0[1];
    let gap = |rt: &Runtime<Chat>| rt.presented("dock").unwrap().0[1] - reply(rt);
    let raised = reply(&rt);
    let resting = gap(&rt);
    rt.touch(1, rune::TouchPhase::Started, 210., 210., 1.);
    rt.set_keyboard_inset(0.);
    rt.frame(0.);
    let layouts = rt.stats.rebuilds + rt.stats.relayouts;
    for frame in 1..=24 {
        let time = frame as f64 / 60.;
        if frame >= 4 {
            rt.touch(
                1,
                rune::TouchPhase::Moved,
                210.,
                210. + (frame - 3) as f32 * 5.,
                1. + time,
            );
        }
        rt.frame(1. / 60.);
        assert!(reply(&rt) > raised);
        assert!(
            (gap(&rt) - resting).abs() < 1.,
            "frame {frame}, gap {} vs {resting}",
            gap(&rt)
        );
    }
    assert!((reply(&rt) - raised - 294.).abs() < 1.);
    let during = rt.stats.rebuilds + rt.stats.relayouts - layouts;
    assert!(
        during <= 1,
        "{during} full layouts while the keyboard moved"
    );
    rt.touch(1, rune::TouchPhase::Ended, 210., 315., 1.7);
    settle(&mut rt);
    assert!((gap(&rt) - resting).abs() < 1.);

    // Once the keyboard is down, the next swipe must scroll into history.
    rt.touch(2, rune::TouchPhase::Started, 210., 210., 2.);
    rt.touch(2, rune::TouchPhase::Moved, 210., 260., 2.1);
    rt.frame(1. / 60.);
    assert_eq!(rt.scroll_at_bottom("thread"), Some(false));
    rt.touch(2, rune::TouchPhase::Ended, 210., 260., 2.5);
}

#[test]
fn keyboard_dismissal_leaves_a_reader_near_the_end_in_control() {
    let mut rt = open(402., 874., 12);
    rt.set_safe_area([59., 0., 34., 0.]);
    rt.set_touch_controls(true);
    rt.set_keyboard_inset(328.);
    settle(&mut rt);
    settle(&mut rt);
    rt.wheel(210., 210., 40.);
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("thread"), Some(false));
    assert!(rt.presented("latest").is_none());
    let y = |rt: &Runtime<Chat>| rt.presented("user-local-11").unwrap().0[1];
    let start = y(&rt);
    rt.touch(1, rune::TouchPhase::Started, 210., 210., 1.);
    rt.frame(0.);
    rt.touch(1, rune::TouchPhase::Moved, 210., 240., 1.1);
    rt.frame(1. / 60.);
    assert!((y(&rt) - start - 30.).abs() < 1.);
    rt.touch(1, rune::TouchPhase::Ended, 210., 240., 1.5);
}

#[test]
fn keyboard_travel_preserves_the_readers_scroll_position() {
    let mut rt = open(402., 874., 24);
    rt.set_safe_area([59., 0., 34., 0.]);
    rt.update(|_, tx| tx.scroll_to_y("thread", 0.));
    settle(&mut rt);
    settle(&mut rt);
    let first = rect(&rt, "user-local-1")[1];
    for inset in [328., 0.] {
        rt.set_keyboard_inset(inset);
        for _ in 0..24 {
            rt.frame(1. / 60.);
            assert!((rect(&rt, "user-local-1")[1] - first).abs() < 1.);
            assert!(!rt.state.at_bottom);
        }
    }
}

#[test]
fn keyboard_and_home_indicator_do_not_cover_the_editor() {
    for (w, h, area, keyboard) in [
        (393., 852., [59., 0., 34., 0.], 336.),
        (844., 390., [0., 47., 21., 47.], 192.),
        (850., 660., [0.; 4], 0.),
    ] {
        let mut rt = open(w, h, 3);
        rt.set_safe_area(area);
        rt.set_keyboard_inset(keyboard);
        rt.frame(0.1);
        assert!(rt.accessibility_action("message", Action::Focus, None));
        rt.paste("Are you there?");
        rt.frame(0.15);
        assert_eq!(rt.state.draft.text, "Are you there?");
        let [x, y, width, height] = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("message"))
            .unwrap()
            .target;
        assert!(x >= area[3] && x + width <= w - area[1]);
        assert!(
            y >= area[0] && y + height <= h - keyboard.max(area[2]),
            "{y} {height}"
        );
        assert!(rt.accessibility_action("send", Action::Click, None));
        assert_eq!(
            rt.state.draft.text, "Are you there?",
            "A failed send must retain the draft"
        );
    }
}

#[test]
fn narrow_mac_windows_leave_room_for_the_system_titlebar_buttons() {
    let mut rt = open(370., 510., 4);
    let mut chrome = rune::ChromeInsets::default();
    chrome.leading = 80.;
    chrome.height = 62.;
    rt.set_chrome_insets(chrome);
    rt.frame(0.1);
    assert!(rt.presented("search").is_none());
    assert!(rt.presented("settings").is_none());
    for key in ["profile", "search", "query"] {
        if key == "search" {
            tap(&mut rt, "profile");
        }
        if key == "query" {
            assert!(rt.accessibility_action("search", Action::Click, None));
            rt.frame(0.1);
        }
        let item = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap();
        assert!(
            item.rect[0] >= 80. && item.rect[0] + item.rect[2] <= 370.,
            "{key} at {:?}",
            item.rect
        );
    }
}

#[test]
fn a_pasted_invitation_is_never_exposed_in_the_view_tree() {
    let mut state = Chat::default();
    state.apply(Snapshot::default());
    let mut rt = Runtime::new(state, view, (390., 820.), Env::new(false, 2.));
    rt.frame(0.);
    assert!(rt.accessibility_action("invite", Action::Focus, None));
    rt.paste("synthetic-invitation");
    rt.frame(0.1);
    assert_eq!(rt.state.invite.text, "synthetic-invitation");
    assert!(rt.elements().iter().all(|item| {
        [&item.text, &item.label].into_iter().all(|value| {
            value
                .as_ref()
                .is_none_or(|t| !t.contains("synthetic-invitation"))
        })
    }));
}

#[test]
fn an_offline_landscape_draft_with_an_image_stays_above_the_keyboard() {
    let mut rt = open(844., 390., 4);
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("apple/Icon.png");
    let image = cache.file_scaled(&path, 48., 2.);
    image.wait().unwrap();
    rt.set_safe_area([0., 47., 21., 47.]);
    rt.set_keyboard_inset(192.);
    rt.set_system_text_scale(1.25);
    rt.update(|s, _| {
        s.latest.connected = false;
        s.attachment = Some((chat::ImageSource::File(path), image));
        s.draft = TextEdit::new("First line\nSecond line\nThird line");
    });
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    let [_, top, _, height] = rect(&rt, "notice");
    assert!(
        rect(&rt, "thread")[1] >= top + height,
        "History overlaps the network notice"
    );
    for key in ["message", "editor-scroll", "send", "remove-image", "thread"] {
        let el = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap();
        assert!(
            el.rect[1] >= 0. && el.rect[3] > 0. && el.rect[1] + el.rect[3] <= 198.,
            "{key} at {:?}",
            el.rect
        );
    }
    assert!(rt.presented("file").is_none());
    assert!(rt.accessibility_action("remove-image", Action::Click, None));
    settle(&mut rt);
    assert!(rt.presented("remove-image").is_none());
    assert_eq!(rect(&rt, "file")[0], rect(&rt, "composer")[0]);
    assert_eq!(rt.state.draft.text, "First line\nSecond line\nThird line");
}

#[test]
fn large_history_opens_at_the_tail_and_mounts_only_nearby_rows() {
    let rt = open(393., 852., 5_000);
    let rows: Vec<_> = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("local-"))
        .collect();
    assert!(rows.iter().any(|k| k == "local-5000"), "{rows:?}");
    assert!(rows.len() < 100, "mounted {} rows", rows.len());
}

#[test]
fn character_choices_round_trip_and_unknown_values_are_safe() {
    use crate::settings::Appearance;
    let preferred = Appearance {
        character: 23,
        material: 2,
        color: 6,
    };
    assert_eq!(Appearance::load(&preferred.encode()), preferred);
    assert_eq!(
        Appearance::load("unknown\nGlass\nUnknown"),
        Appearance {
            material: 2,
            ..Appearance::default()
        }
    );
    assert_eq!(Appearance::load(""), Appearance::default());
    for &(name, _) in character::COLORS {
        let saved = format!("Meeseeks\nFlat\n{name}\n");
        assert_eq!(Appearance::load(&saved).encode(), saved);
    }
}

#[test]
fn each_character_color_and_material_can_be_selected_from_settings() {
    let mut rt = open(375., 812., 2);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("character");
    rt.state.preferences = Some(file.clone());
    for (i, key) in ["profile", "face-23", "color-6", "material-item-2", "done"]
        .iter()
        .enumerate()
    {
        assert!(rt.accessibility_action(key, Action::Click, None), "{key}");
        rt.frame(0.1 * (i + 1) as f64);
    }
    let appearance = rt.state.appearance();
    assert_eq!(appearance.character, 23);
    assert_eq!(appearance.color, 6);
    assert_eq!(appearance.material, 2);
    assert_eq!(
        settings::Appearance::load(&std::fs::read_to_string(file).unwrap()),
        appearance
    );
    assert!(rt.state.page == Page::Chat);
}

#[test]
fn a_reconnect_notice_does_not_unlock_a_pending_send() {
    let mut state = Chat::default();
    state.apply(sync());
    state.draft = TextEdit::new("Do this once");
    state.pending = Some(state.draft.text.clone());
    state.apply(Snapshot {
        connected: false,
        notice: Some(session::Notice::StopUnconfirmed),
        ..sync()
    });
    assert!(!state.can_send());
    state.apply(Snapshot {
        send_failed: true,
        ..sync()
    });
    assert!(state.can_send());
    assert_eq!(state.draft.text, "Do this once");
}

#[test]
fn pasted_paths_never_trigger_file_access_and_invites_are_cleared() {
    let mut state = Chat {
        invite: TextEdit::new("/some/path.meeseeks").secure(),
        ..Chat::default()
    };
    state.pair();
    assert_eq!(
        state.error.map(|e| e.detail),
        Some("Paste the invitation text or open its file.")
    );
    assert!(state.invite.text.is_empty());
    assert!(!state.pairing);
}

#[test]
fn only_the_original_staging_file_can_be_consumed() {
    use crate::chat::StagedInvitation;
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("pending.meeseeks");
    let other = home.path().join("other.meeseeks");
    std::fs::write(&file, b"first").unwrap();
    let first = StagedInvitation::find(home.path()).unwrap();
    std::fs::rename(&file, &other).unwrap();
    std::fs::write(&file, b"second").unwrap();
    assert!(first.consume().is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"second");
    StagedInvitation::find(home.path())
        .unwrap()
        .consume()
        .unwrap();
    assert!(!file.exists());
    std::os::unix::fs::symlink(&other, &file).unwrap();
    assert!(StagedInvitation::find(home.path()).is_none());
}

#[test]
fn search_shows_matching_turn_and_opens_it_in_context() {
    let mut rt = open(393., 852., 600);
    tap(&mut rt, "profile");
    assert!(rt.accessibility_action("search", Action::Click, None));
    rt.frame(0.1);
    assert!(rt.accessibility_action("query", Action::Focus, None));
    rt.paste("BATCH 42?");
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    let results: Vec<_> = rt
        .elements()
        .into_iter()
        .filter_map(|row| row.key)
        .filter(|key| key.starts_with("local-"))
        .collect();
    assert_eq!(results, ["local-42"]);
    assert!(rt.accessibility_action("locate-local-42", Action::Click, None));
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    assert!(rt.state.page == Page::Chat);
    assert!(rt.state.query.text.is_empty());
    let row = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("local-42"))
        .expect("row mounted in history");
    assert!((62.0..755.0).contains(&row.rect[1]), "{:?}", row.rect);
}

#[test]
fn an_alert_tap_reveals_an_unmounted_turn_after_cold_start() {
    let mut rt = Runtime::new(Chat::default(), view, (390., 820.), Env::new(false, 2.));
    rt.frame(0.);
    rt.update(|s, tx| s.notification(alert(115), tx));
    assert_eq!(rt.state.reveal.as_ref().map(|link| link.job), Some(115));
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                jobs: (1..=400).map(job).collect(),
                ..subscribed()
            },
            tx,
        )
    });
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    let row = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("local-115"))
        .expect("the selected record is mounted");
    assert!((62.0..730.0).contains(&row.rect[1]), "{:?}", row.rect);
    assert!(rt.state.reveal.is_none());
}

#[test]
fn a_newer_outbox_receipt_cannot_expire_a_cold_alert() {
    let mut rt = Runtime::new(Chat::default(), view, (390., 820.), Env::new(false, 2.));
    let mut queued = job(12);
    queued.status = "queued".into();
    queued.output.clear();
    rt.update(|s, tx| {
        s.page = Page::Roster;
        s.notification(alert(11), tx);
        s.update(
            Snapshot {
                connected: false,
                jobs: vec![job(10), queued.clone()],
                ..subscribed()
            },
            tx,
        );
    });
    assert!(rt.state.page == Page::Roster);
    assert_eq!(rt.state.reveal.as_ref().map(|link| link.job), Some(11));

    rt.update(|s, tx| {
        s.update(
            Snapshot {
                jobs: vec![job(10), job(11), queued],
                ..subscribed()
            },
            tx,
        )
    });
    settle(&mut rt);
    assert!(rt.state.page == Page::Chat && rt.state.reveal.is_none());
    rect(&rt, "local-11");
}

#[test]
fn logout_requires_confirmation_and_cancel_keeps_the_chat() {
    let mut rt = open(390., 820., 1);
    for key in ["profile", "logout", "cancel-logout", "done"] {
        assert!(rt.accessibility_action(key, Action::Click, None), "{key}");
        rt.frame(0.1);
    }
    assert!(rt.state.page == Page::Chat);
    assert!(rt.state.latest.paired);
    assert_eq!(rt.state.latest.jobs.len(), 1);
}

#[test]
fn sign_out_blocks_edits_until_the_device_reports_the_outcome() {
    use std::{sync::mpsc, time::Duration};
    let home = tempfile::tempdir().unwrap();
    meeseeks_device::pairing::local(&home.path().join("device"), home.path()).unwrap();
    let (tx, rx) = mpsc::channel();
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut rt = open(920., 750., 1);
    rt.state.session = Some(Session::start(home.path().into(), move |data| {
        let _ = tx.send(data);
    }));
    rt.state.apply(next());
    assert!(rt.accessibility_action("message", Action::Focus, None));
    rt.paste("Keep this draft.");
    for key in ["profile", "logout", "confirm-logout"] {
        assert!(rt.accessibility_action(key, Action::Click, None), "{key}");
        rt.frame(0.1);
    }
    // Hold the real offline result while an unrelated, already queued update lands.
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                jobs: vec![job(1)],
                send_failed: true,
                notice: Some(session::Notice::SendFailed),
                ..subscribed()
            },
            tx,
        )
    });
    settle(&mut rt);
    for key in ["cancel-logout", "done", "agent-chad"] {
        rt.accessibility_action(key, Action::Click, None);
        rt.frame(0.1);
    }
    rt.update(|s, tx| s.notification(alert(1), tx));
    rt.accessibility_action("message", Action::Focus, None);
    rt.paste("Lost after sign-out.");
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "Keep this draft.");
    assert!(!rt.state.can_send());
    for key in [Key::Escape, Key::Command('f'), Key::Command(',')] {
        rt.update(|s, tx| assert!(s.key(&key.into(), tx)));
        rt.frame(0.1);
        assert!(rt.state.page == Page::SignOut);
    }
    for key in [
        "cancel-logout",
        "confirm-logout",
        "done",
        "agent-chad",
        "message",
    ] {
        assert!(rt.presented(key).is_none(), "{key}");
    }
    rt.update(|s, tx| s.update(next(), tx));
    settle(&mut rt);
    assert!(rt.state.latest.paired && rt.state.latest.notice.is_some());
    assert!(rt.state.can_send());
    assert!(rt.presented("cancel-logout").is_some());
    assert!(rt.accessibility_action("confirm-logout", Action::Click, None));
    rt.frame(0.1);
    assert!(!rt.state.can_send());
    rt.update(|s, tx| s.update(Snapshot::default(), tx));
    // Rune can also deliver a previously tapped button after the account was removed.
    assert!(!rt.state.dispatch(Command::Logout));
    settle(&mut rt);
    assert!(rt.presented("invite").is_some());
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn a_picked_photo_lives_with_its_draft_and_never_moves_to_a_different_chat() {
    let mut rt = open(393., 852., 1);
    rt.state.images = Some(ImageCache::new(std::sync::Arc::new(|| {})));
    let photo = || {
        let path = tempfile::Builder::new()
            .suffix(".jpg")
            .tempfile()
            .unwrap()
            .into_temp_path();
        std::fs::copy("apple/Icon.png", &path).unwrap();
        path
    };
    let file = photo();
    let saved = file.to_path_buf();
    rt.update(move |s, tx| s.receive_photo(s.routes.generation, Ok(file), tx));
    let original = rt.state.attachment.as_ref().unwrap();
    assert_eq!(original.0.path(), saved);
    assert_eq!(original.1.wait().unwrap(), [144, 144]);
    let stale = photo();
    let other = stale.to_path_buf();
    rt.update(move |s, tx| s.receive_photo(s.routes.generation + 1, Ok(stale), tx));
    assert!(!other.exists());
    assert!(saved.exists());
    rt.state.attachment = None;
    assert!(!saved.exists());
}

#[test]
fn the_picker_inserts_reviewable_text_and_limits_image_preview_size() {
    let mut rt = open(393., 852., 1);
    rt.state.images = Some(ImageCache::new(std::sync::Arc::new(|| {})));
    let pick = |rt: &mut Runtime<Chat>, file| {
        assert!(rt.accessibility_action("file", Action::Click, None));
        rt.frame(0.1);
        rt.resolve_file_dialog(Some(file)).unwrap();
        rt.frame(0.1);
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("test.md");
    std::fs::write(&path, "Draft only.").unwrap();
    pick(&mut rt, path.clone());
    assert_eq!(rt.state.draft.text, "test.md\nDraft only.");
    std::fs::write(&path, vec![b'a'; 48 * 1024]).unwrap();
    pick(&mut rt, path);
    assert!(rt.state.error.unwrap().detail.contains("48 KiB"));
    assert_eq!(rt.state.draft.text, "test.md\nDraft only.");
    let png = folder.path().join("photo.png");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("apple/Icon.png"),
        &png,
    )
    .unwrap();
    let link = folder.path().join("link.png");
    std::os::unix::fs::symlink(&png, &link).unwrap();
    pick(&mut rt, link);
    assert!(rt.state.attachment.is_none());
    assert_eq!(rt.state.error.unwrap().title, "That’s not a file");
    pick(&mut rt, png);
    let (_, image) = rt.state.attachment.as_ref().unwrap();
    assert_eq!(image.wait().unwrap(), [144, 144]);
    assert!(rt.state.can_send());
    assert!(rt.accessibility_action("remove-image", Action::Click, None));
    rt.frame(0.1);
    assert!(rt.state.attachment.is_none());
    assert_eq!(rt.state.draft.text, "test.md\nDraft only.");
}

#[test]
fn focus_and_visibility_resume_a_stalled_client_once() {
    use std::{sync::mpsc, time::Duration};
    use tokio::{net::UnixListener, time::timeout};

    let home = tempfile::tempdir().unwrap();
    meeseeks_device::pairing::local(&home.path().join("device"), home.path()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let listener = UnixListener::bind(home.path().join("device.sock")).unwrap();
        let (tx, snapshots) = mpsc::channel();
        let mut rt = open(393., 852., 0);
        let session = Session::start(home.path().to_owned(), move |view| {
            let _ = tx.send(view);
        });
        let path = session.path_updates();
        rt.state.session = Some(session);
        let limit = Duration::from_secs(3);
        let initial = snapshots.recv_timeout(limit).unwrap();
        rt.update(|s, tx| s.update(initial, tx));
        let _first = timeout(limit, listener.accept()).await.unwrap().unwrap();
        path(true);
        path(false);
        rt.update(|s, tx| s.resume(false, tx));
        let quiet = Duration::from_millis(300);
        assert!(timeout(quiet, listener.accept()).await.is_err());

        rt.update(|s, tx| s.resume(true, tx));
        let _second = timeout(limit, listener.accept()).await.unwrap().unwrap();
        rt.update(|s, tx| s.resume(true, tx));
        assert!(timeout(quiet, listener.accept()).await.is_err());
    });
}

#[test]
fn offline_client_loads_older_matches_and_commits_one_send_before_restart() {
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
        let events = (1..=421)
            .map(|seq| {
                let m = job(seq as usize);
                Change {
                    hidden: false,
                    seq,
                    job: Job {
                        agent: Agent::Chad,
                        id: seq,
                        request: m.request,
                        prompt: m.prompt,
                        output: m.output,
                        status: m.status,
                        has_image: false,
                    },
                }
            })
            .collect();
        assert!(!db.apply(events).await.unwrap());
    });
    let (tx, rx) = mpsc::channel();
    let wait = Duration::from_secs(5);
    let mut rt = open(393., 852., 0);
    rt.state.session = Some(Session::start(home.path().into(), move |snapshot| {
        tx.send(snapshot).unwrap()
    }));
    let next = |rt: &mut Runtime<Chat>| {
        let data = rx.recv_timeout(wait).expect("snapshot from local client");
        assert!(data.paired && !data.connected, "{:?}", data.notice);
        rt.update(|state, tx| state.update(data, tx));
        rt.frame(0.1);
    };
    next(&mut rt);
    assert!(rt.state.latest.has_more);
    tap(&mut rt, "profile");
    assert!(rt.accessibility_action("search", Action::Click, None));
    rt.frame(0.1);
    assert!(rt.accessibility_action("query", Action::Focus, None));
    rt.paste("batch 2?");
    rt.frame(0.1);
    assert_eq!(rt.state.matches.as_deref(), Some([].as_slice()));
    assert!(rt.accessibility_action("earlier", Action::Click, None));
    rt.frame(0.1);
    assert!(rt.state.requested_older.is_some());
    while rt.state.latest.has_more {
        next(&mut rt);
    }
    assert_eq!(rt.state.matches.as_deref(), Some([1].as_slice()));
    assert!(rt.accessibility_action("close-search", Action::Click, None));
    rt.frame(0.1);
    assert!(rt.accessibility_action("message", Action::Focus, None));
    rt.paste("Save this once.");
    rt.frame(0.1);
    let ([x, y, width, height], _) = rt.presented("send").unwrap();
    let (x, y) = (x + width / 2., y + height / 2.);
    for t in [1.0, 1.12] {
        rt.touch(1, rune::TouchPhase::Started, x, y, t);
        rt.frame(0.04);
        rt.touch(1, rune::TouchPhase::Ended, x, y, t + 0.04);
        rt.frame(0.04);
        assert!(rt.state.pending.is_some());
    }
    next(&mut rt);
    assert!(rt.state.draft.text.is_empty());
    drop(rt);
    assert!(matches!(
        rx.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    runtime.block_on(async {
        let db = Device::open(&dir).await.unwrap();
        let messages = db.timeline(2).await.unwrap();
        assert_eq!(messages.iter().filter(|m| m.status == "local").count(), 1);
        assert_eq!(messages.last().unwrap().prompt, "Save this once.");
        assert_eq!(db.preferences().await.unwrap().0, "");
    });
}

fn rect(rt: &Runtime<Chat>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
        .unwrap_or_else(|| panic!("Missing {key}"))
        .rect
}

fn settle(rt: &mut Runtime<Chat>) {
    for _ in 0..24 {
        rt.frame(1. / 60.);
    }
}

fn tap(rt: &mut Runtime<Chat>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2., y + h / 2.);
    rt.touch(1, rune::TouchPhase::Started, x, y, 1.);
    rt.frame(0.04);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 1.04);
    settle(rt);
}

#[test]
fn folded_duo_uses_the_free_rail_and_opens_both_panes_without_losing_the_draft() {
    let mut rt = open(466., 678., 2);
    rt.set_safe_area([0., 84., 20., 0.]);
    rt.state.draft = TextEdit::new("Keep this");
    for _ in 0..3 {
        settle(&mut rt);
    }
    let [fx, fy, fw, fh] = rect(&rt, "file");
    let [cx, cy, cw, ch] = rect(&rt, "composer");
    assert_eq!((fw, fh, ch), (44., 44., 44.));
    assert!((fx - cx).abs() < 1.);
    assert!((fy - cy).abs() < 1. && (fy + fh - cy - ch).abs() < 1.);
    assert!(fx >= 8. && cx + cw <= 382. && cw >= 300.);
    assert!(rt.presented("settings").is_none());
    assert!(rt.presented("search").is_none());
    let [x, y, w, _] = rect(&rt, "back");
    assert!(x >= 382. && x + w <= 466. && y >= 232.);
    tap(&mut rt, "back");
    let [ax, ay, aw, ah] = rect(&rt, "settings");
    assert!(ax < 24. && ay < 24. && aw >= 44. && ah >= 44.);
    assert!(rt.presented("search").is_none());
    rect(&rt, "roster");
    assert!(rt.presented("message").is_none());
    tap(&mut rt, "settings");
    tap(&mut rt, "done");
    tap(&mut rt, "agent-chad");
    assert_eq!(rt.state.draft.text, "Keep this");
    rt.set_viewport((951., 669.), 2.);
    settle(&mut rt);
    let [x, _, w, _] = rect(&rt, "roster");
    let [left, _, width, _] = rect(&rt, "thread");
    assert!(x + w <= left && left + width <= 867.);
    assert!(rt.presented("back").is_none());
    assert_eq!(rt.state.draft.text, "Keep this");
    rt.set_viewport((466., 678.), 2.);
    rt.set_keyboard_inset(308.);
    settle(&mut rt);
    let [_, y, _, h] = rect(&rt, "file");
    assert!(y >= 160. && y + h <= 370.);
    assert!(rt.presented("roster").is_none());
    assert_eq!(rt.state.draft.text, "Keep this");
}

#[test]
fn desktop_has_a_roster_and_frosted_controls_with_a_solid_accessibility_fallback() {
    let mut rt = open(920., 750., 4);
    let [x, _, w, _] = rect(&rt, "agent-chad");
    assert!(x + w < rect(&rt, "thread")[0]);
    let sidebar = rect(&rt, "roster");
    assert!(
        sidebar[2] <= 240. && sidebar[2] >= 190.,
        "roster should be about a quarter of 920pt, got {}",
        sidebar[2]
    );
    for reduced in [false, true] {
        rt.set_system_reduced_transparency(reduced);
        settle(&mut rt);
        for key in ["composer", "profile", "settings", "file", "send"] {
            let item = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
                .unwrap();
            assert_eq!(
                item.backdrop_blur > 0.,
                !reduced && matches!(key, "profile" | "settings"),
                "{key}"
            );
        }
    }
}

#[test]
fn hold_reacts_to_the_correct_message_and_a_second_tap_can_remove_it() {
    use session::{Reaction, Side};
    let mut rt = open(393., 852., 3);
    settle(&mut rt);
    let [x, y, w, h] = rect(&rt, "chad-local-2");
    let (x, y) = (x + w / 2., y + h / 2.);
    rt.touch(1, rune::TouchPhase::Started, x, y, 1.);
    settle(&mut rt);
    assert!(rt.presented("reactions").is_none());
    settle(&mut rt);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 1.8);
    settle(&mut rt);
    let [left, top, width, height] = rect(&rt, "reactions");
    assert!(left >= 0. && left + width <= 393. && top >= 50. && top + height <= 790.);
    tap(&mut rt, "react-0");
    let turn = &rt.state.latest.jobs[1];
    assert_eq!(turn.reaction(Side::Chad), Some(Reaction::Up));
    assert_eq!(turn.reaction(Side::User), None);
    assert_eq!(rt.state.latest.jobs[0].reaction(Side::Chad), None);
    tap(&mut rt, "badge-chad-local-2");
    tap(&mut rt, "react-1");
    assert_eq!(
        rt.state.latest.jobs[1].reaction(Side::Chad),
        Some(Reaction::Down)
    );
    tap(&mut rt, "badge-chad-local-2");
    tap(&mut rt, "react-1");
    assert_eq!(rt.state.latest.jobs[1].reaction(Side::Chad), None);
    assert!(rt.presented("badge-chad-local-2").is_none());
}

#[test]
fn a_scroll_or_a_short_tap_cannot_react_and_desktop_secondary_click_can() {
    let mut rt = open(920., 750., 30);
    settle(&mut rt);
    tap(&mut rt, "user-local-30");
    assert!(rt.presented("reactions").is_none());
    let [x, y, w, h] = rect(&rt, "user-local-30");
    let (x, y) = (x + w / 2., y + h / 2.);
    rt.touch(2, rune::TouchPhase::Started, x, y, 2.);
    rt.touch(2, rune::TouchPhase::Moved, x, y + 40., 2.08);
    settle(&mut rt);
    settle(&mut rt);
    rt.touch(2, rune::TouchPhase::Ended, x, y + 40., 3.);
    settle(&mut rt);
    assert!(rt.presented("reactions").is_none());
    let [x, y, w, h] = rect(&rt, "user-local-30");
    rt.secondary_down(x + w / 2., y + h / 2.);
    rt.secondary_up(x + w / 2., y + h / 2.);
    settle(&mut rt);
    tap(&mut rt, "react-2");
    assert_eq!(
        rt.state.latest.jobs[29].reactions.user,
        Some(session::Reaction::Heart)
    );
}

#[test]
fn wrapped_draft_spans_both_fixed_actions_and_closes_when_it_fits() {
    for reduced in [false, true] {
        let mut rt = open(393., 852., 1);
        rt.set_system_reduced_motion(reduced);
        settle(&mut rt);
        assert!(rt.accessibility_action("message", Action::Focus, None));
        rt.paste("Check the hours");
        settle(&mut rt);
        let inline = rect(&rt, "composer");
        let plus = rect(&rt, "file");
        let send = rect(&rt, "send");
        rt.paste(" and suggest two times for Friday afternoon.");
        let mut heights = Vec::new();
        for _ in 0..24 {
            rt.frame(1. / 60.);
            let [_, y, _, h] = rect(&rt, "composer");
            assert!(
                (y + h - inline[1] - inline[3]).abs() < 0.5,
                "composer bottom moved to {}",
                y + h
            );
            heights.push(h);
            for (key, anchor) in [("file", plus), ("send", send)] {
                let r = rect(&rt, key);
                assert!(
                    (r[0] - anchor[0]).abs() < 1. && (r[1] - anchor[1]).abs() < 1.,
                    "{key} moved {r:?}"
                );
            }
        }
        let [x, y, w, h] = rect(&rt, "editor-scroll");
        assert!(
            x < plus[0] + plus[2] / 2. && x + w > send[0] + send[2] / 2. && y + h <= plus[1],
            "editor {x} {y} {w} {h} plus {plus:?}"
        );
        let expanded = rect(&rt, "composer")[3];
        assert!(expanded - inline[3] - h < 16.);
        let between = heights
            .iter()
            .filter(|&&h| h > inline[3] + 0.5 && h < expanded - 0.5)
            .count();
        if reduced {
            assert_eq!(between, 0);
        } else {
            assert!(between >= 3, "{heights:?}");
        }
        rt.key(KeyEvent {
            key: Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.frame(0.);
        rt.paste("Short");
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "Short");
        assert_eq!(rect(&rt, "composer"), inline);
    }
}

#[test]
fn attachment_and_field_share_visible_edges_and_align_to_the_last_line_after_wrap() {
    for (w, h, area, expected) in [
        (375., 812., [47., 0., 34., 0.], 44.),
        (920., 750., [0.; 4], 38.),
        (370., 560., [0.; 4], 38.),
    ] {
        let mut rt = open(w, h, 1);
        rt.set_safe_area(area);
        for _ in 0..3 {
            settle(&mut rt);
        }
        let [x, y, width, height] = rect(&rt, "composer");
        let [fx, fy, fw, fh] = rect(&rt, "file");
        let [sx, sy, sw, sh] = rect(&rt, "send");
        let [ex, _, ew, _] = rect(&rt, "editor-scroll");
        assert!(ex >= fx + fw && ex + ew <= sx + 0.5);
        assert!(ew >= width - 2. * expected - 10.);
        assert_eq!(height, expected);
        assert_eq!((fw, fh), (expected, expected));
        assert!(sw >= expected && sh >= expected);
        assert!((fx - x).abs() < 1. && (sx + sw - (x + width)).abs() < 1.);
        assert!((fy - y).abs() < 0.5 && (fy + fh - y - height).abs() < 0.5);
        assert!((sy + sh / 2. - y - height / 2.).abs() < 0.5);
        assert!(rt.accessibility_action("message", Action::Focus, None));
        rt.paste("A short reply");
        settle(&mut rt);
        assert_eq!(rect(&rt, "composer")[3], height);
        rt.paste("\nTwo");
        settle(&mut rt);
        let second = rect(&rt, "composer")[3];
        rt.paste("\nThree");
        settle(&mut rt);
        let third = rect(&rt, "composer")[3];
        assert!(third > second && second > height);
        assert!((third - second - rect(&rt, "editor-scroll")[3] / 3.).abs() < 1.);
        let [left, _, width, _] = rect(&rt, "editor-scroll");
        assert!(left < ex && width > ew);
        assert!((rect(&rt, "file")[1] - rect(&rt, "send")[1]).abs() < 1.);
    }
}

fn open_picker(rt: &mut Runtime<Chat>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    rt.secondary_down(x + w / 2., y + h / 2.);
    rt.secondary_up(x + w / 2., y + h / 2.);
    settle(rt);
    rect(rt, "reactions");
}

#[test]
fn a_chat_opened_on_the_inner_screen_survives_folding_with_a_picker_open() {
    let mut rt = open(466., 678., 2);
    rt.set_safe_area([0., 84., 20., 0.]);
    rt.update(Chat::show_roster);
    settle(&mut rt);
    assert!(rt.presented("thread").is_none());
    rt.set_viewport((951., 669.), 2.);
    settle(&mut rt);
    rt.update(|s, tx| {
        s.draft = TextEdit::new("Still here");
        s.changed(tx);
    });
    open_picker(&mut rt, "chad-local-2");
    rt.set_viewport((466., 678.), 2.);
    settle(&mut rt);
    assert!(rt.presented("thread").is_some());
    assert_eq!(rt.state.draft.text, "Still here");
    tap(&mut rt, "react-2");
    assert_eq!(
        rt.state.latest.jobs[1].reactions.chad,
        Some(session::Reaction::Heart)
    );
}

#[test]
fn a_new_window_of_messages_cannot_orphan_a_reaction_menu() {
    let mut rt = open(393., 852., 200);
    rt.update(|_, tx| tx.scroll_to_y("thread", 0.));
    settle(&mut rt);
    open_picker(&mut rt, "chad-local-1");
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                jobs: (2..=201).map(job).collect(),
                ..sync()
            },
            tx,
        )
    });
    settle(&mut rt);
    assert!(rt.state.picker.is_none());
    assert!(rt.presented("reactions").is_none());
    rt.update(|_, tx| tx.scroll_to_bottom("thread"));
    settle(&mut rt);
    open_picker(&mut rt, "user-local-201");
}

#[test]
fn search_rechecks_the_current_window_after_a_visit_to_settings() {
    let mut rt = open(920., 750., 3);
    rt.update(Chat::show_search);
    settle(&mut rt);
    rt.update(|s, tx| {
        s.query = TextEdit::new("batch 2?");
        s.query_changed(tx);
    });
    assert_eq!(rt.state.matches.as_deref(), Some([1].as_slice()));
    rt.update(Chat::show_settings);
    rt.update(|s, tx| {
        s.update(
            Snapshot {
                jobs: (2..=4).map(job).collect(),
                ..sync()
            },
            tx,
        )
    });
    rt.update(Chat::show_search);
    settle(&mut rt);
    assert_eq!(rt.state.matches.as_deref(), Some([0].as_slice()));
    rect(&rt, "local-2");
    assert!(rt.presented("local-3").is_none());
}

#[test]
fn explicit_navigation_takes_priority_over_a_notification_waiting_for_sync() {
    let mut rt = open(390., 820., 10);
    rt.state.apply(Snapshot {
        jobs: (1..=10).map(job).collect(),
        ..subscribed()
    });
    rt.update(|s, tx| s.notification(alert(11), tx));
    assert_eq!(rt.state.reveal.as_ref().map(|link| link.job), Some(11));
    rt.update(Chat::show_search);
    rt.update(|s, tx| {
        s.query = TextEdit::new("batch 9?");
        s.query_changed(tx);
        s.update(
            Snapshot {
                jobs: (1..=11).map(job).collect(),
                ..subscribed()
            },
            tx,
        );
    });
    settle(&mut rt);
    assert!(rt.state.page == Page::Search);
    assert_eq!(rt.state.query.text, "batch 9?");
    assert!(rt.state.reveal.is_none());
}

#[test]
fn opening_a_tall_turn_keeps_its_first_line_clear_of_the_header() {
    let mut rt = open(393., 570., 8);
    rt.update(|s, tx| {
        s.apply(Snapshot {
            jobs: (1..=8).map(job).collect(),
            ..subscribed()
        });
        s.latest.jobs[3].output = "A long answer that spans many lines. ".repeat(100);
        s.notification(alert(4), tx);
    });
    for _ in 0..3 {
        settle(&mut rt);
    }
    let [_, y, _, h] = rect(&rt, "header");
    let [_, top, _, _] = rect(&rt, "user-local-4");
    assert!(
        top >= y + h && top < 300.,
        "prompt {top}, bottom of header {}",
        y + h
    );
}

#[test]
fn an_old_alert_cannot_open_another_pairings_job_with_the_same_number() {
    for cold in [true, false] {
        let mut state = Chat {
            page: Page::Roster,
            ..Chat::default()
        };
        let data = Snapshot {
            jobs: vec![job(1)],
            alert_scope: Some(meeseeks_device::AlertScope::for_device("synthetic-B")),
            ..subscribed()
        };
        if !cold {
            state.apply(data.clone());
        }
        let mut rt = Runtime::new(state, view, (390., 820.), Env::new(false, 2.));
        rt.update(|s, tx| s.notification(alert(1), tx));
        rt.update(|s, tx| s.update(data, tx));
        settle(&mut rt);
        assert!(rt.state.page == Page::Roster && rt.state.reveal.is_none());
    }
}

fn receive(rt: &mut Runtime<Chat>, status: &str, output: &str) {
    rt.update(|s, tx| {
        let mut next = s.latest.clone();
        let job = next.jobs.last_mut().unwrap();
        job.status = status.into();
        job.output = output.into();
        s.update(next, tx);
    });
    rt.frame(1. / 60.);
}

#[test]
fn unfinished_text_never_becomes_a_message_a_search_hit_or_a_reaction_target() {
    let mut rt = open(393., 852., 1);
    for fragment in ["unpublished", "unpublished draft"] {
        receive(&mut rt, "running", fragment);
        settle(&mut rt);
        assert!(rt.elements().iter().all(|el| {
            !el.text
                .as_deref()
                .is_some_and(|v| v.contains("unpublished"))
        }));
        assert!(rt.presented("chad-local-1").is_none());
        rect(&rt, "typing-local-1");
        rect(&rt, "stop-1");
    }
    rt.update(Chat::show_search);
    rt.update(|s, tx| {
        s.query = TextEdit::new("unpublished");
        s.query_changed(tx);
    });
    assert_eq!(rt.state.matches.as_deref(), Some([].as_slice()));
}

#[test]
fn a_complete_reply_arrives_in_one_bubble_and_does_not_replay_on_refresh() {
    let mut rt = open(920., 750., 2);
    receive(&mut rt, "running", "");
    settle(&mut rt);
    let result = "One finished message.";
    receive(&mut rt, "complete", result);
    rt.frame(1. / 60.);
    let reply = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("chad-local-2"))
        .unwrap();
    assert!(
        reply.fill.a > 0. && reply.radius >= 16.,
        "A reply needs a visible bubble"
    );
    assert!(
        reply.opacity > 0. && reply.opacity < 1.,
        "Missing entrance, opacity {}",
        reply.opacity
    );
    assert!(
        reply.rect[1] > reply.target[1],
        "The reply should settle upwards"
    );
    assert!(rt.presented("typing-local-2").is_none());
    let thread_left = rect(&rt, "thread")[0];
    let (messages, previews): (Vec<_>, Vec<_>) = rt
        .elements()
        .into_iter()
        .filter(|el| el.text.as_deref() == Some(result))
        .partition(|el| el.rect[0] >= thread_left);
    assert_eq!(messages.len(), 1);
    assert!(
        previews.is_empty(),
        "A reply belongs only in the conversation"
    );
    settle(&mut rt);
    let (at_rest, alpha) = rt.presented("chad-local-2").unwrap();
    assert_eq!(alpha, 1.);
    assert!((at_rest[1] - reply.target[1]).abs() < 0.5);
    receive(&mut rt, "complete", result);
    assert_eq!(rt.presented("chad-local-2").unwrap(), (at_rest, 1.));
    rt.update(Chat::show_settings);
    settle(&mut rt);
    rt.update(Chat::enter_chat);
    rt.frame(1. / 60.);
    assert_eq!(rt.presented("chad-local-2").unwrap().1, 1.);
}

#[test]
fn a_fast_reply_still_enters_if_one_sync_skips_running() {
    for pending in ["local", "queued"] {
        let mut rt = open(390., 820., 1);
        receive(&mut rt, pending, "");
        settle(&mut rt);
        receive(&mut rt, "complete", "Done.");
        rt.frame(1. / 60.);
        let (_, alpha) = rt.presented("chad-local-1").unwrap();
        assert!(alpha > 0. && alpha < 1., "No entrance after {pending}");
    }
}

#[test]
fn reconnecting_does_not_replay_messages_that_finished_offline() {
    let mut rt = open(390., 820., 1);
    receive(&mut rt, "running", "");
    rt.update(|s, tx| {
        let mut next = s.latest.clone();
        next.connected = false;
        s.update(next, tx);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        let mut next = s.latest.clone();
        next.connected = true;
        next.jobs[0].status = "complete".into();
        next.jobs[0].output = "Done while away.".into();
        s.update(next, tx);
    });
    rt.frame(1. / 60.);
    assert_eq!(rt.presented("chad-local-1").unwrap().1, 1.);
}

#[test]
fn reduced_motion_and_restored_history_do_not_move_the_reply() {
    let mut rt = open(390., 820., 1);
    assert_eq!(rt.presented("chad-local-1").unwrap().1, 1.);
    rt.set_system_reduced_motion(true);
    receive(&mut rt, "running", "");
    settle(&mut rt);
    receive(&mut rt, "complete", "A short answer.");
    for _ in 0..15 {
        let reply = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("chad-local-1"))
            .unwrap();
        assert!((reply.rect[1] - reply.target[1]).abs() < 0.5);
        rt.frame(1. / 60.);
    }
    assert_eq!(rt.presented("chad-local-1").unwrap().1, 1.);
}

fn due_reminder() -> Message {
    let mut due = job(2);
    due.request = format!("{}1:1797104400000", meeseeks_device::reminder::DELIVERY);
    due.prompt = "Reminder 1".into();
    due.output = "Reminder · Check the kettle".into();
    due
}

fn deliver_reminder(rt: &mut Runtime<Chat>) -> String {
    let due = due_reminder();
    let key = format!("chad-{}", due.request);
    rt.update(|s, tx| {
        let mut next = s.latest.clone();
        next.connected = true;
        next.jobs.push(due);
        next.jobs.sort_by_key(|row| row.id);
        s.update(next, tx);
    });
    rt.frame(1. / 60.);
    rt.frame(1. / 60.);
    key
}

#[test]
fn a_live_reminder_enters_once_like_a_finished_reply() {
    let mut rt = open(393., 852., 1);
    let key = deliver_reminder(&mut rt);
    let (start, alpha) = rt.presented(&key).unwrap();
    assert!(
        alpha > 0. && alpha < 1.,
        "Missing entrance, opacity {alpha}"
    );
    settle(&mut rt);
    let (end, alpha) = rt.presented(&key).unwrap();
    assert!(start[1] > end[1]);
    assert_eq!(alpha, 1.);
    receive(&mut rt, "complete", &due_reminder().output);
    assert_eq!(rt.presented(&key).unwrap(), (end, 1.));
}

#[test]
fn a_later_reminder_does_not_hide_the_earlier_reply_entrance() {
    let mut rt = open(920., 750., 1);
    receive(&mut rt, "running", "");
    settle(&mut rt);
    let key = deliver_reminder(&mut rt);
    settle(&mut rt);
    rt.update(|s, tx| {
        let mut next = s.latest.clone();
        next.jobs[0] = job(1);
        s.update(next, tx);
    });
    rt.frame(1. / 60.);
    rt.frame(1. / 60.);
    let (_, alpha) = rt.presented("chad-local-1").unwrap();
    assert!(
        alpha > 0. && alpha < 1.,
        "Missing reply entrance, opacity {alpha}"
    );
    assert_eq!(rt.presented(&key).unwrap().1, 1.);
}

#[test]
fn a_reminder_does_not_move_during_history_search_or_reconnect() {
    let states: [fn(&mut Chat); 5] = [
        |s| s.latest.jobs[0] = job(3),
        |s| s.page = Page::Search,
        |s| s.latest.connected = false,
        |s| s.at_bottom = false,
        |s| s.offscreen = true,
    ];
    for prepare in states {
        let mut rt = open(393., 852., 1);
        prepare(&mut rt.state);
        let key = deliver_reminder(&mut rt);
        assert_eq!(rt.presented(&key).unwrap().1, 1.);
    }
    let mut rt = open(393., 852., 1);
    rt.set_system_reduced_motion(true);
    let key = deliver_reminder(&mut rt);
    let start = rect(&rt, &key);
    settle(&mut rt);
    assert_eq!(rect(&rt, &key), start);
}

#[test]
fn a_due_reminder_has_one_reply_target_and_no_synthetic_user_message() {
    use session::{Reaction, Side};
    let mut command = job(1);
    command.prompt = "/remind in 10m Check the kettle".into();
    command.output = "Reminder 1 set · 2026-12-12 19:40:00 UTC".into();
    let due = due_reminder();
    let answer = format!("chad-{}", due.request);
    let hidden = format!("user-{}", due.request);
    let mut rt = open(920., 750., 0);
    rt.update(|s, tx| {
        s.apply(Snapshot {
            agent: Agent::Sales,
            agents: Agent::ALL.to_vec(),
            jobs: vec![command, due],
            ..subscribed()
        });
        s.page = Page::Roster;
        s.notification(alert(2), tx);
    });
    settle(&mut rt);
    assert!(rt.state.page == Page::Chat && rt.state.reveal.is_none());
    assert_eq!(rt.state.latest.agent, Agent::Sales);
    rect(&rt, "user-local-1");
    rect(&rt, "chad-local-1");
    assert!(rt.presented(&hidden).is_none());
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    open_picker(&mut rt, &answer);
    tap(&mut rt, "copy-message");
    assert_eq!(
        clipboard.text().unwrap().as_str(),
        "Reminder · Check the kettle"
    );
    open_picker(&mut rt, &answer);
    tap(&mut rt, "react-0");
    assert_eq!(
        rt.state.latest.jobs[1].reaction(Side::Chad),
        Some(Reaction::Up)
    );
    assert_eq!(rt.state.latest.jobs[1].reaction(Side::User), None);
    rt.update(Chat::show_search);
    for (needle, expected) in [("Reminder 1", 0), ("Reminder · Check", 1)] {
        rt.update(|s, tx| {
            s.query = TextEdit::new(needle);
            s.query_changed(tx);
        });
        settle(&mut rt);
        assert_eq!(rt.state.matches.as_deref(), Some([expected].as_slice()));
        assert!(rt.presented(&hidden).is_none());
    }
}

#[test]
fn saved_chad_uses_the_same_live_expression_layer_as_meeseeks() {
    let mut rt = open(393., 852., 0);
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFluffy\nBlue\n");
    assert!(rt.effect_slots().count() >= 2);
    let saved = settings::Appearance::load("Chad\nFlat\nRed");
    rt.update(|s, _| {
        s.looks.insert(s.latest.agent, saved);
    });
    for _ in 0..20 {
        rt.frame(0.05);
    }
    assert_eq!(rt.state.appearance().encode(), "Chad\nFlat\nRed\n");
    assert!(rt.effect_slots().count() >= 2);
    assert_eq!(
        settings::Appearance::load("Sprout\nGlass\nTeal").encode(),
        "Sprout\nGlass\nTeal\n"
    );
}

fn select(rt: &mut Runtime<Chat>, key: &str) {
    assert!(rt.accessibility_action(key, Action::Click, None), "{key}");
    rt.frame(0.1);
}

fn open_gallery(look: settings::Appearance) -> (Runtime<Chat>, std::sync::mpsc::Receiver<()>) {
    let mut rt = open(393., 852., 0);
    let (wake, ready) = std::sync::mpsc::sync_channel(1);
    rt.state.images = Some(ImageCache::new(std::sync::Arc::new(move || {
        let _ = wake.try_send(());
    })));
    rt.state.looks.insert(rt.state.latest.agent, look);
    select(&mut rt, "profile");
    // No image wake has reached the view yet.
    assert_eq!(rt.effect_slots().count(), 1, "show only the large preview");
    rt.poll = Some(character::poll);
    loop {
        rt.frame(0.02);
        let count = rt.effect_slots().count();
        if count == character::CHARACTERS.len() + 2 {
            break;
        }
        assert_eq!(count, 1, "never expose a partial grid");
        ready
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }
    // Hold the next poll to model taps that arrive before the worker finishes.
    rt.poll = None;
    (rt, ready)
}

#[test]
fn changing_the_finish_keeps_the_previous_grid_until_every_body_is_ready() {
    let (mut rt, ready) = open_gallery(settings::Appearance::default());
    rt.set_viewport((920., 750.), 2.);
    rt.update(|s, _| {
        s.latest.agents = Agent::ALL.to_vec();
        s.latest.busy_agents = vec![Agent::Sales];
    });
    settle(&mut rt);
    select(&mut rt, "face-0");
    let finishes = |rt: &Runtime<Chat>| {
        rt.effect_slots()
            .map(|slot| slot.data[1])
            .collect::<Vec<_>>()
    };
    let initial = finishes(&rt);
    assert_eq!(
        initial.len(),
        character::CHARACTERS.len() + 4,
        "include both sidebar portraits"
    );
    select(&mut rt, "material-item-2");
    select(&mut rt, "color-4");
    assert_eq!(rt.state.appearance().encode(), "Chad\nGlass\nTeal\n");
    assert_eq!(
        finishes(&rt),
        initial,
        "keep the sidebar and picker on the same complete set"
    );
    rt.poll = Some(|s, now, tx| {
        let changed = character::poll(s, now, tx);
        // The busy agent needs a different pose from the still picker tiles.
        if changed && s.gallery.visible(s.images.as_ref(), s.appearance()) == Some(s.appearance()) {
            let sales = roster::Bot::Connected(Agent::Sales).look(s);
            let image = character::body(
                s.images.as_ref().unwrap(),
                sales,
                roster::mood(s, Agent::Sales),
            );
            assert!(
                image.is_ready(),
                "the sidebar body must be ready before the new grid is shown"
            );
        }
        changed
    });
    let look = rt.state.appearance();
    let finish = look.material * character::COLORS.len() + look.color;
    let expected = vec![finish as f32; initial.len()];
    loop {
        rt.frame(0.02);
        let visible = finishes(&rt);
        if visible == expected {
            break;
        }
        assert_eq!(visible, initial, "never paint a superseded finish");
        ready
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }
}

#[test]
fn switching_to_meeseeks_keeps_flat_on_the_grid_preview_and_chat() {
    let (mut rt, _) = open_gallery(settings::Appearance::load("Chad\nFlat\nBlue"));
    let tiles = |rt: &Runtime<Chat>| {
        rt.effect_slots()
            .skip(1)
            .map(|slot| slot.data)
            .collect::<Vec<_>>()
    };
    let flat = tiles(&rt);
    assert_eq!(flat.len(), character::CHARACTERS.len() + 1);
    let finish = (character::COLORS.len() + 5) as f32;
    assert!(flat.iter().all(|data| data[1] == finish));
    select(&mut rt, "face-24");
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFlat\nBlue\n");
    assert_eq!(tiles(&rt), flat);
    assert_eq!(rt.effect_slots().next().unwrap().data[..2], [24., finish]);
    select(&mut rt, "done");
    assert!(rt.state.page == Page::Chat);
    let portraits: Vec<_> = rt.effect_slots().map(|slot| slot.data).collect();
    assert!(portraits.len() >= 2);
    assert!(portraits.iter().all(|data| data[..2] == [24., finish]));
}

#[test]
fn changing_faces_preserves_glass_and_color() {
    let mut rt = open(393., 852., 0);
    select(&mut rt, "profile");
    select(&mut rt, "material-item-2");
    let glass = rt.state.appearance();
    assert_eq!(glass.encode(), "Meeseeks\nGlass\nBlue\n");
    assert_eq!(settings::Appearance::load(&glass.encode()), glass);
    select(&mut rt, "color-4");
    let originals = [
        "Chad",
        "Controller",
        "Barbell",
        "Mug",
        "Lightbulb",
        "Chat",
        "Sprout",
        "Watering Can",
        "Book",
        "Brain",
        "Bull",
        "Bunny",
        "Camera",
        "Cat",
        "Cloud",
        "Egg",
        "Ghost",
        "Magnifier",
        "Paint Brush",
        "Palette",
        "Rocket",
        "Shield",
        "Star",
        "Witch Hat",
        "Meeseeks",
    ];
    for (i, name) in originals.iter().enumerate() {
        select(&mut rt, &format!("face-{i}"));
        let look = rt.state.appearance();
        assert_eq!(look.encode(), format!("{name}\nGlass\nTeal\n"));
        assert_eq!(settings::Appearance::load(&look.encode()), look);
    }
    assert!(!rt.accessibility_action("face-25", Action::Click, None));
    assert!(!rt.accessibility_action("material-item-3", Action::Click, None));
    select(&mut rt, "face-0");
    select(&mut rt, "material-item-1");
    assert_eq!(rt.state.appearance().encode(), "Chad\nFlat\nTeal\n");
    select(&mut rt, "face-24");
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFlat\nTeal\n");
    select(&mut rt, "material-item-0");
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFluffy\nTeal\n");
    select(&mut rt, "material-item-1");
    assert_eq!(rt.state.appearance().encode(), "Meeseeks\nFlat\nTeal\n");
}

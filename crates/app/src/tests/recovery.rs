use super::*;

fn failure(status: &str, output: &str) -> Runtime<Chat> {
    let mut rt = open(393., 852., 0);
    rt.update(|s, tx| {
        let mut problem = job(1);
        problem.status = status.to_owned();
        problem.output = output.to_owned();
        s.update(
            Snapshot {
                jobs: vec![problem],
                ..sync()
            },
            tx,
        );
    });
    settle(&mut rt);
    rt
}

fn contains(rt: &Runtime<Chat>, value: &str) -> bool {
    rt.elements().into_iter().any(|node| {
        !node.exiting
            && [&node.text, &node.label]
                .iter()
                .any(|s| s.as_ref().is_some_and(|v| v.contains(value)))
    })
}

#[test]
fn a_rejected_invite_keeps_the_field_and_action_in_place() {
    for reduced_motion in [false, true] {
        let mut state = Chat::default();
        state.apply(Snapshot::default());
        let mut rt = Runtime::new(state, view, (393., 852.), Env::new(false, 2.));
        rt.set_system_reduced_motion(reduced_motion);
        rt.frame(0.);
        assert!(rt.accessibility_action("invite", Action::Focus, None));
        rt.paste("synthetic-invitation");
        settle(&mut rt);
        let positions = |rt: &Runtime<Chat>| [rect(rt, "invite"), rect(rt, "pair")];
        let before = positions(&rt);
        assert!(rt.accessibility_action("pair", Action::Click, None));
        let mut tilted = false;
        for _ in 0..30 {
            rt.frame(1. / 60.);
            let (_, opacity) = rt.presented("chad").expect("keep the same face");
            assert_eq!(opacity, 1., "the face should not flash");
            tilted |= rt.presented_pose("chad").unwrap().rotation().abs() > 0.05;
        }
        assert_eq!(tilted, !reduced_motion);
        assert_eq!(rt.presented_pose("chad").unwrap().rotation(), 0.);
        assert!(rt.presented("notice").is_some());
        assert!(!contains(&rt, "synthetic-invitation"));
        assert_eq!(positions(&rt), before);
    }
}

#[test]
fn an_unsaved_draft_takes_priority_over_reconnect_and_cannot_claim_delivery() {
    let mut rt = open(393., 852., 1);
    rt.update(|s, _| {
        s.latest.connected = false;
        s.latest.draft_unsaved = true;
        s.draft = TextEdit::new("Keep this text");
    });
    settle(&mut rt);
    assert!(contains(&rt, "Draft isn’t saved"));
    assert!(rt.presented("retry").is_none());
    assert!(rt.presented("save-draft").is_some());
    assert_eq!(rt.state.draft.text, "Keep this text");
    rt.update(|s, _| s.latest.draft_unsaved = false);
    settle(&mut rt);
    assert!(rt.presented("save-draft").is_none());
    assert!(contains(&rt, "Reconnecting"));
}

#[test]
fn a_failed_sign_out_stays_visible_with_an_unsaved_draft() {
    let mut rt = open(393., 852., 0);
    rt.update(|s, _| {
        s.page = Page::SignOut;
        s.latest.draft_unsaved = true;
        s.latest.notice = Some(session::Notice::LogoutFailed);
        s.latest.logout_failed = true;
    });
    settle(&mut rt);
    assert!(contains(&rt, "Still signed in"));
}

#[cfg(feature = "preview")]
#[test]
fn a_fatal_storage_failure_allows_copying_only_local_drafts_until_restart() {
    let mut rt = open(393., 852., 1);
    rt.update(|s, tx| {
        s.draft = TextEdit::new("Local thought");
        s.latest.agents = Agent::ALL.to_vec();
        s.select(Agent::Sales, tx);
        assert_eq!(s.latest.agent, Agent::Sales);
        s.draft = TextEdit::new("Other thought");
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Default::default()
        });
    });
    settle(&mut rt);
    assert_eq!(rt.state.recovery[&Agent::Chad], "Local thought");
    assert_eq!(rt.state.recovery[&Agent::Sales], "Other thought");
    for key in ["copy-chad", "copy-sales"] {
        assert!(rt.presented(key).is_some(), "Missing {key}");
    }
    for secret in ["Local thought", "Other thought", "outreach"] {
        assert!(!contains(&rt, secret));
    }
    assert!(!rt.state.can_send());
    rt.update(|s, _| s.apply(sync()));
    settle(&mut rt);
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.presented("copy-chad").is_none());
    assert!(rt.state.recovery.is_empty());
}

#[test]
fn a_local_failure_never_asks_for_a_replacement_pairing() {
    let mut rt = open(375., 670., 1);
    rt.update(|s, _| {
        s.apply(Snapshot {
            notice: Some(session::Notice::CannotOpen),
            ..Default::default()
        })
    });
    settle(&mut rt);
    assert!(contains(&rt, "Can’t open your chats"));
    for key in ["invite", "open-invite", "pair"] {
        assert!(rt.presented(key).is_none(), "{key} is still active");
    }
}

#[test]
fn an_alert_and_its_action_stay_inside_a_narrow_window_at_large_text_sizes() {
    for (w, h, keyboard, scale) in [
        (320., 580., 262., 1.5),
        (393., 852., 336., 2.),
        (844., 390., 192., 1.25),
    ] {
        let mut rt = open(w, h, 2);
        rt.set_safe_area(if w > h {
            [0., 47., 21., 47.]
        } else {
            [42., 0., 24., 0.]
        });
        rt.set_keyboard_inset(keyboard);
        rt.set_system_text_scale(scale);
        rt.update(|s, _| {
            s.error = Some(Help::FILE_LIMIT);
            s.draft = TextEdit::new("Read these notes");
        });
        settle(&mut rt);
        for key in ["notice", "dismiss", "message", "send"] {
            let [x, y, width, height] = rect(&rt, key);
            assert!(
                x >= 0. && y >= 0. && x + width <= w + 1. && y + height <= h - keyboard + 1.,
                "{key} outside {w} {h} at {x} {y} {width} {height}"
            );
        }
        let [_, top, _, height] = rect(&rt, "notice");
        assert!(
            top + height <= rect(&rt, "message")[1],
            "The message field is covered"
        );
        assert!(rt.accessibility_action("dismiss", Action::Click, None));
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "Read these notes");
        assert!(rt.presented("notice").is_none());
    }
}

#[test]
fn an_uncertain_result_is_never_a_reply_or_a_resend_button() {
    let mut rt = failure(
        "attention",
        "Check the conversation before retrying. PRIVATE trace",
    );
    assert!(
        !contains(&rt, "PRIVATE"),
        "A runtime error became a message"
    );
    assert!(contains(&rt, "Check the result"));
    assert!(rt.presented("chad-local-1").is_none());
    assert!(rt.presented("edit-local-1").is_none());
    assert!(rt.presented("retry").is_none());
    rt.update(|s, tx| {
        s.show_search(tx);
        s.query = TextEdit::new("PRIVATE");
        s.query_changed(tx);
    });
    settle(&mut rt);
    assert!(rt.state.matches.as_ref().unwrap().is_empty());
}

#[test]
fn a_stopped_turn_is_quiet_and_cannot_be_reacted_to() {
    for reason in ["Stopped by you.", "Stopped before sending."] {
        let rt = failure("failed", reason);
        assert!(contains(&rt, "Stopped"));
        assert!(!contains(&rt, "Couldn’t finish"));
        assert!(rt.presented("chad-local-1").is_none());
        assert!(rt.presented("edit-local-1").is_none());
    }
}

#[test]
fn editing_a_failed_message_is_deliberate_and_preserves_new_work() {
    let mut rt = failure("failed", "Codex stopped the turn. No automatic retry.");
    assert!(rt.accessibility_action("edit-local-1", Action::Click, None));
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, job(1).prompt);
    assert!(rt.state.pending.is_none());
    assert_eq!(rt.state.latest.jobs.len(), 1);
    assert!(rt.presented("edit-local-1").is_none());
    rt.update(|s, _| s.draft = TextEdit::new("A different draft"));
    settle(&mut rt);
    assert!(rt.presented("edit-local-1").is_none());
    assert_eq!(rt.state.draft.text, "A different draft");
}

#[test]
fn offline_copy_distinguishes_a_queued_message_from_an_unsaved_draft() {
    let mut rt = open(375., 670., 1);
    rt.update(|s, _| {
        s.latest.connected = false;
        s.draft = TextEdit::new("Keep this thought");
    });
    settle(&mut rt);
    assert!(!contains(&rt, "saved"));
    assert!(contains(&rt, "Reconnecting"));
    rt.update(|s, _| {
        let last = s.latest.jobs.last_mut().unwrap();
        last.status = "local".into();
        last.id = None;
        last.output.clear();
    });
    settle(&mut rt);
    assert!(contains(&rt, "saved here"));
    assert!(rt.accessibility_action("retry", Action::Click, None));
    assert_eq!(rt.state.draft.text, "Keep this thought");
    assert!(rt.state.pending.is_none());
    assert_eq!(rt.state.latest.jobs.len(), 1);
}

#[test]
fn a_batch_explains_what_to_fix_without_replaying_a_review() {
    use meeseeks_device::batch;
    let invalid = failure("failed", batch::INVALID);
    assert!(contains(&invalid, "Check the lead list"));
    assert!(invalid.presented("edit-local-1").is_some());
    let mut missing = failure("failed", "Include evidence for at least one original lead.");
    missing.update(|s, _| s.latest.jobs[0].prompt = "/qualify {}".into());
    settle(&mut missing);
    assert!(contains(&missing, "Include evidence"));
    assert!(missing.presented("edit-local-1").is_some());
    let mut incomplete = failure("attention", batch::UNCERTAIN);
    incomplete.update(|s, _| s.latest.jobs[0].prompt = "/qualify demo".into());
    settle(&mut incomplete);
    assert!(contains(&incomplete, "Review incomplete"));
    assert!(incomplete.presented("edit-local-1").is_none());
    let mut child = failure("failed", "Could not open Codex.");
    child.update(|s, _| s.latest.jobs[0].request = "sales:1".into());
    settle(&mut child);
    assert!(child.presented("edit-sales:1").is_none());
}

#[test]
fn an_owner_can_stop_a_queued_review_before_chad_starts() {
    let mut rt = failure("queued", "");
    rt.update(|s, _| s.latest.jobs[0].prompt = "/qualify demo".into());
    settle(&mut rt);
    assert!(contains(&rt, "Waiting for review"));
    assert!(rt.presented("stop-1").is_some());
    rt.update(|s, _| s.latest.connected = false);
    settle(&mut rt);
    assert!(rt.presented("stop-1").is_none());
}

#[test]
fn a_saved_batch_explains_the_wait_until_the_server_upgrades() {
    let mut rt = failure("local", "");
    rt.update(|s, _| s.latest.jobs[0].prompt = "/qualify demo".into());
    settle(&mut rt);
    assert!(contains(&rt, "Update the server"));
    assert!(rt.presented("recovery-local-1").is_some());
    assert!(rt.presented("edit-local-1").is_none());
    rt.update(|s, _| s.latest.commands.qualification = true);
    settle(&mut rt);
    assert!(!contains(&rt, "Update the server"));
    assert!(contains(&rt, "Saved on this device"));
}

#[test]
fn a_missed_lookup_explains_how_to_search_again_without_exposing_internal_errors() {
    for (message, title) in [
        (meeseeks_device::recall::EMPTY, "No matching note"),
        (
            meeseeks_device::recall::UNAVAILABLE,
            "Local notes are still here",
        ),
        (meeseeks_device::recall::INVALID, "One question at a time"),
    ] {
        let mut rt = failure("failed", message);
        rt.update(|s, _| s.latest.jobs[0].prompt = "/recall onboarding".into());
        settle(&mut rt);
        assert!(contains(&rt, title));
        assert!(rt.presented("edit-local-1").is_some());
        assert!(rt.accessibility_action("edit-local-1", Action::Click, None));
        settle(&mut rt);
        assert_eq!(rt.state.draft.text, "/recall onboarding");
        assert!(rt.state.pending.is_none());
        assert_eq!(rt.state.latest.jobs.len(), 1);
    }
}

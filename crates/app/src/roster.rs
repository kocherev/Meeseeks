use crate::{character::avatar, chat::Chat, view::Layout};
use meeseeks_device::Agent;
use meeseeks_studio::Mode;
use rune::{Current, El, col, row, text};

/// The caller has already removed both safe areas, including any status rail.
pub fn sidebar_width(usable_width: f32, ios: bool) -> Option<f32> {
    const DIVIDER: f32 = 1.;
    const MIN_CHAT: f32 = 380.;
    let preferred: f32 = if ios {
        320.
    } else {
        (usable_width * 0.26).round().clamp(218., 300.)
    };
    (usable_width >= 700.).then(|| preferred.min(usable_width - DIVIDER - MIN_CHAT))
}

pub fn mood(s: &Chat, agent: Agent) -> Mode {
    use meeseeks_device::Activity;
    let view = &s.latest;
    if s.offscreen {
        return Mode::Sleep;
    }
    if !view.connected {
        return Mode::Idle;
    }
    let current = agent == view.agent;
    let running = current && view.jobs.iter().rev().any(|job| job.status == "running");
    if running || view.busy_agents.contains(&agent) || (current && s.pending.is_some()) {
        let state = view.activity.iter().flatten().find(|(a, _)| *a == agent);
        return match state {
            Some((_, Activity::Viewing)) => Mode::View,
            Some((_, Activity::Doing)) => Mode::Work,
            Some((_, Activity::Replying)) => Mode::Reply,
            _ => Mode::Think,
        };
    }
    if current {
        if s.attachment.is_some() || !s.draft.text.is_empty() {
            return Mode::Listen;
        }
        if view.send_failed
            || view.jobs.last().is_some_and(|j| {
                matches!(j.status.as_str(), "failed" | "attention") && !crate::help::stopped(j)
            })
        {
            return Mode::Concern;
        }
    }
    Mode::Idle
}

pub fn activity_label(mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::Think => Some("Thinking"),
        Mode::View => Some("Viewing"),
        Mode::Work => Some("Working"),
        Mode::Reply => Some("Replying"),
        _ => None,
    }
}

mod board;
pub(crate) use board::{Board, Bot};

const CHEVRON: rune::Icon = rune::Icon::svg(
    "agent-chevron",
    r#"<svg viewBox="0 0 24 24"><path d="M9 4l8 8-8 8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
);

pub fn roster(s: &Chat, l: Layout, split: bool, width: f32) -> El {
    let inset = if split { 10. } else { 16. };
    let gap = if split { 7. } else { 10. };
    let card_width = (width - inset * 2. - gap) / 2.;
    let pinned: Vec<_> = s
        .board
        .pinned
        .iter()
        .copied()
        .filter(|id| id.available(s))
        .collect();
    let others = Agent::ALL
        .into_iter()
        .map(Bot::Connected)
        .chain((0..s.board.locals.len()).map(Bot::Local))
        .filter(|id| id.available(s) && !pinned.contains(id));
    let heading = rune::TextStyle {
        size: l.body.size * if split { 1.18 } else { 1.32 },
        weight: 540.,
        line_height: l.body.line_height * 1.4,
        ..l.body
    };
    let mut cards = col().key("pinned").w_full().shrink_by(0.).gap(gap).child(
        text("Agents")
            .font(heading)
            .color(l.t.ink)
            .pl(4.)
            .py(if split { 6. } else { 12. }),
    );
    if pinned.is_empty() {
        cards = cards.child(empty_zone(l, "Drag here to pin"));
    }
    for pair in pinned.chunks(2) {
        cards = cards.child(
            row()
                .w_full()
                .gap(gap)
                .children(pair.iter().map(|&id| entry(s, l, id, Some(card_width)))),
        );
    }
    let mut rows = col().key("unpinned").w_full().shrink_by(0.).grow(1.).child(
        text("Unpinned")
            .font(l.label)
            .color(l.t.ink_soft)
            .pl(5.)
            .pt(if split { 18. } else { 24. })
            .pb(5.),
    );
    let mut others = others.peekable();
    if others.peek().is_none() {
        rows = rows.child(empty_zone(l, "Drag here to unpin"));
    }
    rows = rows.children(others.map(|id| entry(s, l, id, None)));
    col()
        .key("roster")
        .role("navigation")
        .label_static("Agents")
        .w(width)
        .grow(1.)
        .min_h(0.)
        .px(inset)
        .pb(14.)
        .scroll(rune::ScrollSpec::default())
        .child(zone(s, l, cards, true))
        .child(zone(s, l, rows, false))
}

fn empty_zone(l: Layout, label: &str) -> El {
    row()
        .w_full()
        .min_h(64.)
        .center()
        .radius(14.)
        .fill(l.t.ink.alpha(0.035))
        .child(text(label).font(l.label).color(l.t.ink_soft).wrap())
}

fn zone(s: &Chat, l: Layout, node: El, pinned: bool) -> El {
    let node = if s
        .board
        .lifted
        .is_some_and(|id| s.board.pinned.contains(&id) != pinned)
    {
        node.radius(16.)
            .fill(l.t.ink.alpha(0.045))
            .border(1., l.t.ink.alpha(0.16))
    } else {
        node
    };
    node.on_payload_drop_as(move |s: &mut Chat, id: &Bot, _, tx| s.move_bot(*id, pinned, tx))
}

fn entry(s: &Chat, l: Layout, id: Bot, width: Option<f32>) -> El {
    let t = l.t;
    let pinned = width.is_some();
    let key = id.key();
    let name = id.name(s);
    let active = id == s.bot();
    let look = id.look(s);
    let state = match id {
        Bot::Connected(a) if s.board.active.is_none() => mood(s, a),
        _ if s.offscreen => Mode::Sleep,
        _ if active && !s.draft.text.is_empty() => Mode::Listen,
        _ => Mode::Idle,
    };
    let side = match (pinned, l.phone) {
        (true, true) => 60.,
        (true, false) => 46.,
        (false, true) => 40.,
        (false, false) => 34.,
    };
    let font = rune::TextStyle {
        weight: if active { 560. } else { 450. },
        ..l.body
    };
    let label = text(name.to_owned()).font(font).color(t.ink).a11y_hidden();
    let portrait = if s.board.lifted == Some(id) {
        rune::el()
            .size(side, side)
            .radius(side / 2.)
            .fill(t.ink.alpha(0.05))
    } else {
        avatar(
            look,
            s.images.as_ref(),
            state,
            &format!("face-{key}"),
            side,
            t,
        )
    }
    .shrink_by(0.);
    let mut node = if let Some(width) = width {
        let mut card = col()
            .w(width)
            .py(10.)
            .px(if l.phone { 13. } else { 10. })
            .gap(5.)
            .radius(16.)
            .fill(if active {
                t.ink.alpha(if t.is_dark() { 0.105 } else { 0.073 })
            } else if t.is_dark() {
                t.ink.alpha(0.036)
            } else {
                rune::Color::WHITE.alpha(0.78)
            })
            .border(0.7, t.ink.alpha(0.045))
            .child(portrait)
            .child(label.w_full().truncate());
        if !t.is_dark() {
            card = card.shadow(1., 4., t.ink.alpha(0.035));
        }
        card
    } else {
        let mut row = row()
            .w_full()
            .min_h(side + 14.)
            .center_y()
            .gap(10.)
            .px(6.)
            .radius(12.)
            .child(portrait)
            .child(label.w(0.).grow(1.).min_w(0.).truncate())
            .child(
                rune::icon(&CHEVRON, 14.)
                    .color(t.ink.alpha(0.32))
                    .a11y_hidden(),
            );
        if active {
            row = row.fill(t.item_highlight);
        }
        row
    };
    if let Some(activity) = activity_label(state) {
        node = node.description_static(activity);
    }
    if active {
        node = node.current(Current::Page);
    }
    if s.board.lifted == Some(id) {
        node = node.fill(t.fill_press);
    }
    let status = if pinned { "Pinned" } else { "Unpinned" };
    let node = node
        .key(key)
        .role("button")
        .label(format!("{name}, {status}"))
        .focusable(true)
        .focus_ring(2., 1., t.ring)
        .shrink_by(0.)
        .hover_fill(t.fill_hover)
        .press_fill(t.fill_press)
        .on_press_tx(move |s: &mut Chat, tx| s.open_bot(id, tx))
        .on_secondary_press(move |s: &mut Chat, _, tx| s.move_bot(id, !pinned, tx))
        .drag_payload(id);
    // On touch, let Rune move the preview without rebuilding the scroll surface.
    if cfg!(target_os = "ios") {
        return node
            .drag_preview(move |s: &Chat| {
                avatar(
                    look,
                    s.images.as_ref(),
                    Mode::Idle,
                    "lifted-character",
                    66.,
                    t,
                )
            })
            .drag_ghost_offset(0., -12.)
            .drag_preview_opacity(1.);
    }
    node.drag_preview(|_: &Chat| rune::el().size(1., 1.))
        .on_payload_drag_start(move |s: &mut Chat, _, _| s.board.lifted = Some(id))
        .on_payload_drag_end(|s: &mut Chat, _, _| s.board.lifted = None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_uses_one_pane_and_unfolding_preserves_room_for_chat() {
        assert_eq!(sidebar_width(466. - 84., true), None);
        assert_eq!(sidebar_width(951. - 84., true), Some(320.));
        assert_eq!(sidebar_width(1200., false), Some(300.));
        for ios in [true, false] {
            assert_eq!(sidebar_width(699., ios), None);
            let sidebar = sidebar_width(700., ios).unwrap();
            assert!(700. - sidebar - 1. >= 380.);
        }
    }

    #[test]
    fn cached_running_work_cannot_keep_chad_thinking_offline_or_offscreen() {
        let mut s = Chat::default();
        s.latest.jobs.push(crate::session::Message {
            id: Some(1),
            request: "one".into(),
            prompt: String::new(),
            output: String::new(),
            status: "running".into(),
            has_image: false,
            reactions: Default::default(),
        });
        assert_eq!(mood(&s, Agent::Chad), Mode::Idle);
        s.latest.connected = true;
        assert_eq!(mood(&s, Agent::Chad), Mode::Think);
        assert_eq!(mood(&s, Agent::Sales), Mode::Idle);
        s.latest.busy_agents = vec![Agent::Sales];
        s.offscreen = true;
        assert_eq!(mood(&s, Agent::Chad), Mode::Sleep);
        s.offscreen = false;
        s.latest.jobs[0].status = "complete".into();
        assert_eq!(mood(&s, Agent::Chad), Mode::Idle);
        assert_eq!(mood(&s, Agent::Sales), Mode::Think);
    }

    #[test]
    fn draft_and_active_turns_drive_only_their_own_agent() {
        use meeseeks_device::Activity;
        let mut s = Chat::default();
        s.latest.connected = true;
        s.draft = rune::TextEdit::new("hello");
        assert_eq!(mood(&s, Agent::Chad), Mode::Listen);
        assert_eq!(mood(&s, Agent::Sales), Mode::Idle);
        s.latest.busy_agents = vec![Agent::Chad];
        for (activity, mode) in [
            (Activity::Thinking, Mode::Think),
            (Activity::Doing, Mode::Work),
            (Activity::Viewing, Mode::View),
            (Activity::Replying, Mode::Reply),
        ] {
            s.latest.activity = Some(vec![(Agent::Chad, activity)]);
            assert_eq!(mood(&s, Agent::Chad), mode);
            assert_eq!(mood(&s, Agent::Sales), Mode::Idle);
        }
        s.latest.busy_agents.clear();
        assert_eq!(mood(&s, Agent::Chad), Mode::Listen);
        s.draft = rune::TextEdit::default();
        s.latest.send_failed = true;
        assert_eq!(mood(&s, Agent::Chad), Mode::Concern);
    }
}

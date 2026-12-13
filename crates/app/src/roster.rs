use crate::{character::avatar, chat::Chat, view::Layout};
use meeseeks_device::Agent;
use meeseeks_studio::Mode;
use rune::{Current, El, ScrollSpec, col, row, text};

/// The caller has already removed both safe areas, including any status rail.
pub fn sidebar_width(usable_width: f32, ios: bool) -> Option<f32> {
    const DIVIDER: f32 = 1.;
    const MIN_CHAT: f32 = 380.;
    let preferred: f32 = if ios {
        320.
    } else {
        (usable_width * 0.25).round().clamp(196., 300.)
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

pub fn roster(s: &Chat, l: Layout, split: bool, width: f32) -> El {
    let tiles = Agent::ALL
        .into_iter()
        .filter(|agent| s.available(*agent))
        .map(|agent| tile(s, l, split, width, agent));
    let entries = if split {
        col().w_full().gap(4.)
    } else {
        row().w_full().flex_wrap().gap(10.)
    };
    col()
        .key("roster")
        .role("navigation")
        .label_static("Agents")
        .w(width)
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .px(if split { 10. } else { 16. })
        .pt(if split { 4. } else { 12. })
        .pb(16.)
        .child(entries.children(tiles))
}

fn tile(s: &Chat, l: Layout, split: bool, width: f32, agent: Agent) -> El {
    let t = l.t;
    let state = mood(s, agent);
    let side = if split { 44. } else { 64. };
    let portrait = avatar(
        s.look(agent),
        s.images.as_ref(),
        state,
        &format!("face-{}", agent.id()),
        side,
        t,
    )
    .shrink_by(0.);
    let name = text(agent.name()).font(l.body).color(t.ink).a11y_hidden();
    let activity = activity_label(state);
    let mut tile = if split {
        let mut labels = col().w(0.).min_w(0.).grow(1.).gap(2.).child(name);
        if activity.is_some() || l.label.size * 8. <= width - side - 46. {
            let role = activity.unwrap_or(agent.role());
            labels = labels.child(
                text(role)
                    .font(l.label)
                    .color(t.ink_soft)
                    .wrap()
                    .a11y_hidden(),
            );
        }
        row()
            .w_full()
            .center_y()
            .px(10.)
            .py(8.)
            .gap(10.)
            .radius(14.)
            .child(portrait)
            .child(labels)
    } else {
        col()
            .w(((width - 42.) * 0.5).clamp(92., 120.))
            .py(12.)
            .gap(8.)
            .items_center()
            .radius(20.)
            .child(portrait)
            .child(name)
    };
    tile = tile
        .key(format!("agent-{}", agent.id()))
        .role("button")
        .label(format!("{}, {}", agent.name(), agent.role()))
        .focusable(true)
        .focus_ring(2., 2., t.ring)
        .shrink_by(0.)
        .press_scale(if t.reduced_motion { 1. } else { 0.96 })
        .press_fill(t.fill_press)
        .on_press_tx(move |s: &mut Chat, tx| s.select(agent, tx));
    if let Some(label) = activity {
        tile = tile.description_static(label);
    }
    if split && agent == s.latest.agent {
        tile.current(Current::Page).fill(t.item_highlight)
    } else {
        tile.hover_fill(t.fill_hover)
    }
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

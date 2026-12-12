use crate::{character::avatar, chat::Chat, view::Layout};
use rune::{Current, El, ScrollSpec, col, text};
use soft_glass::MascotState;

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

pub fn mood(s: &Chat) -> MascotState {
    if s.offscreen {
        MascotState::Sleeping
    } else if s.latest.connected && s.latest.jobs.iter().rev().any(|j| j.status == "running") {
        MascotState::Thinking
    } else {
        MascotState::Idle
    }
}

pub fn roster(s: &Chat, l: Layout, split: bool, width: f32) -> El {
    let t = l.t;
    let state = mood(s);
    let side = if l.phone { 64. } else { 46. };
    let portrait = avatar(
        s.appearance,
        s.images.as_ref(),
        state,
        "roster-avatar",
        true,
        t,
    )
    .size(side, side);
    let mut tile = col()
        .key("agent-chad")
        .role("button")
        .label_static("Chad, Chief of Staff")
        .focusable(true)
        .focus_ring(2., 2., t.ring)
        .shrink_by(0.)
        .min_w(92.)
        .px(10.)
        .py(if l.small { 12. } else { 8. })
        .gap(if l.small { 8. } else { 6. })
        .items_center()
        .radius(if l.small { 20. } else { 12. })
        .press_scale(if t.reduced_motion { 1. } else { 0.96 })
        .press_fill(t.fill_press)
        .child(portrait)
        .child(
            text("Chad")
                .font(l.label)
                .color(if split { t.ink } else { t.ink_soft })
                .a11y_hidden(),
        )
        .on_press_tx(Chat::enter_chat);
    if state == MascotState::Thinking {
        tile = tile.description_static("Working");
    }
    tile = if split {
        tile.current(Current::Page).fill(t.item_highlight)
    } else {
        tile.hover_fill(t.fill_hover)
    };

    col()
        .key("roster")
        .role("navigation")
        .label_static("Agents")
        .w(width)
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .items_start()
        .px(if l.small { 16. } else { 12. })
        .pt(if split { 4. } else { 12. })
        .pb(16.)
        .child(tile)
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
        assert_eq!(mood(&s), MascotState::Idle);
        s.latest.connected = true;
        assert_eq!(mood(&s), MascotState::Thinking);
        s.offscreen = true;
        assert_eq!(mood(&s), MascotState::Sleeping);
        s.offscreen = false;
        s.latest.jobs[0].status = "complete".into();
        assert_eq!(mood(&s), MascotState::Idle);
    }
}

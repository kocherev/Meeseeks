use super::{Layout, notice};
use crate::{character::avatar, chat::Chat};
use rune::{El, ScrollSpec, col, el, text};
#[cfg(not(target_os = "ios"))]
use rune::{row, text_input};
use soft_glass::MascotState;
#[cfg(not(target_os = "ios"))]
use soft_glass::{Button, Variant, icons};

pub(super) fn pairing(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let title = if l.compact {
        "Pair this device".to_owned()
    } else {
        format!("Meet {}", s.latest.agent.name())
    };
    #[cfg(target_os = "ios")]
    let (file, invitation) = (
        crate::ios::button(
            "open-invite",
            if s.pairing {
                "Pairing…"
            } else {
                "Open invitation"
            },
            "",
            !s.pairing,
            Chat::choose_invitation,
        )
        .w_full()
        .h(50.),
        crate::ios::invitation(s).w_full().h(50.),
    );
    #[cfg(not(target_os = "ios"))]
    let (file, invitation) = {
        let field = text_input(&s.invite, l.body)
            .key("invite")
            .single_line()
            .secure()
            .label("Invitation")
            .placeholder("Paste an invitation", t.ink_soft)
            .max_len(meeseeks_device::REQUEST_LIMIT)
            .caret(t.ink, t.accent_soft)
            .color(t.ink)
            .w(0.)
            .grow(1.)
            .on_edit(|s: &mut Chat| &mut s.invite)
            .on_submit(|s: &mut Chat, _| s.pair());
        let file = el()
            .role("button")
            .key("open-invite")
            .label("Open invitation")
            .focusable(!s.pairing)
            .w_full()
            .h(50.)
            .radius(25.)
            .fill(t.ink)
            .press_scale(if t.reduced_motion { 1. } else { 0.98 })
            .focus_ring(2., 2., t.ring)
            .center()
            .on_press_tx(Chat::choose_invitation)
            .disabled(s.pairing)
            .child(
                text(if s.pairing {
                    "Pairing…"
                } else {
                    "Open invitation"
                })
                .font(t.text_control)
                .color(t.bg),
            );
        (
            file,
            l.glass(
                row()
                    .w_full()
                    .h(52.)
                    .pl(16.)
                    .pr(5.)
                    .radius(26.)
                    .gap(6.)
                    .center_y()
                    .focus_within_ring(1., 0., t.ring)
                    .child(field)
                    .child(
                        Button {
                            disabled: s.invite.text.is_empty() || s.pairing,
                            variant: Variant::Primary,
                            ..Default::default()
                        }
                        .icon(t, &icons::ARROW_RIGHT, "Pair device", Chat::pair)
                        .key("pair"),
                    ),
            ),
        )
    };
    let mut box_ = col().w(l.width.min(350.)).gap(16.).items_center().py(18.);
    if !l.compact {
        box_ = box_.child(avatar(
            s.appearance(),
            s.images.as_ref(),
            MascotState::Idle,
            "chad",
            true,
            t,
        ));
    }
    let panel = box_
        .child(text(title).font(l.heading()).color(t.ink))
        .child(
            text("Open or paste the invitation from your Meeseeks server.")
                .font(l.body)
                .wrap()
                .align(rune::Align::Center)
                .color(t.ink_soft),
        )
        .child(file)
        .child(invitation)
        .children(notice(s, l));
    let join = col()
        .key("join")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .items_center()
        .window_drag()
        .child(el().grow(1.))
        .child(panel)
        .child(el().grow(1.));
    #[cfg(target_os = "ios")]
    let join = crate::ios::viewport(join);
    join
}

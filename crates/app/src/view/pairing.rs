use super::{Layout, notice};
use crate::{character::avatar, chat::Chat, help::Help, session::Notice};
use meeseeks_device::Agent;
use rune::{Beat, El, ScrollSpec, Sequence, Tx, col, el, text};
#[cfg(not(target_os = "ios"))]
use rune::{row, text_input};
use soft_glass::MascotState;
#[cfg(not(target_os = "ios"))]
use soft_glass::{Button, Variant, icons};

pub(super) fn pairing(s: &Chat, l: Layout) -> El {
    let t = l.t;
    if s.latest.notice == Some(Notice::CannotOpen) {
        let help = if s.recovery.is_empty() {
            s.error.unwrap_or_else(|| Notice::CannotOpen.into())
        } else {
            Help::new(
                "Can’t save your drafts",
                "Copy each draft before closing the app. Then check free space and reopen Meeseeks.",
            )
        };
        return col()
            .key("open-failed")
            .w_full()
            .grow(1.)
            .min_h(0.)
            .items_center()
            .scroll(ScrollSpec::default())
            .window_drag()
            .child(el().grow(1.))
            .child(
                col()
                    .w(l.width.min(350.))
                    .items_center()
                    .gap(12.)
                    .py(12.)
                    .child(avatar(
                        s.appearance(),
                        s.images.as_ref(),
                        MascotState::Idle,
                        "chad",
                        true,
                        t,
                    ))
                    .child(
                        text(help.title)
                            .font(l.heading())
                            .color(t.ink)
                            .wrap()
                            .align(rune::Align::Center),
                    )
                    .child(
                        text(help.detail)
                            .role("status")
                            .font(l.body)
                            .color(t.ink_soft)
                            .wrap()
                            .align(rune::Align::Center),
                    ),
            )
            .children(
                Agent::ALL
                    .into_iter()
                    .filter(|agent| s.recovery.contains_key(agent))
                    .map(|agent| {
                        let label = format!("Copy {} draft", agent.name());
                        crate::help::pill(l, &format!("copy-{}", agent.id()), &label, &label)
                            .mt(10.)
                            .on_press_tx(move |s: &mut Chat, tx: &mut Tx| {
                                if let Some(draft) = s.recovery.get(&agent) {
                                    tx.copy(draft);
                                }
                            })
                    }),
            )
            .child(el().grow(1.));
    }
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
        let tilt = !t.reduced_motion
            && (s.error == Some(Help::INVALID_INVITATION)
                || s.latest.notice == Some(Notice::InvitationRejected));
        let mut face = avatar(
            s.appearance(),
            s.images.as_ref(),
            MascotState::Idle,
            "chad",
            true,
            t,
        );
        if tilt {
            const PUZZLED: &[Beat] = &[
                Beat::new(0.),
                Beat::new(0.12).rotate(-0.14).translate(0., -1.),
                Beat::new(0.22).rotate(-0.1),
                Beat::new(0.36),
            ];
            face = face.sequence(Sequence::new(PUZZLED).fps(60.));
        }
        box_ = box_.child(face);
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
        // Leave room for a hint so a rejected invitation doesn't move the controls.
        .child(
            col()
                .w_full()
                .min_h(if l.compact {
                    0.
                } else {
                    l.label.line_height * 3. + 22.
                })
                .children(notice(s, l)),
        );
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

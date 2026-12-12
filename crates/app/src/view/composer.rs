use super::{Layout, notice};
use crate::chat::Chat;
use rune::{El, Icon, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use rune::{icon, text_input};
#[cfg(not(target_os = "ios"))]
use soft_glass::Button;
use soft_glass::icons;

#[cfg(not(target_os = "ios"))]
const UP: Icon = Icon::svg(
    "send",
    r#"<svg viewBox="0 0 24 24"><path d="M12 20V4M5 11l7-7 7 7" stroke="currentColor" stroke-width="2.4" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
);
const ADD: Icon = Icon::svg(
    "attach",
    r#"<svg viewBox="0 0 24 24"><path d="M12 4v16M4 12h16" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" fill="none"/></svg>"#,
);

pub(super) fn composer(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let mut dock = col()
        .key("dock")
        .w(l.width)
        .gap(8.)
        .pt(if l.compact { 4. } else { 8. })
        .pb(if l.compact {
            6.
        } else if l.small {
            10.
        } else {
            22.
        });
    if !l.compact {
        dock = dock.children(notice(s, l));
    }
    if !s.at_bottom && !l.compact {
        dock = dock.child(
            el().key("latest")
                .role("button")
                .label("Jump to latest")
                .focusable(true)
                .px(14.)
                .h(34.)
                .radius(17.)
                .self_center()
                .center()
                .fill(t.surface_raised)
                .border(1., t.line)
                .child(text("Jump to latest").font(l.label).color(t.ink))
                .on_press_tx(|_: &mut Chat, tx| tx.scroll_to_bottom("thread")),
        );
    }
    let mut leading = (!l.compact || s.attachment.is_none()).then(|| {
        l.button(
            "file",
            "Attach image or insert text file",
            &ADD,
            "plus",
            s.pending.is_none(),
            Chat::choose_attachment,
        )
    });
    if let Some((path, image)) = &s.attachment {
        let name = match (image.is_ready(), image.error()) {
            (_, Some(_)) => "Can’t preview this image. Choose another.",
            (false, _) => "Preparing image…",
            _ => path.file_name().and_then(|n| n.to_str()).unwrap_or("Image"),
        };
        let thumbnail = el()
            .size(44., 44.)
            .radius(10.)
            .label(name)
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fill);
        #[cfg(target_os = "ios")]
        let remove = l.button(
            "remove-image",
            "Remove image",
            &icons::X,
            "xmark",
            s.pending.is_none(),
            |s, _| s.attachment = None,
        );
        #[cfg(not(target_os = "ios"))]
        let origin = s.routes.generation;
        #[cfg(not(target_os = "ios"))]
        let remove = Button {
            disabled: s.pending.is_some(),
            ..Default::default()
        }
        .icon(t, &icons::X, "Remove image", move |s: &mut Chat| {
            if s.current(origin) {
                s.attachment = None;
            }
        })
        .key("remove-image");
        if l.compact {
            // Leave enough height for the editor above the landscape keyboard.
            leading = Some(row().center_y().gap(6.).child(thumbnail).child(remove));
        } else {
            dock = dock.child(
                row()
                    .key("attachment")
                    .gap(10.)
                    .center_y()
                    .px(6.)
                    .child(thumbnail)
                    .child(
                        text(name)
                            .font(l.label)
                            .color(if image.error().is_some() {
                                t.danger
                            } else {
                                t.ink
                            })
                            .w(0.)
                            .grow(1.)
                            .wrap_anywhere(),
                    )
                    .child(remove),
            );
        }
    }
    #[cfg(target_os = "ios")]
    let editor = crate::ios::draft(s, l.compact, &format!("Message {}", s.latest.agent.name()))
        .w(0.)
        .grow(1.);
    #[cfg(not(target_os = "ios"))]
    let editor = draft(s, l);
    dock.child(
        row()
            .key("compose-row")
            .w_full()
            .gap(9.)
            .items_end()
            .children(leading)
            .child(editor),
    )
}

#[cfg(not(target_os = "ios"))]
fn draft(s: &Chat, l: Layout) -> El {
    let t = l.t;
    // A key or click from the outgoing view can be delivered after the next agent opens.
    let origin = s.routes.generation;
    let submit = move |s: &mut Chat, tx: &mut rune::Tx| {
        if s.current(origin) {
            s.submit(tx);
        }
    };
    let name = format!("Message {}", s.latest.agent.name());
    let edit = text_input(&s.draft, l.body)
        .key("message")
        .label(&name)
        .w_full()
        .wrap_anywhere()
        .color(t.ink)
        .caret(t.ink, t.accent_soft)
        .placeholder(name, t.ink_soft)
        .on_edit(|s: &mut Chat| &mut s.draft)
        .on_input_change(Chat::changed)
        .on_submit(submit);
    let edit = rune::auto_grow(
        edit,
        1,
        if l.compact {
            3
        } else if l.small {
            5
        } else {
            8
        },
    )
    .w(0.)
    .grow(1.)
    .key("editor-scroll");
    let side = l.field_height();
    let diameter = if l.phone { 32. } else { 24. };
    let active = s.can_send();
    let send = el()
        .key("send")
        .role("button")
        .label("Send message")
        .focusable(active)
        .disabled(!active)
        .size(side, side)
        .center()
        .radius(side / 2.)
        .focus_ring(2., -1., t.ring)
        .on_press_tx(submit)
        .press_scale(if t.reduced_motion { 1. } else { 0.94 })
        .child(
            el().size(diameter, diameter)
                .radius(diameter / 2.)
                .center()
                .fill(if active { t.ink } else { t.ink.alpha(0.10) })
                .child(icon(&UP, if l.phone { 18. } else { 15. }).color(if active {
                    t.on_primary
                } else {
                    t.ink_soft
                })),
        );
    let editor = row()
        .key("composer")
        .w(0.)
        .grow(1.)
        .min_h(side)
        .pl(if l.phone { 16. } else { 13. })
        .center_y()
        .gap(4.)
        .radius(side / 2.)
        .focus_within_ring(1., -1., t.line_strong)
        .child(edit.my(8.))
        .child(send.self_end())
        .on_press_tx(|_: &mut Chat, tx| tx.focus("message", false));
    l.glass(editor)
}

use super::{Layout, notice};
use crate::chat::Chat;
use rune::{El, Icon, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use rune::{icon, text_input};
#[cfg(not(target_os = "ios"))]
use soft_glass::Button;
use soft_glass::icons;

pub(crate) const ATTACH_LABEL: &str = "Attach image or insert text file";
pub(crate) const SEND_LABEL: &str = "Send message";

#[cfg(not(target_os = "ios"))]
const UP: Icon = Icon::svg(
    "send",
    r#"<svg viewBox="0 0 24 24"><path d="M12 20V4M5 11l7-7 7 7" stroke="currentColor" stroke-width="2.4" fill="none" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
);
pub(super) const ADD: Icon = Icon::svg(
    "attach",
    r#"<svg viewBox="0 0 24 24"><path d="M12 4v16M4 12h16" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" fill="none"/></svg>"#,
);

pub(crate) struct Keyboard {
    pub height: rune::Live<f32>,
    target: std::cell::Cell<f32>,
    tracking: std::cell::Cell<Option<std::time::Instant>>,
}

impl Keyboard {
    pub fn new(height: f32) -> Self {
        Self {
            height: rune::Live::new(height),
            target: height.into(),
            tracking: None.into(),
        }
    }

    pub fn move_to(&self, target: f32, reduced: bool) {
        let changed = self.target.replace(target) != target;
        if reduced {
            self.tracking.set(None);
            self.height.snap(target);
        } else if changed {
            self.height.set(target);
            #[cfg(target_os = "ios")]
            {
                self.tracking.set(Some(std::time::Instant::now()));
                self.sample(crate::ios::keyboard_overlap());
            }
        }
    }

    #[cfg(any(target_os = "ios", test))]
    pub fn sample(&self, shown: Option<f32>) -> bool {
        let target = self.target.get();
        if let Some(y) = shown.filter(|v| v.is_finite())
            && (y - target).abs() > 0.5
        {
            self.height.snap(y.max(0.));
            return true;
        }
        self.tracking.set(None);
        self.height.snap(target);
        false
    }

    #[cfg(target_os = "ios")]
    pub fn poll(&self, tx: &mut rune::Tx) {
        let Some(start) = self.tracking.get() else {
            return;
        };
        // A detached or interrupted keyboard must never keep the app awake.
        let visible = (start.elapsed().as_secs_f32() < 0.6)
            .then(crate::ios::keyboard_overlap)
            .flatten();
        if self.sample(visible) {
            tx.wake_after(std::time::Duration::ZERO);
        }
    }
}

pub(crate) fn resize(l: Layout) -> rune::Curve {
    let [x1, y1, x2, y2] = l.t.ease;
    rune::Curve::tween(l.t.dur, rune::Easing::cubic(x1, y1, x2, y2))
}

pub(crate) fn bottom_gap(l: Layout) -> f32 {
    if l.compact {
        6.
    } else if l.small {
        10.
    } else {
        14.
    }
}

pub(crate) fn composer(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let mut dock = col()
        .key("dock")
        .frame_motion(resize(l))
        .w(l.width)
        .gap(8.)
        .pt(if l.compact { 4. } else { 8. })
        .pb(bottom_gap(l));
    if !l.compact {
        dock = dock.children(notice(s, l));
    }
    if !s.at_bottom && !l.compact {
        #[cfg(target_os = "ios")]
        {
            dock = dock.child(
                crate::ios::button("latest", "Jump to latest", "arrow.down", true, |_, tx| {
                    tx.scroll_to_bottom("thread")
                })
                .size(l.jump_height(), l.jump_height())
                .self_center(),
            );
        }
        #[cfg(not(target_os = "ios"))]
        {
            dock = dock.child(
                el().key("latest")
                    .role("button")
                    .label("Jump to latest")
                    .focusable(true)
                    .px(14.)
                    .h(l.jump_height())
                    .radius(17.)
                    .self_center()
                    .center()
                    .fill(t.surface_raised)
                    .border(1., t.line)
                    .child(text("Jump to latest").font(l.label).color(t.ink))
                    .on_press_tx(|_: &mut Chat, tx| tx.scroll_to_bottom("thread")),
            );
        }
    }
    let mut preview = None;
    if let Some((source, image)) = &s.attachment {
        let name = match (image.is_ready(), image.error()) {
            (_, Some(_)) => "Image unavailable",
            (false, _) => "Preparing image…",
            _ => source.name(),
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
            preview = Some(row().center_y().gap(6.).child(thumbnail).child(remove));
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
                            .color(t.ink)
                            .w(0.)
                            .grow(1.)
                            .wrap_anywhere(),
                    )
                    .child(remove),
            );
        }
    }
    // A compact image preview replaces the file action. Pending sends only disable it.
    let attach = preview.is_none().then_some(s.pending.is_none());
    let placeholder = format!("Message {}", s.bot().name(s));
    #[cfg(target_os = "ios")]
    let editor = crate::ios::draft(s, l, placeholder, attach).w(0.).grow(1.);
    #[cfg(not(target_os = "ios"))]
    let editor = draft(s, l, placeholder, attach);
    l.edge(dock, super::Edge::Dock).child(
        row()
            .key("compose-row")
            .frame_motion(resize(l))
            .w_full()
            .gap(9.)
            .items_end()
            .children(preview)
            .child(editor),
    )
}

#[cfg(not(target_os = "ios"))]
fn draft(s: &Chat, l: Layout, name: String, attach: Option<bool>) -> El {
    let t = l.t;
    // A key or click from the outgoing view can be delivered after the next agent opens.
    let origin = s.routes.generation;
    let submit = move |s: &mut Chat, tx: &mut rune::Tx| {
        if s.current(origin) {
            s.submit(tx);
        }
    };
    let edit = text_input(&s.draft, l.body)
        .key("message")
        .frame_motion(resize(l))
        .label(&name)
        .w_full()
        .wrap_anywhere()
        .color(t.ink)
        .caret(t.ink, t.accent_soft)
        .placeholder(name, t.ink_soft)
        .on_edit(|s: &mut Chat| &mut s.draft)
        .on_input_change(Chat::changed)
        .on_submit(submit);
    // Keep the wrap threshold independent of the extra width after expansion.
    let inline = l.width - 2. * (l.field_height() + 3.);
    let expanded = !l.compact
        && (s.draft.text.contains('\n') || rune::text::advance(&s.draft.text, l.body) > inline);
    let edit = rune::auto_grow(
        edit,
        if expanded { 2 } else { 1 },
        if l.compact {
            3
        } else if l.small {
            5
        } else {
            8
        },
    )
    .key("editor-scroll");
    let file = attach.map(|enabled| {
        action(l, "file", ATTACH_LABEL, &ADD, enabled, false).on_press_tx(Chat::choose_attachment)
    });
    let send = action(l, "send", SEND_LABEL, &UP, s.can_send(), true).on_press_tx(submit);
    capsule(l, file, edit, send, expanded)
        .on_press_tx(|_: &mut Chat, tx| tx.focus("message", false))
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn capsule(
    l: Layout,
    leading: Option<El>,
    editor: El,
    trailing: El,
    expanded: bool,
) -> El {
    let side = l.field_height();
    let motion = resize(l);
    let inset = if expanded { 15. } else { side + 3. };
    let padding = ((side - l.body.line_height) / 2.).max(4.);
    let left = if leading.is_none() { 15. } else { inset };
    let bar = col()
        .key("composer")
        .w(0.)
        .grow(1.)
        .min_h(side)
        .pl(left)
        .pr(inset)
        .pt(if expanded { 9. } else { padding })
        .pb(if expanded { side + 1. } else { padding })
        .radius(side / 2.)
        .frame_motion(motion)
        .focus_within_ring(1., -1., l.t.line_strong)
        .children(leading.map(|button| button.pin(Some(0.), None, None, Some(0.))))
        .child(editor.w_full().frame_motion(motion))
        .child(trailing.pin(None, None, Some(0.), Some(0.)));
    l.glass(bar).backdrop_blur(0.)
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn action(
    l: Layout,
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    enabled: bool,
    primary: bool,
) -> El {
    let t = l.t;
    let side = l.field_height();
    let diameter = side - 12.;
    let (fill, ink) = if primary && enabled {
        (t.ink, t.on_primary)
    } else {
        (
            t.ink.alpha(if t.is_dark() { 0.12 } else { 0.07 }),
            if enabled {
                t.ink_soft
            } else {
                t.ink.alpha(0.4)
            },
        )
    };
    el().key(key)
        .frame_motion(resize(l))
        .role("button")
        .label_static(label)
        .focusable(enabled)
        .disabled(!enabled)
        .size(side, side)
        .center()
        .radius(side / 2.)
        .focus_ring(2., -1., t.ring)
        .press_scale(if t.reduced_motion { 1. } else { 0.94 })
        .child(
            el().size(diameter, diameter)
                .radius(diameter / 2.)
                .center()
                .fill(fill)
                .hover_brightness(if enabled {
                    if t.is_dark() { 1.2 } else { 0.96 }
                } else {
                    1.
                })
                .child(icon(glyph, if l.phone { 20. } else { 17. }).color(ink)),
        )
}

use crate::{
    character::{CHARACTERS, COLORS, MATERIALS, avatar},
    chat::{Chat, Page},
    session::Command,
    view::{Layout, notice},
};
use rune::{El, Haptic, ScrollSpec, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use soft_glass::Switch;
use soft_glass::{Button, MascotState, Segmented, Size, Theme, Variant};

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub struct Appearance {
    pub character: usize,
    pub material: usize,
    pub color: usize,
}

impl Appearance {
    // Store names so a new ordering of the gallery preserves the user's choice.
    pub fn load(value: &str) -> Self {
        let mut lines = value.lines();
        let (face, material, color) = (lines.next(), lines.next(), lines.next());
        Self {
            character: CHARACTERS
                .iter()
                .position(|&n| Some(n) == face)
                .unwrap_or_default(),
            material: MATERIALS
                .iter()
                .position(|&n| Some(n) == material)
                .unwrap_or_default(),
            color: COLORS
                .iter()
                .position(|&(n, _)| Some(n) == color)
                .unwrap_or_default(),
        }
    }

    pub fn encode(self) -> String {
        format!(
            "{}\n{}\n{}\n",
            CHARACTERS[self.character], MATERIALS[self.material], COLORS[self.color].0
        )
    }
}

impl Chat {
    fn save_appearance(&mut self) {
        if let Some(path) = &self.preferences {
            let temporary = path.with_extension("new");
            if std::fs::write(&temporary, self.appearance.encode())
                .and_then(|_| std::fs::rename(&temporary, path))
                .is_err()
            {
                self.error = Some("Couldn’t save this appearance.".into());
            }
        }
    }
}

fn materials(s: &Chat, t: Theme) -> El {
    let items: Vec<_> = MATERIALS.iter().map(|&name| (name, name)).collect();
    Segmented {
        size: Size::Lg,
        ..Default::default()
    }
    .view(
        t,
        "material",
        "Material",
        &items,
        MATERIALS[s.appearance.material],
        |s: &mut Chat, name| {
            if let Some(index) = MATERIALS.iter().position(|&n| n == name) {
                s.appearance.material = index;
                s.save_appearance();
            }
        },
    )
    .self_center()
}

fn colors(s: &Chat, t: Theme) -> El {
    let mut palette = row().key("colors").w_full().justify_between();
    for (i, &(name, hex)) in COLORS.iter().enumerate() {
        let chosen = s.appearance.color == i;
        palette = palette.child(
            el().key(format!("color-{i}"))
                .label(name)
                .role("button")
                .focusable(true)
                .checked(chosen)
                .w(0.)
                .grow(1.)
                .h(44.)
                .center()
                .radius(22.)
                .press_scale(if t.reduced_motion { 1. } else { 0.93 })
                .focus_ring(2., 1., t.ring)
                .child(
                    el().size(34., 34.)
                        .radius(17.)
                        .center()
                        .border(if chosen { 1.5 } else { 0. }, t.ink)
                        .child(
                            el().size(25., 25.)
                                .radius(12.5)
                                .fill(rune::color::hex(hex).unwrap_or(t.ink)),
                        ),
                )
                .on_press_tx(move |s: &mut Chat, tx| {
                    s.appearance.color = i;
                    s.save_appearance();
                    tx.haptic(Haptic::Selection);
                }),
        );
    }
    palette
}

fn faces(s: &Chat, t: Theme, width: f32) -> El {
    let columns = if width >= 308. { 6. } else { 4. };
    let side = ((width + 6.) / columns).floor() - 6.;
    let mut gallery = row()
        .key("gallery")
        .gap(6.)
        .w_full()
        .flex_wrap()
        .justify_between();
    let still = Theme {
        reduced_motion: true,
        ..t
    };
    for (i, &name) in CHARACTERS.iter().enumerate() {
        let chosen = s.appearance.character == i;
        let face = Appearance {
            character: i,
            ..s.appearance
        };
        gallery = gallery.child(
            el().key(format!("face-{i}"))
                .size(side, side.min(56.))
                .radius(16.)
                .role("button")
                .label(name)
                .checked(chosen)
                .focusable(true)
                .fill(if chosen { t.bg_sunken } else { t.surface })
                .border(1., if chosen { t.ink } else { t.line })
                .focus_ring(2., 1., t.ring)
                .press_scale(if t.reduced_motion { 1. } else { 0.95 })
                .center()
                .child(avatar(
                    face,
                    s.images.as_ref(),
                    MascotState::Idle,
                    &format!("choice-{i}"),
                    false,
                    still,
                ))
                .on_press_tx(move |s: &mut Chat, tx| {
                    s.appearance.character = i;
                    s.save_appearance();
                    tx.haptic(Haptic::Selection);
                }),
        );
    }
    gallery
}

fn sign_out(l: Layout) -> El {
    let t = l.t;
    let explanation = "Sync unsent messages first. Signing out clears saved messages and your draft on this device. Chad keeps working on tasks you’ve sent.";
    let cancel = Button::default()
        .view(t, "Cancel", |s: &mut Chat| s.page = Page::Settings)
        .key("cancel-logout");
    let confirm = Button {
        variant: Variant::Danger,
        ..Default::default()
    }
    .view(t, "Sign out", |s: &mut Chat| {
        s.dispatch(Command::Logout);
    })
    .key("confirm-logout");
    col()
        .w_full()
        .gap(18.)
        .child(
            text("Sign out of this device?")
                .font(l.heading())
                .color(t.ink)
                .wrap(),
        )
        .child(text(explanation).font(l.body).color(t.ink_soft).wrap())
        .child(row().gap(10.).child(cancel).child(confirm))
}

pub fn settings(s: &Chat, l: Layout) -> El {
    let t = l.t;
    let width = l.width.min(410.);
    let mut pane = col().w(width).pt(10.).pb(24.).gap(14.);
    if s.page == Page::SignOut {
        pane = pane.child(sign_out(l));
    } else {
        #[cfg(target_os = "ios")]
        let notifications = crate::ios::switch(s.latest.notifications, |s, _| {
            s.set_notifications(!s.latest.notifications)
        })
        .size(62., 44.);
        #[cfg(not(target_os = "ios"))]
        let notifications = Switch {
            size: Size::Lg,
            checked: s.latest.notifications,
            ..Default::default()
        }
        .view(t, "Notifications", |s: &mut Chat| {
            s.set_notifications(!s.latest.notifications)
        })
        .key("notifications");
        pane = pane
            .child(
                row()
                    .gap(14.)
                    .center_y()
                    .self_center()
                    .child(avatar(
                        s.appearance,
                        s.images.as_ref(),
                        MascotState::Idle,
                        "chosen",
                        true,
                        t,
                    ))
                    .child(
                        col()
                            .gap(2.)
                            .child(text("Chad").font(l.heading()).color(t.ink))
                            .child(text("Chief of Staff").font(l.body).color(t.ink_soft)),
                    ),
            )
            .child(materials(s, t))
            .child(colors(s, t))
            .child(faces(s, t, width))
            .child(el().h(1.).w_full().fill(t.line))
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(14.)
                    .child(
                        col()
                            .w(0.)
                            .grow(1.)
                            .gap(4.)
                            .child(text("Notifications").font(l.body).color(t.ink))
                            .child(
                                text(if s.latest.notifications && !s.latest.push_ready {
                                    "Waiting for registration."
                                } else if s.latest.push_ready {
                                    "Ready on this device."
                                } else {
                                    "When Chad finishes or needs you."
                                })
                                .font(l.label)
                                .color(t.ink_soft)
                                .wrap(),
                            ),
                    )
                    .child(notifications),
            )
            .child(el().w_full().h(1.).fill(t.line))
            .child(
                Button {
                    variant: Variant::Ghost,
                    ..Default::default()
                }
                .view(t, "Sign out", |s: &mut Chat| s.page = Page::SignOut)
                .key("logout")
                .self_center(),
            );
    }
    let area = col()
        .key(if s.page == Page::SignOut {
            "sign-out"
        } else {
            "preferences"
        })
        .w_full()
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec::default())
        .items_center()
        .child(pane.children(notice(s, l)));
    #[cfg(target_os = "ios")]
    let area = crate::ios::viewport(area);
    area
}

use crate::{
    character::{CHARACTERS, COLORS, MATERIALS, avatar},
    chat::{Chat, Page},
    session::Command,
    view::{Layout, notice},
};
use meeseeks_device::Agent;
use meeseeks_studio::Mode;
use rune::{El, Haptic, ScrollSpec, col, el, row, text};
#[cfg(not(target_os = "ios"))]
use soft_glass::Switch;
use soft_glass::{Button, Segmented, Size, Theme, Variant};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Clone, Copy, Hash)]
pub struct Appearance {
    pub character: usize,
    pub material: usize,
    pub color: usize,
}

const MEESEEKS: usize = CHARACTERS.len();

impl Default for Appearance {
    fn default() -> Self {
        Self {
            character: MEESEEKS,
            material: 0,
            color: 5,
        }
    }
}

impl Appearance {
    pub fn meeseeks(self) -> bool {
        self.character == MEESEEKS
    }

    fn select(&mut self, character: usize) {
        self.character = character;
        if self.meeseeks() && MATERIALS[self.material] == "Flat" {
            self.material = 0;
        }
    }

    fn initial(agent: Agent) -> Self {
        match agent {
            Agent::Chad => Self::default(),
            Agent::Sales => Self::load("Sprout\nFluffy\nTeal"),
        }
    }

    // Store names so a new ordering of the gallery preserves the user's choice.
    pub fn load(value: &str) -> Self {
        let mut lines = value.lines();
        let (face, material, color) = (lines.next(), lines.next(), lines.next());
        let mut look = Self {
            character: MEESEEKS,
            material: MATERIALS
                .iter()
                .position(|&n| Some(n) == material)
                .unwrap_or_default(),
            color: COLORS
                .iter()
                .position(|&(n, _)| Some(n) == color)
                .unwrap_or(Self::default().color),
        };
        look.select(
            CHARACTERS
                .iter()
                .position(|&n| Some(n) == face)
                .unwrap_or(MEESEEKS),
        );
        look
    }

    pub fn encode(self) -> String {
        format!(
            "{}\n{}\n{}\n",
            CHARACTERS.get(self.character).unwrap_or(&"Meeseeks"),
            MATERIALS[self.material],
            COLORS[self.color].0
        )
    }
}

// Keep the original file for existing Chad installations.
fn character_file(base: &Path, agent: Agent) -> PathBuf {
    if agent == Agent::Chad {
        base.to_owned()
    } else {
        base.with_file_name(format!("character-{}", agent.id()))
    }
}

pub fn load_appearances(base: &Path) -> HashMap<Agent, Appearance> {
    Agent::ALL
        .into_iter()
        .map(|agent| {
            let look = std::fs::read_to_string(character_file(base, agent))
                .map(|value| Appearance::load(&value))
                .unwrap_or_else(|_| Appearance::initial(agent));
            (agent, look)
        })
        .collect()
}

impl Chat {
    pub fn look(&self, agent: Agent) -> Appearance {
        self.looks
            .get(&agent)
            .copied()
            .unwrap_or_else(|| Appearance::initial(agent))
    }

    pub fn appearance(&self) -> Appearance {
        self.bot().look(self)
    }

    pub fn change_appearance(&mut self, update: impl FnOnce(&mut Appearance)) {
        if self.blocked() || self.page != Page::Settings {
            return;
        }
        if let Some(i) = self.board.active {
            update(&mut self.board.locals[i].look);
            return;
        }
        let agent = self.latest.agent;
        let look = self
            .looks
            .entry(agent)
            .or_insert_with(|| Appearance::initial(agent));
        update(look);
        if let Some(base) = &self.preferences {
            let path = character_file(base, agent);
            let temporary = path.with_extension("new");
            if std::fs::write(&temporary, look.encode())
                .and_then(|_| std::fs::rename(&temporary, path))
                .is_err()
            {
                self.error = Some(crate::help::Help::new(
                    "This look won’t stick",
                    "Check available storage, then select the look again.",
                ));
            }
        }
    }
}

fn materials(s: &Chat, t: Theme) -> El {
    let items: Vec<_> = MATERIALS
        .iter()
        .filter(|&&name| !s.appearance().meeseeks() || name != "Flat")
        .map(|&name| (name, name))
        .collect();
    Segmented {
        size: Size::Lg,
        ..Default::default()
    }
    .view(
        t,
        "material",
        "Material",
        &items,
        MATERIALS[s.appearance().material],
        |s: &mut Chat, name| {
            if let Some(index) = MATERIALS.iter().position(|&n| n == name) {
                s.change_appearance(|look| look.material = index);
            }
        },
    )
    .self_center()
}

fn colors(s: &Chat, t: Theme) -> El {
    let mut palette = row().key("colors").w_full().justify_between();
    let appearance = s.appearance();
    for (i, &(name, hex)) in COLORS.iter().enumerate() {
        let chosen = appearance.color == i;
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
                    s.change_appearance(|look| look.color = i);
                    tx.haptic(Haptic::Selection);
                }),
        );
    }
    palette
}

fn faces(s: &Chat, l: Layout, width: f32, finish: Option<Appearance>) -> El {
    let t = l.t;
    let columns = ((width + 6.) / 50.).floor().clamp(1., 5.);
    let side = ((width + 6.) / columns).floor() - 6.;
    let Some(appearance) = finish else {
        let rows = (CHARACTERS.len() + 1).div_ceil(columns as usize);
        return el()
            .w_full()
            .h((side.min(68.) + 6.) * rows as f32 - 6.)
            .center()
            .child(text("Loading characters…").font(l.label).color(t.ink_soft));
    };
    let selected = s.appearance().character;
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
    for (i, name) in
        std::iter::once((MEESEEKS, "Meeseeks")).chain(CHARACTERS.iter().copied().enumerate())
    {
        let chosen = selected == i;
        let mut face = appearance;
        face.select(i);
        gallery = gallery.child(
            el().key(format!("face-{i}"))
                .size(side, side.min(68.))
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
                    Mode::Idle,
                    &format!("choice-{i}"),
                    (side - 6.).min(62.),
                    still,
                ))
                .on_press_tx(move |s: &mut Chat, tx| {
                    s.change_appearance(|look| look.select(i));
                    tx.haptic(Haptic::Selection);
                }),
        );
    }
    gallery
}

fn sign_out(l: Layout) -> El {
    let t = l.t;
    let explanation = "Sync unsent messages first. Signing out clears all saved conversations and drafts on this device. Tasks you’ve sent keep running.";
    let cancel = Button::default()
        .view(t, "Cancel", |s: &mut Chat| s.page = Page::Settings)
        .key("cancel-logout");
    let confirm = Button {
        variant: Variant::Danger,
        ..Default::default()
    }
    .view(t, "Sign out", |s: &mut Chat| {
        if s.page == Page::SignOut {
            s.dispatch(Command::Logout);
        }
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
        let selected = s.appearance();
        let finish = s.gallery.visible(s.images.as_ref(), selected);
        let mut preview = finish.unwrap_or(selected);
        preview.select(selected.character);
        pane = pane
            .child(
                row()
                    .gap(14.)
                    .center_y()
                    .self_center()
                    .child(avatar(
                        preview,
                        s.images.as_ref(),
                        Mode::Idle,
                        "chosen",
                        76.,
                        t,
                    ))
                    .child(
                        col()
                            .gap(2.)
                            .child(
                                text(s.bot().name(s).to_owned())
                                    .font(l.heading())
                                    .color(t.ink),
                            )
                            .child(
                                text(if s.board.active.is_some() {
                                    "Local preview"
                                } else {
                                    s.latest.agent.role()
                                })
                                .font(l.body)
                                .color(t.ink_soft),
                            ),
                    ),
            )
            .child(materials(s, t))
            .child(colors(s, t))
            .child(faces(s, l, width, finish))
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
                                    "When an agent finishes or needs you."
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

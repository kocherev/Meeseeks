use crate::{
    character::{CHARACTERS, COLORS, MATERIALS, avatar},
    chat::{Chat, Page},
    roster::Bot,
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

#[derive(Clone, Copy)]
pub struct Profile {
    pub character: usize,
    pub color: usize,
}

#[derive(Default)]
pub struct Looks {
    material: usize,
    profiles: HashMap<Agent, Profile>,
}

impl Profile {
    pub fn named(character: &str, color: &str) -> Self {
        Self {
            character: CHARACTERS
                .iter()
                .position(|&name| name == character)
                .unwrap_or(MEESEEKS),
            color: COLORS
                .iter()
                .position(|&(name, _)| name == color)
                .unwrap_or(Appearance::default().color),
        }
    }

    fn initial(agent: Agent) -> Self {
        match agent {
            Agent::Chad => Appearance::default().profile(),
            Agent::Sales => Self::named("Sprout", "Teal"),
            Agent::Custom(_) => {
                // A rename or a different roster order should never change the face.
                let seed = agent
                    .id()
                    .bytes()
                    .fold(0u32, |n, b| n.wrapping_mul(31).wrapping_add(u32::from(b)))
                    as usize;
                Self {
                    character: seed % CHARACTERS.len(),
                    color: (seed / CHARACTERS.len()) % COLORS.len(),
                }
            }
        }
    }

    fn with_material(self, material: usize) -> Appearance {
        Appearance {
            character: self.character,
            color: self.color,
            material,
        }
    }
}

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

    fn profile(self) -> Profile {
        Profile {
            character: self.character,
            color: self.color,
        }
    }

    // Store names so a new ordering of the gallery preserves the user's choice.
    pub fn load(value: &str) -> Self {
        let mut lines = value.lines();
        let (face, material, color) = (lines.next(), lines.next(), lines.next());
        let profile = Profile::named(face.unwrap_or_default(), color.unwrap_or_default());
        profile.with_material(
            MATERIALS
                .iter()
                .position(|&n| Some(n) == material)
                .unwrap_or_default(),
        )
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

pub fn load_appearances(base: &Path) -> Looks {
    let mut looks = Looks::default();
    for agent in Agent::ALL {
        if let Ok(value) = std::fs::read_to_string(character_file(base, agent)) {
            looks.insert(agent, Appearance::load(&value));
        }
    }
    looks
}

impl Looks {
    pub fn load_custom(&mut self, base: &Path, roster: &meeseeks_device::roster::Roster) {
        for profile in &roster.agents {
            let agent = profile.id;
            if matches!(agent, Agent::Custom(_)) {
                self.profiles.entry(agent).or_insert_with(|| {
                    std::fs::read_to_string(character_file(base, agent))
                        .map(|value| Appearance::load(&value).profile())
                        .unwrap_or_else(|_| Profile::initial(agent))
                });
            }
        }
    }

    pub fn insert(&mut self, agent: Agent, look: Appearance) {
        // The original character file wins when legacy profiles disagree.
        if agent == Agent::Chad || self.profiles.is_empty() {
            self.material = look.material;
        }
        self.profiles.insert(agent, look.profile());
    }

    fn get(&self, agent: Agent) -> Appearance {
        self.profiles
            .get(&agent)
            .copied()
            .unwrap_or_else(|| Profile::initial(agent))
            .with_material(self.material)
    }
}

impl Chat {
    pub fn appearance_for(&self, bot: Bot) -> Appearance {
        match bot {
            Bot::Connected(agent) => self.looks.get(agent),
            Bot::Local(i) => self.board.locals[i]
                .profile
                .with_material(self.looks.material),
        }
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance_for(self.bot())
    }

    fn change_profile(&mut self, update: impl FnOnce(&mut Profile)) {
        if self.blocked() || self.page != Page::Settings {
            return;
        }
        if let Some(i) = self.board.active {
            update(&mut self.board.locals[i].profile);
            return;
        }
        let agent = self.latest.agent;
        let profile = self
            .looks
            .profiles
            .entry(agent)
            .or_insert_with(|| Profile::initial(agent));
        update(profile);
        self.save_look(agent);
    }

    pub fn change_material(&mut self, material: usize) {
        if self.blocked() || self.page != Page::Settings {
            return;
        }
        self.looks.material = material;
        // Save the shared finish once, with the original character's own shape and color.
        self.save_look(Agent::Chad);
    }

    fn save_look(&mut self, agent: Agent) {
        if let Some(base) = &self.preferences {
            let path = character_file(base, agent);
            let temporary = path.with_extension("new");
            let look = self.looks.get(agent);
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

fn materials(s: &Chat, l: Layout) -> El {
    let sidebar = l.sidebar.is_some();
    let items: Vec<_> = MATERIALS.iter().map(|&name| (name, name)).collect();
    Segmented {
        size: Size::Lg,
        ..Default::default()
    }
    .view(
        l.t,
        "material",
        "Material",
        &items,
        MATERIALS[s.appearance().material],
        move |s: &mut Chat, name| {
            if let Some(index) = MATERIALS.iter().position(|&n| n == name) {
                s.change_material(index);
                if sidebar {
                    crate::character::prepare_sidebar(s);
                }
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
                    s.change_profile(|look| look.color = i);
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
        let face = Appearance {
            character: i,
            ..appearance
        };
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
                    s.change_profile(|look| look.character = i);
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
        let preview = Appearance {
            character: selected.character,
            ..finish.unwrap_or(selected)
        };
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
                            .max_w(width - 76. - 14.)
                            .gap(2.)
                            .child(
                                text(s.bot().name(s).to_owned())
                                    .font(l.heading())
                                    .color(t.ink)
                                    .wrap_anywhere(),
                            )
                            .child(
                                text(s.bot().role(s).to_owned())
                                    .font(l.body)
                                    .color(t.ink_soft)
                                    .wrap_anywhere(),
                            ),
                    ),
            )
            .child(materials(s, l))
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

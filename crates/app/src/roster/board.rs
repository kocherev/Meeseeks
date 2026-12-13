use crate::{
    chat::{Chat, Page},
    settings::{Appearance, Profile},
};
use meeseeks_device::Agent;
use meeseeks_studio::Mode;
use rune::{TextEdit, Tx};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Bot {
    Connected(Agent),
    Local(usize),
}

pub(crate) struct Local {
    pub name: String,
    pub profile: Profile,
}

pub(crate) struct Board {
    pub pinned: Vec<Bot>,
    pub locals: Vec<Local>,
    pub active: Option<usize>,
    pub lifted: Option<Bot>,
    pub naming: bool,
    pub name: TextEdit,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            pinned: Agent::ALL.map(Bot::Connected).to_vec(),
            locals: Vec::new(),
            active: None,
            lifted: None,
            naming: false,
            name: TextEdit::default(),
        }
    }
}

impl Bot {
    pub fn key(self) -> String {
        match self {
            Self::Connected(a) => format!("agent-{}", a.id()),
            Self::Local(i) => format!("agent-local-{i}"),
        }
    }

    pub fn name(self, s: &Chat) -> &str {
        match self {
            Self::Connected(a) => s.profile(a).map_or(a.name(), |p| p.name.as_str()),
            Self::Local(i) => &s.board.locals[i].name,
        }
    }

    pub fn role(self, s: &Chat) -> &str {
        match self {
            Self::Connected(a) => s.profile(a).map_or(a.role(), |p| p.role.as_str()),
            Self::Local(_) => "Local preview",
        }
    }

    pub fn look(self, s: &Chat) -> Appearance {
        let mut look = s.appearance_for(self);
        // Keep the sidebar on the same finish as the picker during an asynchronous swap.
        if s.page == Page::Settings
            && let Some(visible) = s.gallery.visible(s.images.as_ref(), look)
        {
            look.material = visible.material;
            if self == s.bot() {
                look.color = visible.color;
            }
        }
        look
    }

    pub fn mood(self, s: &Chat) -> Mode {
        match self {
            Self::Connected(a) if s.board.active.is_none() => super::mood(s, a),
            _ if s.offscreen => Mode::Sleep,
            _ if self == s.bot() && !s.draft.text.is_empty() => Mode::Listen,
            _ => Mode::Idle,
        }
    }

    pub fn available(self, s: &Chat) -> bool {
        match self {
            Self::Connected(a) => s.available(a),
            Self::Local(i) => s.session.is_none() && i < s.board.locals.len(),
        }
    }
}

impl Board {
    #[cfg(feature = "preview")]
    pub fn examples() -> Self {
        let mut board = Self::default();
        for (name, character, color) in [
            ("Scout", "Rocket", "Orange"),
            ("Scribe", "Book", "Purple"),
            ("Pixel", "Camera", "Pink"),
            ("Nova", "Star", "Amber"),
            ("Muse", "Palette", "Purple"),
            ("Atlas", "Cloud", "Blue"),
            ("Echo", "Ghost", "Teal"),
            ("Pip", "Bunny", "Pink"),
        ] {
            board.locals.push(Local {
                name: name.into(),
                profile: Profile::named(character, color),
            });
        }
        board.pinned.extend([Bot::Local(0), Bot::Local(1)]);
        board
    }

    pub fn valid_name(&self) -> bool {
        let name = self.name.text.trim();
        !name.is_empty()
            && !self.name.is_composing()
            && name.chars().count() <= 32
            && !name.contains(char::is_control)
            && !Agent::ALL
                .iter()
                .any(|a| a.name().eq_ignore_ascii_case(name))
            && !self
                .locals
                .iter()
                .any(|a| a.name.eq_ignore_ascii_case(name))
    }
}

impl Chat {
    pub(crate) fn bot(&self) -> Bot {
        self.board
            .active
            .map_or(Bot::Connected(self.latest.agent), Bot::Local)
    }

    pub(crate) fn move_bot(&mut self, id: Bot, pinned: bool, tx: &mut Tx) {
        if self.blocked() || !id.available(self) || self.board.pinned.contains(&id) == pinned {
            return;
        }
        if pinned {
            self.board.pinned.push(id);
        } else {
            self.board.pinned.retain(|item| *item != id);
        }
        tx.instant();
        tx.scroll_into_view_in("roster", id.key());
    }

    pub(crate) fn open_bot(&mut self, id: Bot, tx: &mut Tx) {
        if self.blocked() || !id.available(self) {
            return;
        }
        self.board.naming = false;
        #[cfg(feature = "preview")]
        if self.session.is_none() && (self.board.active.is_some() || matches!(id, Bot::Local(_))) {
            if self.bot() == id {
                self.enter_chat(tx);
                return;
            }
            let (active, next) = match id {
                Bot::Connected(a) => (None, crate::preview::conversation(a)),
                Bot::Local(i) => (
                    Some(i),
                    crate::session::Snapshot {
                        paired: true,
                        connected: true,
                        agents: Agent::ALL.to_vec(),
                        ..Default::default()
                    },
                ),
            };
            self.change_editor(id, &next.draft, tx);
            self.board.active = active;
            self.apply(next);
            return;
        }
        if let Bot::Connected(a) = id {
            self.select(a, tx);
        }
    }

    pub(crate) fn start_bot(&mut self, tx: &mut Tx) {
        if !cfg!(feature = "preview") || self.session.is_some() || self.blocked() {
            return;
        }
        self.board.name = TextEdit::default();
        self.board.naming = true;
        tx.focus_when_shown("agent-name", false);
    }

    pub(crate) fn create_bot(&mut self, tx: &mut Tx) {
        if !self.board.naming
            || !self.board.valid_name()
            || self.session.is_some()
            || self.blocked()
        {
            return;
        }
        let index = self.board.locals.len();
        let id = Bot::Local(index);
        self.board.locals.push(Local {
            name: self.board.name.text.trim().to_owned(),
            profile: Profile {
                character: index % crate::character::CHARACTERS.len(),
                color: index % crate::character::COLORS.len(),
            },
        });
        self.board.naming = false;
        self.board.name = TextEdit::default();
        tx.blur();
        tx.scroll_center_in("roster", id.key());
    }
}

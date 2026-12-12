//! One owner may react independently to either message in a turn.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    User,
    Chad,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reaction {
    Up,
    Down,
    Heart,
    Laugh,
    Surprised,
    Question,
}

impl Reaction {
    pub const ALL: [Self; 6] = [
        Self::Up,
        Self::Down,
        Self::Heart,
        Self::Laugh,
        Self::Surprised,
        Self::Question,
    ];

    pub const fn emoji(self) -> &'static str {
        match self {
            Self::Up => "👍",
            Self::Down => "👎",
            Self::Heart => "❤️",
            Self::Laugh => "😂",
            Self::Surprised => "😮",
            Self::Question => "❓",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Up => "Thumbs up",
            Self::Down => "Thumbs down",
            Self::Heart => "Heart",
            Self::Laugh => "Laugh",
            Self::Surprised => "Surprised",
            Self::Question => "Question",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Reactions {
    pub user: Option<Reaction>,
    pub chad: Option<Reaction>,
}

impl Reactions {
    pub(crate) fn apply(&mut self, edit: &Edit) {
        match edit.side {
            Side::User => self.user = edit.reaction,
            Side::Chad => self.chad = edit.reaction,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub operation: String,
    pub request: String,
    pub side: Side,
    // A missing field must never remove an existing reaction. Clearing uses explicit null.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub reaction: Option<Reaction>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    pub seq: i64,
    pub edit: Edit,
}

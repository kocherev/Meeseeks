//! Owner-visible roster metadata is synchronized separately from private instructions.
use crate::AgentId;
use serde::{Deserialize, Serialize};

pub const MAX_PROFILES: usize = 64;
pub const MAX_NAME_CHARS: usize = 32;
pub const MAX_ROLE_CHARS: usize = 64;
pub const MAX_SOUL_BYTES: usize = 8192;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    pub revision: i64,
    pub main: AgentId,
    pub agents: Vec<AgentProfile>,
}

impl Roster {
    pub fn profile(&self, id: AgentId) -> Option<&AgentProfile> {
        self.agents.iter().find(|agent| agent.id == id)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentProfile {
    pub id: AgentId,
    pub name: String,
    pub role: String,
    pub archived: bool,
    pub soul_revision: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Soul {
    pub agent: AgentId,
    pub revision: i64,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Create {
        name: String,
        role: String,
        soul: String,
    },
    Edit {
        id: AgentId,
        name: Option<String>,
        role: Option<String>,
    },
    SetMain {
        id: AgentId,
    },
    Archive {
        id: AgentId,
    },
    Restore {
        id: AgentId,
    },
    SetSoul {
        id: AgentId,
        soul: String,
    },
    UndoSoul {
        id: AgentId,
        revision: i64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub revision: i64,
    pub agent: AgentId,
}

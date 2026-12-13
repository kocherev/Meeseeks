//! Owner-visible roster metadata is synchronized separately from private instructions.
use crate::AgentId;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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

    pub fn active(&self) -> impl Iterator<Item = AgentId> + '_ {
        self.agents.iter().filter(|a| !a.archived).map(|a| a.id)
    }

    // A legacy server treats both built-ins as active and could release their offline work.
    pub(crate) fn has_archived_builtin(&self) -> bool {
        self.agents
            .iter()
            .any(|a| a.archived && AgentId::ALL.contains(&a.id))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.revision > 0
                && self.agents.len() <= MAX_PROFILES
                && self.active().any(|id| id == self.main),
            "Invalid roster or main agent."
        );
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for a in &self.agents {
            for (label, limit) in [(&a.name, MAX_NAME_CHARS), (&a.role, MAX_ROLE_CHARS)] {
                ensure!(
                    label.len() <= 4 * limit
                        && !label.is_empty()
                        && label.trim() == label
                        && label.chars().count() <= limit
                        && !label.chars().any(char::is_control),
                    "Invalid agent label."
                );
            }
            ensure!(
                (1..=self.revision).contains(&a.soul_revision)
                    && ids.insert(a.id)
                    && names.insert(a.name.to_lowercase()),
                "Invalid or duplicate agent."
            );
        }
        Ok(())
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

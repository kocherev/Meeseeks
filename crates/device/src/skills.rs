//! Reviewed skill metadata and per-agent assignments. No executable content travels here.
use crate::AgentId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub source: String,
    pub license: String,
    pub digest: String,
    pub access: Vec<String>,
    pub description: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Install {
        id: String,
        version: String,
    },
    /// Install from the catalog if needed and assign in the same transaction.
    Add {
        agent: AgentId,
        id: String,
        version: String,
        group: String,
    },
    /// Pin a reviewed edition. Selecting an older version rolls back only this agent.
    Assign {
        agent: AgentId,
        id: String,
        version: String,
        group: String,
    },
    SetEnabled {
        agent: AgentId,
        id: String,
        enabled: bool,
    },
    Remove {
        agent: AgentId,
        id: String,
    },
    Uninstall {
        id: String,
        version: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Assignment {
    pub agent: AgentId,
    pub id: String,
    pub version: String,
    pub group: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Snapshot {
    pub revision: i64,
    pub installed: Vec<Manifest>,
    pub assignments: Vec<Assignment>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Receipt {
    pub revision: i64,
    pub actor: Option<AgentId>,
    pub action: String,
    pub agent: Option<AgentId>,
    pub id: String,
    pub version: String,
    pub digest: String,
    pub group: Option<String>,
    pub enabled: Option<bool>,
    pub at_ms: i64,
}

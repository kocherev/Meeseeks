//! Owner controls for already approved feeds. Provisioning and data sources stay on Core.
use crate::AgentId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub agent: AgentId,
    pub id: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Receipt {
    pub revision: i64,
    pub approval_revision: i64,
    pub actor: Option<AgentId>,
    pub agent: AgentId,
    pub id: String,
    pub enabled: bool,
    pub at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Approval {
    pub agent: AgentId,
    pub id: String,
    pub label: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Snapshot {
    pub revision: i64,
    pub approval_revision: i64,
    pub approvals: Vec<Approval>,
}

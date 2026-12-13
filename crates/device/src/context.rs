//! Consent is scoped to an agent and a specific revision of its capture policy.
use crate::{Agent, roster::Roster};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const HISTORY: u8 = 2;
pub const DELEGATION: u8 = 3;
pub const CAPABILITIES: u8 = 4;
pub const COMPUTER: u8 = 5;
pub const VERSION: u8 = COMPUTER;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub agent: Agent,
    pub enabled: bool,
    pub revision: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u8,
    pub revision: i64,
    pub agents: Vec<Policy>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_revision: Option<i64>,
    /// A name in an offline message must still refer to the same specialist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roster_revision: Option<i64>,
    /// Offline work must not inherit tools added after the message was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_revision: Option<i64>,
}

impl Settings {
    fn policy(&self, agent: Agent) -> Option<&Policy> {
        self.agents.iter().find(|p| p.agent == agent)
    }

    pub fn grant(&self, agent: Agent) -> Option<Grant> {
        let policy = self.policy(agent)?;
        (self.version > 0).then_some(Grant {
            version: self.version.min(VERSION),
            capture_revision: (policy.enabled && (1..=self.revision).contains(&policy.revision))
                .then_some(policy.revision),
            roster_revision: None,
            capability_revision: (self.version >= CAPABILITIES && self.revision > 0)
                .then_some(self.revision),
        })
    }

    pub(crate) fn validate(&self, roster: &Roster, previous: Option<&Self>) -> Result<()> {
        ensure!(
            self.version > 0
                && self.revision >= 0
                && self.agents.len() == roster.agents.len()
                && roster.agents.iter().all(|a| self.policy(a.id).is_some())
                && self
                    .agents
                    .iter()
                    .all(|p| (0..=self.revision).contains(&p.revision)
                        && (!p.enabled || p.revision > 0)),
            "Memory settings do not match this roster."
        );
        if let Some(old) = previous {
            let newer = self.revision > old.revision;
            ensure!(
                self.revision >= old.revision
                    && (newer || self.agents.len() == old.agents.len())
                    && old
                        .agents
                        .iter()
                        .all(|before| self.policy(before.agent).is_some_and(
                            |now| now == before || (newer && now.revision > before.revision)
                        )),
                "Stale or conflicting memory settings."
            );
        }
        Ok(())
    }
}

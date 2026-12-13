//! Paired-owner catalog and connection changes stay outside chat, outbox and local storage.
use crate::{Device, Request, connections, session::OwnerError, skills};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct Query {
    /// Reuse this ID only to retry the same operation after losing a reply.
    pub request: String,
    pub operation: Operation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    #[serde(deserialize_with = "no_arguments")]
    Skills,
    SkillAudit {
        limit: usize,
    },
    Skill {
        expected_revision: i64,
        change: skills::Action,
    },
    #[serde(deserialize_with = "no_arguments")]
    Connections,
    ConnectionAudit {
        limit: usize,
    },
    Connection {
        expected_revision: i64,
        change: connections::Action,
    },
}

// Serde otherwise ignores extra fields on internally tagged unit variants.
fn no_arguments<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(input).map(|_| ())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Response {
    Skills {
        catalog: Vec<skills::Manifest>,
        snapshot: skills::Snapshot,
    },
    SkillAudit(Vec<skills::Receipt>),
    Skill(skills::Receipt),
    Connections(connections::Snapshot),
    ConnectionAudit(Vec<connections::Receipt>),
    Connection(connections::Receipt),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub request: String,
    pub response: Response,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub request: String,
    pub result: Result<Response, OwnerError>,
}

fn valid_request(request: &str) -> Result<()> {
    ensure!(
        (1..=110).contains(&request.len())
            && request
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "Invalid library request ID."
    );
    Ok(())
}

/// Imports are local operator changes and use the same request and revision limits.
pub fn validate_change(request: &str, expected_revision: i64) -> Result<()> {
    valid_request(request)?;
    ensure!(
        (0..i64::MAX).contains(&expected_revision),
        "Invalid library revision."
    );
    Ok(())
}

impl Operation {
    /// Core also checks the envelope before applying its own access and domain rules.
    pub fn validate(&self, request: &str) -> Result<()> {
        match self {
            Self::Skills | Self::Connections => (),
            Self::SkillAudit { limit } | Self::ConnectionAudit { limit } => {
                ensure!(
                    (1..=100).contains(limit),
                    "Request between 1 and 100 changes."
                );
            }
            Self::Skill {
                expected_revision, ..
            }
            | Self::Connection {
                expected_revision, ..
            } => {
                return validate_change(request, *expected_revision);
            }
        }
        valid_request(request)
    }

    fn accepts(&self, response: &Response) -> bool {
        match (self, response) {
            (Self::Skills, Response::Skills { snapshot, .. }) => snapshot.revision >= 0,
            (Self::Connections, Response::Connections(s)) => {
                s.revision >= 0
                    && s.approval_revision >= 0
                    && (s.approval_revision > 0 || s.approvals.is_empty())
            }
            (Self::SkillAudit { limit }, Response::SkillAudit(rows)) => {
                rows.len() <= *limit
                    && rows.iter().all(|r| r.revision > 0)
                    && rows.windows(2).all(|w| w[0].revision > w[1].revision)
            }
            (Self::ConnectionAudit { limit }, Response::ConnectionAudit(rows)) => {
                rows.len() <= *limit
                    && rows
                        .iter()
                        .all(|r| r.revision > 0 && r.approval_revision > 0)
                    && rows.windows(2).all(|w| w[0].revision > w[1].revision)
            }
            (
                Self::Skill {
                    expected_revision,
                    change,
                },
                Response::Skill(r),
            ) => {
                r.actor.is_none()
                    && expected_revision.checked_add(1) == Some(r.revision)
                    && matches_skill(change, r)
            }
            (
                Self::Connection {
                    expected_revision,
                    change,
                },
                Response::Connection(r),
            ) => {
                r.actor.is_none()
                    && expected_revision.checked_add(1) == Some(r.revision)
                    && r.approval_revision > 0
                    && r.agent == change.agent
                    && r.id == change.id
                    && r.enabled == change.enabled
            }
            _ => false,
        }
    }
}

fn matches_skill(change: &skills::Action, r: &skills::Receipt) -> bool {
    use skills::Action::*;
    match change {
        Install { id, version } | Uninstall { id, version } => {
            let action = if matches!(change, Install { .. }) {
                "install"
            } else {
                "uninstall"
            };
            r.action == action
                && r.id == *id
                && r.version == *version
                && r.agent.is_none()
                && r.group.is_none()
                && r.enabled.is_none()
        }
        Add {
            agent,
            id,
            version,
            group,
        }
        | Assign {
            agent,
            id,
            version,
            group,
        } => {
            let action = if matches!(change, Add { .. }) {
                "add"
            } else {
                "assign"
            };
            // Updating a disabled assignment must preserve that choice.
            r.action == action
                && r.agent == Some(*agent)
                && r.id == *id
                && r.version == *version
                && r.group.as_ref() == Some(group)
                && r.enabled.is_some()
        }
        SetEnabled { agent, id, enabled } => {
            r.action == "set_enabled"
                && r.agent == Some(*agent)
                && r.id == *id
                && r.enabled == Some(*enabled)
        }
        Remove { agent, id } => {
            r.action == "remove" && r.agent == Some(*agent) && r.id == *id && r.enabled.is_none()
        }
    }
}

impl Query {
    pub fn to_request(&self) -> Result<Request> {
        self.operation.validate(&self.request)?;
        let request = Request::LibraryOwner {
            request: self.request.clone(),
            operation: self.operation.clone(),
        };
        ensure!(
            serde_json::to_vec(&request)?.len() <= crate::REQUEST_LIMIT,
            "Library request too large."
        );
        Ok(request)
    }
}

impl Confirmation {
    pub fn verify(self, query: &Query) -> Result<Response> {
        ensure!(
            self.request == query.request && query.operation.accepts(&self.response),
            "Unexpected library reply."
        );
        Ok(self.response)
    }
}

impl Device {
    pub async fn library(&self, query: &Query) -> Result<Response> {
        let reply: Confirmation = self.request(query.to_request()?).await?;
        reply.verify(query)
    }
}

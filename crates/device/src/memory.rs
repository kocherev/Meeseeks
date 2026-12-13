//! Private owner operations. A memory change never travels as a chat message.
use crate::{Agent, Device, Request};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub scope: String,
    pub key: String,
    pub revision: i64,
    pub text: Option<String>,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    pub enabled: bool,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Legacy,
    Manual,
    Requested,
    Preference,
    Decision,
    BusinessRule,
    Commitment,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Save { text: String },
    Correct { text: String },
    Undo {},
    Share { recipient: Agent },
    Unshare { recipient: Agent },
    Forget {},
}

/// Receipts remain safe to replay after a correction or retirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub scope: String,
    pub key: String,
    pub revision: i64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub note: Note,
    pub action: String,
    pub reason: Reason,
    pub job: Option<i64>,
    pub at_ms: Option<i64>,
    pub excerpt: Option<String>,
    pub audience: Vec<Agent>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Page<T> {
    pub entries: Vec<T>,
    pub next: Option<usize>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Recipient {
    pub id: Agent,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Settings {
    pub agent: Agent,
    pub capture: Capture,
    pub recipients: Vec<Recipient>,
}

#[derive(Clone, Debug)]
pub enum Operation {
    Settings,
    Capture {
        expected_revision: i64,
        enabled: bool,
    },
    List {
        query: Option<String>,
        offset: usize,
    },
    History {
        key: String,
        offset: usize,
    },
    Change {
        key: String,
        expected_revision: i64,
        action: Action,
    },
}

#[derive(Clone, Debug)]
pub struct Query {
    pub agent: Agent,
    /// Keep the same ID across retries. A new decision needs a new ID.
    pub request: String,
    pub operation: Operation,
}

#[derive(Clone, Debug)]
pub enum Response {
    Settings(Settings),
    Capture(Capture),
    List(Page<Note>),
    History(Page<Revision>),
    Changed(Receipt),
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub agent: Agent,
    pub request: String,
    pub result: Result<Response, crate::session::OwnerError>,
}

impl Device {
    /// These requests stay out of the chat outbox and the persistent device cache.
    pub async fn memory(&self, query: &Query) -> Result<Response> {
        let agent = query.agent;
        let arguments = match &query.operation {
            Operation::Settings => json!({"action":"settings"}),
            Operation::Capture {
                expected_revision,
                enabled,
            } => {
                json!({"action":"capture","expected_revision":expected_revision,"enabled":enabled})
            }
            Operation::List { query, offset } => {
                json!({"action":"list","query":query,"offset":offset})
            }
            Operation::History { key, offset } => {
                json!({"action":"history","key":key,"offset":offset})
            }
            Operation::Change {
                key,
                expected_revision,
                action,
            } => {
                let mut args = serde_json::to_value(action)?;
                args["key"] = json!(key);
                args["expected_revision"] = json!(expected_revision);
                args
            }
        };
        let request = Request::MemoryOwner {
            agent,
            request: Some(query.request.clone()),
            arguments,
        };
        ensure!(
            serde_json::to_vec(&request)?.len() <= crate::REQUEST_LIMIT,
            "Memory request too large."
        );
        Ok(match &query.operation {
            Operation::Settings => {
                let settings: Settings = self.request(request).await?;
                ensure!(
                    settings.agent == agent && settings.capture.revision >= 0,
                    "Unexpected memory settings."
                );
                Response::Settings(settings)
            }
            Operation::Capture {
                expected_revision,
                enabled,
            } => {
                let policy: Capture = self.request(request).await?;
                ensure!(
                    policy.enabled == *enabled
                        && *expected_revision >= 0
                        && (policy.revision == *expected_revision
                            || expected_revision.checked_add(1) == Some(policy.revision)),
                    "Unexpected memory permission."
                );
                Response::Capture(policy)
            }
            Operation::List { .. } => Response::List(self.request(request).await?),
            Operation::History { key, .. } => {
                let page: Page<Revision> = self.request(request).await?;
                ensure!(
                    page.entries
                        .iter()
                        .all(|r| r.note.scope == agent.id() && r.note.key == *key),
                    "Unexpected memory revision."
                );
                Response::History(page)
            }
            Operation::Change {
                key,
                expected_revision,
                ..
            } => {
                #[derive(Deserialize)]
                struct Confirmation {
                    saved: bool,
                    receipt: Receipt,
                }
                let confirmation: Confirmation = self.request(request).await?;
                let receipt = confirmation.receipt;
                ensure!(
                    confirmation.saved
                        && receipt.scope == agent.id()
                        && receipt.key == *key
                        && expected_revision.checked_add(1) == Some(receipt.revision),
                    "Unexpected memory receipt."
                );
                Response::Changed(receipt)
            }
        })
    }
}

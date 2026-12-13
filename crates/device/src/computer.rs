//! Read-only inspection for the paired owner. Workspace contents never enter the outbox.
use crate::{Agent, Device, Request, session::OwnerError};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileInfo {
    pub name: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub revision: i64,
    pub files: Vec<FileInfo>,
    pub last: Option<Receipt>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Committed,
    Failed,
    Cancelled,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub agent: Agent,
    pub job: i64,
    pub revision: i64,
    pub phase: Phase,
    pub status: Option<u8>,
    pub at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct Query {
    pub request: String,
    pub agent: Agent,
    pub operation: Operation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    #[serde(deserialize_with = "crate::no_arguments")]
    Status,
    Audit {
        limit: usize,
    },
    Read {
        name: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Response {
    Status {
        /// The worker socket passed its installation checks. A run can still fail.
        available: bool,
        status: Status,
    },
    Audit(Vec<Receipt>),
    File {
        name: String,
        text: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub request: String,
    pub agent: Agent,
    pub response: Response,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub request: String,
    pub agent: Agent,
    pub result: Result<Response, OwnerError>,
}

// The device does not link the host worker. The Core tests compare these wire limits.
const MAX_FILE_BYTES: usize = 8192;

fn valid_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Operation {
    pub fn validate(&self, request: &str) -> Result<()> {
        ensure!(
            crate::valid_request_id(request),
            "Invalid computer request ID."
        );
        match self {
            Self::Status => (),
            Self::Audit { limit } => {
                ensure!((1..=100).contains(limit), "Request between 1 and 100 runs.")
            }
            Self::Read { name } => ensure!(valid_name(name), "Select a workspace file by name."),
        }
        Ok(())
    }
}

impl Query {
    pub fn to_request(&self) -> Result<Request> {
        self.operation.validate(&self.request)?;
        Ok(Request::ComputerOwner {
            request: self.request.clone(),
            agent: self.agent,
            operation: self.operation.clone(),
        })
    }
}

impl Receipt {
    fn valid_for(&self, agent: Agent) -> bool {
        self.agent == agent
            && self.job > 0
            && self.revision >= 0
            && match self.phase {
                Phase::Committed => self.status == Some(0) && self.revision > 0,
                Phase::Failed => self.status.is_some_and(|s| s != 0),
                Phase::Running | Phase::Cancelled | Phase::Uncertain => self.status.is_none(),
            }
    }
}

impl Status {
    fn valid_for(&self, agent: Agent) -> bool {
        self.revision >= 0
            && self
                .last
                .as_ref()
                .is_none_or(|r| r.valid_for(agent) && r.revision == self.revision)
            && self.files.len() <= 16
            && self.files.iter().enumerate().all(|(i, f)| {
                valid_name(&f.name)
                    && f.bytes <= MAX_FILE_BYTES
                    && !self.files[..i].iter().any(|old| old.name == f.name)
            })
            && self.files.iter().map(|f| f.bytes).sum::<usize>() <= 32768
    }
}

impl Confirmation {
    pub fn verify(self, query: &Query) -> Result<Response> {
        let matches = match (&query.operation, &self.response) {
            (Operation::Status, Response::Status { status, .. }) => status.valid_for(query.agent),
            (Operation::Audit { limit }, Response::Audit(rows)) => {
                rows.len() <= *limit && rows.iter().all(|r| r.valid_for(query.agent))
            }
            (
                Operation::Read { name },
                Response::File {
                    name: received,
                    text,
                },
            ) => name == received && text.len() <= MAX_FILE_BYTES && !text.contains('\0'),
            _ => false,
        };
        ensure!(
            self.request == query.request && self.agent == query.agent && matches,
            "Unexpected computer reply."
        );
        Ok(self.response)
    }
}

impl Device {
    pub async fn computer(&self, query: &Query) -> Result<Response> {
        let reply: Confirmation = self.request(query.to_request()?).await?;
        reply.verify(query)
    }
}

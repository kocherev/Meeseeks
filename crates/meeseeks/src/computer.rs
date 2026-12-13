//! A single-use computer run belongs to one running ledger job. Core supplies
//! the authenticated agent and rechecks the device and grant before committing.
mod store;
pub(crate) use store::install_runs;
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod transport;

use anyhow::{Context, Result, bail, ensure};
use meeseeks_computer::{Files, Request, Response, VERSION, valid_name};
use meeseeks_device::{AgentId, fingerprint};
use turso::{Connection, transaction::TransactionBehavior};

pub struct Workspace {
    db: Connection,
}

pub use meeseeks_device::computer::{FileInfo, Phase, Receipt, Status};

/// Availability describes the socket's configuration. The worker can still fail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Installation {
    pub available: bool,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Abort {
    Cancelled,
    Uncertain,
}

/// A one-use dispatch and its private receipt key are issued together.
/// Neither an audit record nor a replay provides another dispatch.
pub enum Prepared {
    Dispatch { ticket: Ticket, work: Dispatch },
    Replay(Receipt),
}

pub struct Ticket {
    agent: AgentId,
    job: i64,
    nonce: String,
}

pub struct Dispatch {
    nonce: String,
    request: Request,
    #[cfg(unix)]
    endpoint: Option<String>,
}

/// The reservation key stays inside Core. The worker cannot choose the
/// workspace that receives its files or supply its own reservation.
pub struct Reply {
    nonce: String,
    response: Response,
}

impl Reply {
    pub fn status(&self) -> u8 {
        self.response.status
    }

    pub fn stdout(&self) -> &str {
        &self.response.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.response.stderr
    }
}

impl Dispatch {
    /// Await outside the profile lock. Drop the future to close the socket and
    /// abort the ticket before acknowledging cancellation. Never retry a send.
    pub async fn run(self) -> Result<Reply> {
        #[cfg(unix)]
        return transport::run(self).await;
        #[cfg(not(unix))]
        {
            let _ = (self.request, self.nonce);
            bail!("The computer service requires an approved Linux host.")
        }
    }
}

impl Workspace {
    /// Core compares this revision before granting, reserving and committing a run.
    pub async fn installation(&self) -> Result<Installation> {
        #[cfg(target_os = "linux")]
        let probe = async { transport::endpoint().await.ok() };
        #[cfg(not(target_os = "linux"))]
        let probe = std::future::ready(None);
        self.observe(probe).await
    }

    /// The local owner can inspect an active agent without starting a turn.
    pub async fn status(&self, agent: AgentId) -> Result<Status> {
        self.describe(agent, None).await
    }

    /// A tool may only inspect the workspace in its own current turn.
    pub async fn status_for(&self, agent: AgentId, job: i64) -> Result<Status> {
        self.describe(agent, Some(job)).await
    }

    async fn describe(&self, agent: AgentId, job: Option<i64>) -> Result<Status> {
        let tx = self.db.unchecked_transaction().await?;
        let result = async {
            let state = store::snapshot(&tx, agent, job).await?;
            let last = store::recent(&tx, agent, job, 1).await?.pop();
            let files = state
                .files
                .into_iter()
                .map(|(name, text)| FileInfo {
                    name,
                    bytes: text.len(),
                })
                .collect();
            Ok(Status {
                revision: state.revision,
                files,
                last,
            })
        }
        .await;
        store::finish(tx, result).await
    }

    pub async fn read(&self, agent: AgentId, name: &str) -> Result<String> {
        self.file(agent, None, name).await
    }

    pub async fn read_for(&self, agent: AgentId, job: i64, name: &str) -> Result<String> {
        self.file(agent, Some(job), name).await
    }

    async fn file(&self, agent: AgentId, job: Option<i64>, name: &str) -> Result<String> {
        ensure!(valid_name(name), "Select a workspace file by name.");
        store::snapshot(&self.db, agent, job)
            .await?
            .files
            .remove(name)
            .context("Workspace file unavailable.")
    }

    pub async fn audit(&self, agent: AgentId, limit: usize) -> Result<Vec<Receipt>> {
        ensure!(
            (1..=100).contains(&limit),
            "Request between 1 and 100 runs."
        );
        store::recent(&self.db, agent, None, limit).await
    }

    /// Persist the reservation and pin the last observed endpoint. Call
    /// installation under the same profile lock before requesting a dispatch.
    pub async fn prepare(
        &mut self,
        agent: AgentId,
        job: i64,
        expected: i64,
        script: &str,
    ) -> Result<Prepared> {
        ensure!(
            script.len() <= meeseeks_computer::MAX_SCRIPT_BYTES,
            "The computer script is too large."
        );
        let mut request = Request {
            version: VERSION,
            script: script.to_owned(),
            files: Files::new(),
        };
        request.validate()?;
        let digest = fingerprint(&serde_json::to_string(&(expected, script))?);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            let state = store::snapshot(&tx, agent, Some(job)).await?;
            if let Some(saved) = store::find(&tx, agent, job).await? {
                ensure!(
                    saved.input == digest,
                    "This turn already requested a different run."
                );
                return Ok(Prepared::Replay(saved.receipt));
            }
            ensure!(
                state.revision == expected && expected < i64::MAX,
                "The workspace revision changed."
            );
            let ticket = Ticket {
                agent,
                job,
                nonce: uuid::Uuid::new_v4().to_string(),
            };
            store::reserve(&tx, &ticket, &state, &digest).await?;
            request.files = state.files;
            let work = Dispatch {
                nonce: ticket.nonce.clone(),
                request,
                #[cfg(unix)]
                endpoint: store::installation(&tx).await?.1,
            };
            Ok(Prepared::Dispatch { ticket, work })
        }
        .await;
        store::finish(tx, result).await
    }

    /// Accept only the matching dispatch's validated response after the
    /// caller rechecks the grant. Diagnostic streams are never stored here.
    pub async fn commit(&mut self, ticket: &Ticket, reply: &Reply) -> Result<Receipt> {
        ensure!(
            ticket.nonce == reply.nonce,
            "This reply belongs to a different run."
        );
        let response = &reply.response;
        if response.validate().is_err() {
            self.abort(ticket, Abort::Uncertain).await?;
            bail!("The worker returned an invalid result.");
        }
        let digest = fingerprint(&serde_json::to_string(response)?);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            let state = store::snapshot(&tx, ticket.agent, Some(ticket.job)).await?;
            let saved = store::verify(&tx, ticket).await?;
            ensure!(
                saved.receipt.revision == state.revision && saved.profile == state.profile,
                "The agent or workspace changed during this run."
            );
            if saved.output.as_deref() == Some(&digest) {
                return Ok(saved.receipt);
            }
            ensure!(
                saved.receipt.phase == Phase::Running,
                "This run is no longer current."
            );
            if response.status == 0 {
                store::replace(&tx, ticket.agent, state.revision, &response.files).await?;
            }
            store::record(&tx, ticket, response.status, &digest).await
        }
        .await;
        store::finish(tx, result).await
    }
}

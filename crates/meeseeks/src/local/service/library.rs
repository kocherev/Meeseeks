//! A reviewed catalog and per-agent approvals share the profile lock with the roster.
mod chat;
mod retention;
use super::*;
use meeseeks::{connections, skills};
use meeseeks_device::library::{Confirmation, Operation, Response};
pub(crate) use retention::check_terminal;

#[derive(Clone)]
pub(super) struct WriteReceipt {
    arguments: Value,
    reply: Value,
    revision: i64,
}

pub(super) struct Library {
    skills: skills::Library,
    feeds: connections::Connections,
    // Polling a quiet device must not open the operator directory.
    revision: i64,
    feed_revision: i64,
    configured: bool,
    pending: bool,
}

impl Library {
    pub(super) async fn open(profile: &Profile, root: Option<std::path::PathBuf>) -> Result<Self> {
        let db = &profile.db;
        let configured = root.is_some();
        let skills = skills::Library::open(db.clone()).await?;
        let feeds = match connections::Connections::open(db.clone(), root, &profile.home).await {
            Ok(client) => client,
            Err(_) => {
                eprintln!("Check the private connections directory. Feed lookups are disabled.");
                connections::Connections::open(db.clone(), None, &profile.home).await?
            }
        };
        let mut library = Self {
            skills,
            feeds,
            revision: 0,
            feed_revision: 0,
            configured,
            pending: true,
        };
        library.refresh().await?;
        Ok(library)
    }

    pub(super) fn revision(&self) -> i64 {
        self.revision
    }

    async fn refresh(&mut self) -> Result<()> {
        let feeds = self.feeds.revision().await?;
        let revision = self
            .skills
            .revision()
            .await?
            .checked_add(feeds)
            .context("Library revision limit reached.")?;
        ensure!(
            revision >= self.revision,
            "Library revision moved backwards."
        );
        self.pending |= self.revision != revision;
        self.revision = revision;
        self.feed_revision = feeds;
        Ok(())
    }

    async fn execute(
        &mut self,
        manager: Option<Agent>,
        key: &str,
        operation: &Operation,
    ) -> Result<Response> {
        let actor = manager.map_or(skills::Actor::Owner, skills::Actor::Main);
        let operator = manager.map_or(connections::Actor::Owner, connections::Actor::Main);
        Ok(match operation {
            Operation::Skills => Response::Skills {
                catalog: skills::catalog(),
                snapshot: self.skills.snapshot(actor).await?,
            },
            Operation::SkillAudit { limit } => {
                Response::SkillAudit(self.skills.audit(actor, *limit).await?)
            }
            Operation::Skill {
                expected_revision,
                change,
            } => {
                let result = self
                    .skills
                    .apply(actor, key, *expected_revision, change)
                    .await;
                if result.is_err() && self.skills.revision().await? != *expected_revision {
                    return Err(anyhow::Error::msg(gateway::ClientError::Changed));
                }
                Response::Skill(result?)
            }
            Operation::Connections => Response::Connections(self.feeds.snapshot(operator).await?),
            Operation::ConnectionAudit { limit } => {
                Response::ConnectionAudit(self.feeds.audit(operator, *limit).await?)
            }
            Operation::Connection {
                expected_revision,
                change,
            } => {
                let result = self
                    .feeds
                    .apply(operator, key, *expected_revision, change)
                    .await;
                if result.is_err() && self.feeds.revision().await? != *expected_revision {
                    return Err(anyhow::Error::msg(gateway::ClientError::Changed));
                }
                Response::Connection(result?)
            }
        })
    }
}

impl Service {
    pub(super) async fn refresh_library(&self, store: &mut Store) -> Result<()> {
        self.refresh_after_change(store, None).await
    }

    pub(super) async fn import_skill(
        &self,
        store: &mut Store,
        request: &str,
        revision: i64,
        input: &Value,
    ) -> Result<Value> {
        meeseeks_device::library::validate_change(request, revision)?;
        let package = skills::Package::deserialize(input)
            .map_err(|_| anyhow::anyhow!("Invalid reviewed skill package."))?;
        let result = store
            .library
            .skills
            .import(&format!("owner.{request}"), revision, &package)
            .await;
        self.refresh_library(store).await?;
        Ok(serde_json::to_value(result?)?)
    }

    pub(super) async fn library_owner(
        &self,
        store: &mut Store,
        request: &str,
        operation: &Operation,
    ) -> Result<Value> {
        operation.validate(request)?;
        let result = store
            .library
            .execute(None, &format!("owner.{request}"), operation)
            .await;
        // Even an unsuccessful read can detect revocation or an outage.
        self.refresh_library(store).await?;
        Ok(serde_json::to_value(Confirmation {
            request: request.to_owned(),
            response: result?,
        })?)
    }
}

//! A profile's reviewed instructions and independent, version-pinned assignments.
//! The service authenticates the caller and supplies current capabilities on every use.
//! Neither a skill nor its assignment can authorize an operation.
mod package;
mod store;

use anyhow::{Context, Result, ensure};
use meeseeks_device::{AgentId, fingerprint};
use serde::{Deserialize, Serialize};
use turso::{Connection, transaction::TransactionBehavior};

pub use package::{MAX_SKILL_BYTES, Manifest, Package, catalog};

pub struct Library {
    db: Connection,
}

/// Constructed by the service. Never accept this value from a tool call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Actor {
    Owner,
    Main(AgentId),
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

/// The short, scoped view for a context menu or the model.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Entry {
    pub id: String,
    pub version: String,
    pub group: String,
    pub description: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Skill {
    pub entry: Entry,
    pub content: String,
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

#[derive(Serialize)]
enum Change<'a> {
    Manage(&'a Action),
    Import {
        manifest: Manifest,
        // The verified digest in the manifest already binds this file to its request.
        #[serde(skip)]
        content: &'a str,
    },
}

impl Library {
    pub async fn apply(
        &mut self,
        actor: Actor,
        request: &str,
        expected: i64,
        action: &Action,
    ) -> Result<Receipt> {
        self.change(actor, request, expected, Change::Manage(action))
            .await
    }

    /// Local operator only. Stage an independently reviewed edition without
    /// changing any agent's assignment, even if an earlier version is active.
    pub async fn import(
        &mut self,
        request: &str,
        expected: i64,
        package: &Package,
    ) -> Result<Receipt> {
        let change = Change::Import {
            manifest: package.reviewed()?,
            content: &package.content,
        };
        self.change(Actor::Owner, request, expected, change).await
    }

    async fn change(
        &mut self,
        actor: Actor,
        request: &str,
        expected: i64,
        change: Change<'_>,
    ) -> Result<Receipt> {
        ensure!(
            package::label(request, 128) && expected >= 0,
            "Provide a request ID and current library revision."
        );
        let request = fingerprint(request);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            let actor = store::authorize(&tx, actor).await?;
            let digest = fingerprint(&serde_json::to_string(&(actor, expected, &change))?);
            if let Some(receipt) = store::replay(&tx, &request, &digest).await? {
                return Ok(receipt);
            }
            ensure!(
                store::revision(&tx).await? == expected,
                "The skill library changed. Check the current revision."
            );
            let revision = expected
                .checked_add(1)
                .context("Skill library revision limit reached.")?;
            let (action, manifest, assignment) = change.apply(&tx).await?;
            let receipt = Receipt {
                revision,
                actor,
                action: action.into(),
                agent: assignment.as_ref().map(|a| a.agent),
                id: manifest.id,
                version: manifest.version,
                digest: manifest.digest,
                enabled: assignment
                    .as_ref()
                    .filter(|_| action != "remove")
                    .map(|a| a.enabled),
                group: assignment.map(|a| a.group),
                at_ms: jiff::Timestamp::now().as_millisecond(),
            };
            tx.execute(
                "INSERT INTO skill_changes(revision,request,digest,receipt) VALUES(?1,?2,?3,?4)",
                (revision, request, digest, serde_json::to_string(&receipt)?),
            )
            .await?;
            Ok(receipt)
        }
        .await;
        store::finish(tx, result).await
    }
}

impl Change<'_> {
    async fn apply(self, db: &Connection) -> Result<(&'static str, Manifest, Option<Assignment>)> {
        use Action::*;
        match self {
            Self::Import { manifest, content } => {
                store::install(db, &manifest, content, false).await?;
                Ok(("import", manifest, None))
            }
            Self::Manage(Install { id, version }) => {
                let (manifest, content) = package::curated(id, version)?;
                store::install(db, &manifest, &content, false).await?;
                Ok(("install", manifest, None))
            }
            Self::Manage(
                action @ (Add {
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
                }),
            ) => {
                ensure!(
                    package::label(group, 48),
                    "Choose a group name of up to 48 bytes."
                );
                store::active(db, *agent).await?;
                let (label, manifest) = if matches!(action, Add { .. }) {
                    let (manifest, content) = package::curated(id, version)?;
                    store::install(db, &manifest, &content, true).await?;
                    ("add", manifest)
                } else {
                    ("assign", store::installed(db, id, version).await?)
                };
                let assignment = store::assign(db, *agent, &manifest, group).await?;
                Ok((label, manifest, Some(assignment)))
            }
            Self::Manage(SetEnabled { agent, id, enabled }) => {
                if *enabled {
                    store::active(db, *agent).await?;
                }
                let mut assignment = store::assigned(db, *agent, id).await?;
                ensure!(
                    assignment.enabled != *enabled,
                    "The skill is already in that state."
                );
                let manifest = store::installed(db, id, &assignment.version).await?;
                if *enabled {
                    store::verify_content(db, &manifest).await?;
                }
                db.execute(
                    "UPDATE skill_assignments SET enabled=?3 WHERE agent=?1 AND id=?2",
                    (agent.id(), id.as_str(), i64::from(*enabled)),
                )
                .await?;
                assignment.enabled = *enabled;
                Ok(("set_enabled", manifest, Some(assignment)))
            }
            Self::Manage(Remove { agent, id }) => {
                let assignment = store::assigned(db, *agent, id).await?;
                let manifest = store::installed(db, id, &assignment.version).await?;
                db.execute(
                    "DELETE FROM skill_assignments WHERE agent=?1 AND id=?2",
                    (agent.id(), id.as_str()),
                )
                .await?;
                Ok(("remove", manifest, Some(assignment)))
            }
            Self::Manage(Uninstall { id, version }) => {
                let manifest = store::installed(db, id, version).await?;
                // Retain the reviewed identity so a future import cannot silently
                // replace this version with another source or broader access.
                let changed = db
                    .execute(
                        "UPDATE skill_editions SET content=NULL WHERE id=?1 AND version=?2
                         AND NOT EXISTS (SELECT 1 FROM skill_assignments WHERE id=?1 AND version=?2)",
                        [id.as_str(), version.as_str()],
                    )
                    .await?;
                ensure!(
                    changed == 1,
                    "Remove all assignments of this version before uninstalling it."
                );
                Ok(("uninstall", manifest, None))
            }
        }
    }
}

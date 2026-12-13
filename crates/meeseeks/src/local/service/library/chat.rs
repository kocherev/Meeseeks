//! Only ordinary owner chat can load instructions or query a feed.
//! A management grant can expose assignments but never another agent's data.
use super::*;
use meeseeks::ledger::LibrarySource;
use meeseeks_device::context::{CAPABILITIES, Grant};
use serde::Serialize;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    List {
        offset: Option<usize>,
    },
    Read {
        id: String,
        version: String,
    },
    Lookup {
        id: String,
        query: String,
    },
    Catalog {
        offset: Option<usize>,
    },
    Assignments {
        agent: Agent,
        offset: Option<usize>,
    },
    Connections {
        agent: Agent,
        offset: Option<usize>,
    },
    Skill {
        expected_revision: i64,
        change: skills::Action,
    },
    Connection {
        expected_revision: i64,
        change: connections::Action,
    },
}

const PAGE_SIZE: usize = 8;
const MAX_CALLS: u8 = 12;

fn page<T>(entries: &[T], offset: Option<usize>) -> (&[T], Option<usize>) {
    let start = offset.unwrap_or(0).min(entries.len());
    let end = entries.len().min(start + PAGE_SIZE);
    (&entries[start..end], (end < entries.len()).then_some(end))
}

fn reply(data: impl Serialize) -> Result<Value> {
    Ok(json!({"ok":true,"message":serde_json::to_string(&data)?}))
}

fn rejected(message: &str) -> Value {
    json!({"ok":false,"message":message})
}

fn require_current_access(grant: Grant) -> Result<()> {
    ensure!(
        grant.version >= CAPABILITIES && grant.capability_revision.is_some(),
        "Library access changed. Send a fresh message."
    );
    Ok(())
}

impl Service {
    async fn library_turn(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
    ) -> Result<(Job, Grant)> {
        self.check_external_policy(store).await?;
        let (job, grant) = store.context_turn(thread, turn).await?;
        require_current_access(grant)?;
        Ok((job, grant))
    }

    pub(in crate::local::service) async fn library_tool(
        &self,
        thread: &str,
        turn: &str,
        arguments: &Value,
    ) -> Result<Value> {
        let Ok(call) = Call::deserialize(arguments) else {
            return Ok(rejected("Check the fields for this library action."));
        };
        let mut store = self.store.lock().await;
        let write = matches!(call, Call::Skill { .. } | Call::Connection { .. });
        let (job, grant) = if write {
            // A successful change expires its own grant. Authenticate the caller
            // before distinguishing a lost receipt from a fresh write.
            self.check_external_policy(&mut store).await?;
            store.context_turn(thread, turn).await?
        } else {
            self.library_turn(&mut store, thread, turn).await?
        };
        let active = store.library_call(job.agent)?;
        if matches!(call, Call::Read { .. } | Call::Lookup { .. }) {
            // Publish only after the grant is checked again at turn completion.
            active.withhold();
        }
        match call {
            Call::List { .. } | Call::Read { .. } | Call::Lookup { .. } => {}
            other => {
                ensure!(
                    job.agent == store.roster.main
                        && grant.roster_revision == Some(store.roster.revision),
                    "Only the current main agent can manage the library."
                );
                let device = store
                    .ledger
                    .agent_origin(job.id, meeseeks::ledger::delegation::VERSION)
                    .await?;
                store.verify_origin(device).await?;
                if write {
                    let active = store.active.get(&job.agent).context("Inactive message.")?;
                    if let Some(saved) = &active.library_receipt {
                        ensure!(
                            saved.arguments == *arguments
                                && saved.revision == store.context_settings()?.revision,
                            "Library access changed. Send a fresh message."
                        );
                        return Ok(saved.reply.clone());
                    }
                    require_current_access(grant)?;
                }
                let result = store.manage_library(&job, other).await;
                if write {
                    let saved = result.as_ref().ok().filter(|v| v["ok"] == true);
                    self.refresh_after_change(&mut store, saved.map(|_| job.id))
                        .await?;
                    if let Some(reply) = saved {
                        let receipt = WriteReceipt {
                            arguments: arguments.clone(),
                            reply: reply.clone(),
                            revision: store.context_settings()?.revision,
                        };
                        let active = store
                            .active
                            .get_mut(&job.agent)
                            .context("Inactive message.")?;
                        active.library_receipt = Some(receipt);
                    }
                } else {
                    self.library_turn(&mut store, thread, turn).await?;
                    if result.is_ok() {
                        store
                            .ledger
                            .bind_source(job.id, &LibrarySource::Management)
                            .await?;
                    }
                }
                return result;
            }
        }

        // An unavailable feed cannot grant rights to a skill. Independent skills stay usable.
        let access = if store.library.configured {
            store.library.feeds.access(job.agent).await.ok()
        } else {
            None
        };
        let capabilities = access
            .as_ref()
            .map(|a| a.capabilities())
            .unwrap_or_default();
        let result = match call {
            Call::List { offset } => {
                let entries = store.library.skills.list(job.agent, &capabilities).await?;
                let feeds = access
                    .as_ref()
                    .map(|a| a.feeds.as_slice())
                    .unwrap_or_default();
                let (skills, more_skills) = page(&entries, offset);
                let (feeds, more_feeds) = page(feeds, offset);
                reply(
                    json!({"skills":skills,"feeds":feeds,"feeds_available":access.is_some(),
                             "next":more_skills.or(more_feeds)}),
                )
            }
            Call::Read { id, version } => {
                let skill = store
                    .library
                    .skills
                    .read(job.agent, &id, &version, &capabilities)
                    .await?;
                store
                    .ledger
                    .bind_source(job.id, &LibrarySource::Skill { id, version })
                    .await?;
                reply(skill)
            }
            Call::Lookup { id, query } => {
                let access = access.context("Feed unavailable.")?;
                let pending = store
                    .library
                    .feeds
                    .prepare(job.agent, &access.generation, &id, &query)
                    .await?;
                self.library_turn(&mut store, thread, turn).await?;
                drop(store);
                let result = pending.read().await?;
                let mut store = self.store.lock().await;
                let (current, permission) = self.library_turn(&mut store, thread, turn).await?;
                ensure!(
                    current.id == job.id && permission == grant,
                    "The active request changed."
                );
                let data = store.library.feeds.finish(result).await?;
                store
                    .ledger
                    .bind_source(job.id, &LibrarySource::Feed { id })
                    .await?;
                self.library_turn(&mut store, thread, turn).await?;
                return reply(data);
            }
            _ => unreachable!(),
        };
        // Policy files are external to the profile lock. They may change during discovery.
        self.library_turn(&mut store, thread, turn).await?;
        result
    }
}

impl Store {
    pub(in crate::local::service) fn library_call(&mut self, agent: Agent) -> Result<&mut Active> {
        let active = self.active.get_mut(&agent).context("Inactive message.")?;
        ensure!(
            active.library_calls < MAX_CALLS,
            "Library call limit reached."
        );
        active.library_calls += 1;
        Ok(active)
    }

    async fn manage_library(&mut self, job: &Job, call: Call) -> Result<Value> {
        let main = Some(job.agent);
        let operation = match call {
            Call::Catalog { offset } => {
                let snapshot = self
                    .library
                    .skills
                    .snapshot(skills::Actor::Main(job.agent))
                    .await?;
                let (installed, next) = page(&snapshot.installed, offset);
                return reply(
                    json!({"revision":snapshot.revision,"catalog":skills::catalog(),"installed":installed,"next":next}),
                );
            }
            Call::Assignments { agent, offset } => {
                self.active_profile(agent)?;
                let mut snapshot = self
                    .library
                    .skills
                    .snapshot(skills::Actor::Main(job.agent))
                    .await?;
                snapshot.assignments.retain(|a| a.agent == agent);
                let (assignments, next) = page(&snapshot.assignments, offset);
                return reply(
                    json!({"revision":snapshot.revision,"assignments":assignments,"next":next}),
                );
            }
            Call::Connections { agent, offset } => {
                self.active_profile(agent)?;
                let mut snapshot = self
                    .library
                    .feeds
                    .snapshot(connections::Actor::Main(job.agent))
                    .await?;
                snapshot.approvals.retain(|a| a.agent == agent);
                let (approvals, next) = page(&snapshot.approvals, offset);
                return reply(
                    json!({"revision":snapshot.revision,"approvals":approvals,"next":next}),
                );
            }
            Call::Skill {
                expected_revision,
                change,
            } => Operation::Skill {
                expected_revision,
                change,
            },
            Call::Connection {
                expected_revision,
                change,
            } => {
                // An operator file may change between the grant check and the write.
                // Only the revision already seen by Core can authorize this switch.
                ensure!(
                    expected_revision == self.library.feed_revision,
                    "Refresh the connection list."
                );
                Operation::Connection {
                    expected_revision,
                    change,
                }
            }
            _ => unreachable!(),
        };
        if !skills::intent::allows(&job.prompt, &self.roster, &operation) {
            return Ok(rejected(
                "Ask the owner to name one exact change, skill or feed, and target agent. No change was made.",
            ));
        }
        let key = format!("chat.{}", job.id);
        operation.validate(&key)?;
        match self.library.execute(main, &key, &operation).await? {
            Response::Skill(receipt) => reply(receipt),
            Response::Connection(receipt) => reply(receipt),
            _ => unreachable!(),
        }
    }
}

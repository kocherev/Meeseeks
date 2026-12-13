//! Only ordinary owner chat can load instructions or query a feed.
//! A management grant can expose assignments but never another agent's data.
use super::*;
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

impl Service {
    async fn library_turn(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
    ) -> Result<(Job, Grant)> {
        self.refresh_library(store).await?;
        let (job, grant) = store.context_turn(thread, turn).await?;
        ensure!(
            grant.version >= CAPABILITIES && grant.capability_revision.is_some(),
            "Library access changed. Send a fresh message."
        );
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
        let (job, grant) = self.library_turn(&mut store, thread, turn).await?;
        let active = store
            .active
            .get_mut(&job.agent)
            .context("Inactive message.")?;
        ensure!(
            active.library_calls < MAX_CALLS,
            "Library call limit reached."
        );
        active.library_calls += 1;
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
                let result = store.manage_library(&job, other).await;
                self.refresh_library(&mut store).await?;
                return result;
            }
        }

        // An unavailable feed cannot grant rights to a skill. Independent skills stay usable.
        let access = store.library.feeds.access(job.agent).await.ok();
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
                reply(skill)
            }
            Call::Lookup { id, query } => {
                let access = access.context("Feed unavailable.")?;
                let pending = store
                    .library
                    .feeds
                    .prepare(job.agent, &access.generation, &id, &query)
                    .await?;
                drop(store);
                let result = pending.read().await?;
                let mut store = self.store.lock().await;
                let (current, permission) = self.library_turn(&mut store, thread, turn).await?;
                ensure!(
                    current.id == job.id && permission == grant,
                    "The active request changed."
                );
                let data = store.library.feeds.finish(result).await?;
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
            } => Operation::Connection {
                expected_revision,
                change,
            },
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

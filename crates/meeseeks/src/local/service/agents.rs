//! The roster and the ledger share the service lock. A submit cannot slip past an archive.
use super::*;
use meeseeks_device::roster::{Action, Receipt};
use std::collections::hash_map::Entry;

impl Store {
    pub(super) fn wake(&self, agent: Agent) {
        // A newly provisioned worker always checks the durable queue on its first pass.
        if let Some(wake) = self.workers.get(&agent) {
            wake.notify_one();
        }
    }

    pub(super) async fn edit(
        &mut self,
        request: &str,
        revision: i64,
        action: &Action,
    ) -> Result<Receipt> {
        let home = &self.profile.home;
        let (result, current) = self
            .profile
            .registry
            .apply_prepared(request, revision, action, |agent| {
                crate::state::workspace(home, agent).map(|_| ())
            })
            .await?;
        if current.revision > self.roster.revision {
            let old_main = self.roster.main;
            self.roster = current;
            self.wake(result.agent);
            if old_main != self.roster.main {
                self.wake(old_main);
            }
        }
        Ok(result)
    }
}

impl Service {
    pub(super) fn announce_roster(&self) {
        self.roster_changed.notify_one();
        self.reminders.notify_one();
        self.changed.send_replace(());
    }

    pub(super) async fn supervise(
        self: &Arc<Self>,
        workers: &mut JoinSet<Result<()>>,
    ) -> Result<()> {
        loop {
            let mut store = self.store.lock().await;
            if store.stopping.is_some() {
                drop(store);
                while let Some(worker) = workers.join_next().await {
                    worker??;
                }
                return Ok(());
            }
            let Store {
                workers: signals,
                roster,
                ..
            } = &mut *store;
            for agent in roster.active() {
                if let Entry::Vacant(entry) = signals.entry(agent) {
                    let wake = entry.insert(Arc::new(Notify::new())).clone();
                    let server = self.clone();
                    workers.spawn(async move {
                        let mut runtime = None;
                        let result = server.worker(agent, wake, &mut runtime).await;
                        if let Some(codex) = runtime {
                            codex.shutdown().await?;
                        }
                        result
                    });
                }
            }
            drop(store);
            tokio::select! {
                _=self.roster_changed.notified()=>{},
                Some(worker)=workers.join_next()=>worker??,
            }
        }
    }
}

impl Store {
    pub(super) async fn owner_job(&mut self, thread: &str, turn: &str, version: u8) -> Result<Job> {
        let (agent, active) = self
            .active
            .iter()
            .find(|(_, a)| a.accepts(thread, turn))
            .context("This turn is no longer active.")?;
        let origin = self.ledger.agent_origin(active.id, version).await?;
        if let Some(id) = origin {
            ensure!(
                self.devices.active(&id).await?,
                "This device is no longer paired."
            );
        }
        let job = self
            .ledger
            .get(active.id)
            .await?
            .context("Missing active job.")?;
        ensure!(
            job.agent == *agent && self.roster.profile(*agent).is_some_and(|p| !p.archived),
            "Agent unavailable."
        );
        Ok(job)
    }
}

impl Service {
    pub(super) async fn agent_tool(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
        args: &Value,
    ) -> Result<Value> {
        let job = store.owner_job(thread, turn, 1).await?;
        ensure!(
            job.agent == store.roster.main,
            "Only the current main agent can manage agents."
        );
        let mut call = args.as_object().cloned().context("Missing agent action.")?;
        let Some(verb) = args["action"].as_str() else {
            return Ok(rejected("Choose an agent action."));
        };
        match verb {
            "list" if call.len() == 1 => return confirmed(&store.roster),
            "soul" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Read {
                    id: Agent,
                    revision: Option<i64>,
                }
                call.remove("action");
                let Ok(read) = Read::deserialize(Value::Object(call)) else {
                    return Ok(rejected("Check the agent and revision."));
                };
                return match store.profile.registry.soul(read.id, read.revision).await {
                    Ok(soul) => confirmed(&soul),
                    Err(_) => Ok(rejected(
                        "I couldn't find that Soul revision. Check the agent list.",
                    )),
                };
            }
            _ => {}
        }

        let (expected, action) = if verb == "approve_soul" {
            let proposal = args["proposal"].as_i64().context("Specify a proposal.")?;
            if call.len() != 2
                || proposal >= job.id
                || !job.prompt.trim().eq_ignore_ascii_case(&approval(proposal))
            {
                return Ok(rejected(
                    "The owner must send the exact approval phrase in a separate message.",
                ));
            }
            let Ok(change) = store
                .profile
                .registry
                .proposed(proposal, job.agent, now()?)
                .await
            else {
                return Ok(rejected(
                    "The proposal is unavailable or expired. Review a fresh proposal.",
                ));
            };
            change
        } else {
            let Some(expected) = call.remove("expected_revision").and_then(|r| r.as_i64()) else {
                return Ok(rejected(
                    "List the agents first and use the current roster revision.",
                ));
            };
            let Ok(action) = Action::deserialize(Value::Object(call)) else {
                return Ok(rejected("Check the fields for this agent change."));
            };
            if matches!(action,Action::SetSoul{id,..}|Action::UndoSoul{id,..} if id==job.agent) {
                return match store
                    .profile
                    .registry
                    .propose_soul(job.id, expected, &action, now()?)
                    .await
                {
                    Ok(preview) => confirmed(
                        &json!({"saved":false,"preview":preview,"approval":approval(job.id),"expires_in_hours":24}),
                    ),
                    Err(_) => Ok(rejected(
                        "I couldn't prepare that Soul change. Check the latest version and try again.",
                    )),
                };
            }
            (expected, action)
        };
        let result = store
            .edit(&format!("chat.{}", job.id), expected, &action)
            .await;
        let receipt = match result {
            Ok(saved) => saved,
            Err(_) if store.roster.revision != expected => {
                return Ok(rejected(
                    "The roster changed. Read it again and ask before repeating a change.",
                ));
            }
            Err(_) => {
                return Ok(rejected(
                    "No new change confirmed. Check for duplicate names, busy or archived agents, the main agent, field limits or a prior change in this message.",
                ));
            }
        };
        self.announce_roster();
        confirmed(
            &json!({"saved":true,"receipt":receipt,"profile":store.roster.profile(receipt.agent),"main":store.roster.main}),
        )
    }
}

fn approval(job: i64) -> String {
    format!("Approve Soul {job}")
}

fn rejected(message: &str) -> Value {
    json!({"ok":false,"message":message})
}

fn confirmed(data: &impl serde::Serialize) -> Result<Value> {
    Ok(json!({"ok":true,"message":serde_json::to_string(data)?}))
}

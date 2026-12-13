//! The roster and the ledger share the service lock. A submit cannot slip past an archive.
mod intent;
use super::*;
use meeseeks::{roster::Starter, skills};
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
        starter: Option<Starter<'_>>,
    ) -> Result<(Receipt, Option<skills::Receipt>)> {
        let home = &self.profile.home;
        let (result, current, skill) = self
            .profile
            .registry
            .apply_with_starter(request, revision, action, starter, |agent| {
                crate::state::workspace(home, agent).map(|_| ())
            })
            .await?;
        if current.revision > self.roster.revision {
            let old_main = self.roster.main;
            self.roster = current;
            self.handoff_deadline(jiff::Timestamp::now().as_millisecond())
                .await?;
            self.wake(result.agent);
            if old_main != self.roster.main {
                self.wake(old_main);
            }
        }
        Ok((result, skill))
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

impl Service {
    async fn starter<'a>(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
        expected: i64,
        skill: &'a skills::InitialSkill,
    ) -> Result<Starter<'a>> {
        self.check_external_policy(store).await?;
        self.refresh_computer(store).await?;
        let (job, grant) = store.context_turn(thread, turn).await?;
        ensure!(
            grant.version >= meeseeks_device::context::CAPABILITIES
                && grant.roster_revision == Some(expected),
            "Send a fresh message with current roster and library access."
        );
        store.library_call(job.agent)?;
        // Success expires this turn's grant. Only the original linked receipts
        // can be returned if the reply was lost or another policy has changed.
        Ok(Starter {
            main: job.agent,
            skill,
            replay_only: grant.capability_revision.is_none() || expected != store.roster.revision,
        })
    }

    pub(super) async fn agent_tool(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
        args: &Value,
    ) -> Result<Value> {
        let job = store.active_chat(thread, turn).await?;
        let level = if args.get("initial_skill").is_some() {
            meeseeks::ledger::delegation::VERSION
        } else {
            1
        };
        store
            .verify_origin(store.ledger.agent_origin(job.id, level).await?)
            .await?;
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

        let initial = if verb == "create" {
            let Ok(skill) = call
                .remove("initial_skill")
                .map(skills::InitialSkill::deserialize)
                .transpose()
            else {
                return Ok(rejected(
                    "Use one reviewed catalog skill with its exact version and library revision.",
                ));
            };
            skill
        } else {
            None
        };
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
        if let Action::Create { name, .. } = &action
            && !skills::intent::allows_creation(&job.prompt, &store.roster, name, initial.as_ref())
        {
            return Ok(rejected(
                "Ask the owner to name the new agent and one catalog skill in a single request. Do not retry without the requested skill.",
            ));
        }
        // A stale revision can only recover the exact saved receipt. Rechecking
        // its name against the new roster would break recovery after a rename.
        if expected == store.roster.revision && verb != "approve_soul" {
            if !matches!(action, Action::Create { .. })
                && !store
                    .ledger
                    .context_origin(job.id)
                    .await
                    .is_ok_and(|(_, grant)| grant.roster_revision == Some(expected))
            {
                return Ok(rejected(
                    "The team may have changed. Review the current roster and send a fresh request from an updated device.",
                ));
            }
            if initial.is_none() && !intent::allows(&job.prompt, &store.roster, &action) {
                if matches!(action, Action::Create { .. }) {
                    return Ok(rejected(
                        "No agent created. I couldn't match the proposed name to one direct creation request. Check the name and use a standalone instruction such as 'Create Alex as a buyer.'",
                    ));
                }
                return Ok(rejected(
                    "No change saved. Ask for one direct roster change with the agent's name and the intended change.",
                ));
            }
        }
        let starter = if let Some(skill) = initial.as_ref() {
            Some(self.starter(store, thread, turn, expected, skill).await?)
        } else {
            None
        };
        let result = store
            .edit(&format!("chat.{}", job.id), expected, &action, starter)
            .await;
        let (receipt, skill) = match result {
            Ok(saved) => saved,
            Err(_) if starter.is_some() => {
                return Ok(rejected(
                    "No new agent and skill confirmed. Check the name, edition, group and both revisions. Ask before retrying.",
                ));
            }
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
        let mut saved = json!({"saved":true,"receipt":receipt,"profile":store.roster.profile(receipt.agent),"main":store.roster.main});
        if let Some(skill) = skill {
            self.refresh_after_change(store, Some(job.id)).await?;
            store
                .ledger
                .bind_source(job.id, &meeseeks::ledger::LibrarySource::Management)
                .await?;
            saved["initial_skill"] = serde_json::to_value(skill)?;
        } else {
            store
                .reconcile_library(Some((
                    job.id,
                    "The roster change was saved. I will use the updated role in the next message.",
                )))
                .await?;
        }
        self.announce_roster();
        confirmed(&saved)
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

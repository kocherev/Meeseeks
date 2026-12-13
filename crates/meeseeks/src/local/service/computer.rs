//! The model can name a file or a script. Only Core selects a workspace,
//! binds a run to a turn, and commits its complete replacement snapshot.
mod run;
use super::*;
use meeseeks::computer::{Installation, Phase, Prepared, Workspace};
use meeseeks_device::{
    computer::{Confirmation, Operation, Response},
    context::COMPUTER,
};

pub(super) struct Computer {
    workspace: Workspace,
    installation: Installation,
}

impl Computer {
    pub(super) async fn open(db: turso::Connection) -> Result<Self> {
        let mut workspace = Workspace::open(db).await?;
        workspace.recover().await?;
        let installation = workspace.installation().await?;
        Ok(Self {
            workspace,
            installation,
        })
    }

    pub(super) fn revision(&self) -> i64 {
        self.installation.revision
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    Status {},
    Read {
        name: String,
    },
    Run {
        expected_revision: i64,
        script: String,
    },
}

fn message(data: Value) -> Result<Value> {
    Ok(json!({"ok":data["ok"],"message":serde_json::to_string(&data)?}))
}

fn rejected(text: &str) -> Value {
    json!({"ok":false,"message":text})
}

impl Service {
    pub(super) async fn refresh_computer(&self, store: &mut Store) -> Result<()> {
        let computer = &mut store.computer;
        let current = computer.workspace.installation().await?;
        if current != computer.installation {
            computer.installation = current;
            self.changed.send_replace(());
        }
        Ok(())
    }

    pub(super) async fn computer_owner(
        &self,
        store: &mut Store,
        request: &str,
        agent: Agent,
        operation: &Operation,
    ) -> Result<Value> {
        operation.validate(request)?;
        ensure!(
            store.roster.profile(agent).is_some_and(|p| !p.archived),
            gateway::ClientError::Changed
        );
        let response = match operation {
            Operation::Status => {
                self.refresh_computer(store).await?;
                Response::Status {
                    available: store.computer.installation.available,
                    status: store.computer.workspace.status(agent).await?,
                }
            }
            Operation::Read { name } => Response::File {
                name: name.clone(),
                text: store.computer.workspace.read(agent, name).await?,
            },
            Operation::Audit { limit } => {
                Response::Audit(store.computer.workspace.audit(agent, *limit).await?)
            }
        };
        Ok(serde_json::to_value(Confirmation {
            request: request.to_owned(),
            agent,
            response,
        })?)
    }

    async fn computer_turn(&self, store: &mut Store, thread: &str, turn: &str) -> Result<Job> {
        self.check_external_policy(store).await?;
        self.refresh_computer(store).await?;
        let (job, grant) = store.context_turn(thread, turn).await?;
        // The combined revision also changes when the main agent or its role changes.
        ensure!(
            grant.version >= COMPUTER && grant.capability_revision.is_some(),
            "Computer access changed. Send a fresh message."
        );
        Ok(job)
    }

    pub(super) async fn computer_tool(
        &self,
        thread: &str,
        turn: &str,
        arguments: &Value,
        socket: &mut UnixStream,
    ) -> Result<Value> {
        let Ok(call) = Call::deserialize(arguments) else {
            return Ok(rejected("Check the fields for this computer action."));
        };
        let mut store = self.store.lock().await;
        let job = self.computer_turn(&mut store, thread, turn).await?;
        let active = store
            .active
            .get_mut(&job.agent)
            .context("This turn ended.")?;
        ensure!(active.computer_calls < 8, "Computer call limit reached.");
        active.computer_calls += 1;
        let agent = job.agent;
        let available = store.computer.installation.available;
        let workspace = &mut store.computer.workspace;
        match call {
            Call::Status {} => {
                let status = workspace.status_for(agent, job.id).await?;
                message(json!({"ok":true,"available":available,"status":status}))
            }
            Call::Read { name } => {
                let text = workspace.read_for(agent, job.id, &name).await?;
                message(json!({"ok":true,"name":name,"text":text}))
            }
            Call::Run {
                expected_revision,
                script,
            } => {
                if !available {
                    return Ok(rejected(
                        "This computer is unavailable. No script ran. Saved files are still readable.",
                    ));
                }
                let (ticket, work) = match workspace
                    .prepare(agent, job.id, expected_revision, &script)
                    .await?
                {
                    Prepared::Replay(receipt) => {
                        return message(
                            json!({"ok":receipt.phase==Phase::Committed,"replayed":true,"receipt":receipt}),
                        );
                    }
                    Prepared::Dispatch { ticket, work } => (ticket, work),
                };
                let changes = self.changed.subscribe();
                let active = store
                    .active
                    .get_mut(&agent)
                    .expect("turn checked under the same lock");
                let (settled, pending) = watch::channel(());
                active.computer_pending = Some(pending);
                let run = run::Run {
                    thread,
                    turn,
                    job: job.id,
                    cancel: active.cancel.clone(),
                    changes,
                    socket,
                };
                drop(store);
                let result = run.dispatch(self, ticket, work).await;
                drop(settled);
                result
            }
        }
    }
}

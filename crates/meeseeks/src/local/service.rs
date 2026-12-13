use super::*;
use crate::{
    codex::{Codex, Input, Mode},
    state::State,
    turn,
};
use meeseeks::ledger::{ChatTools, Job, Ledger, ReminderAction, ReminderPoll, ReminderReply, Task};
use meeseeks::memory::Notebook;
use meeseeks_device::{Agent, batch};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::sync::{Mutex, Notify, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
mod active;
use active::Active;
mod gateway;
mod invitations;
mod notes;
mod push;
mod scripts;
use gateway::Devices;

struct Store {
    ledger: Ledger,
    notes: Notebook,
    devices: Devices,
    push: push::Outbox,
    invitations: invitations::Invitations,
    active: HashMap<Agent, Active>,
    stopping: Option<UnixStream>,
}

impl Store {
    async fn authorize_task(&mut self, run: i64) -> Result<Option<Task>> {
        let (status, reason) = match self.ledger.task(run).await? {
            None => (
                "attention",
                "I couldn’t verify permission for this task. Check the schedule before trying again.",
            ),
            Some(Task {
                device: Some(ref device),
                ..
            }) if !self.devices.active(device).await? => (
                "failed",
                "The device that scheduled this task is no longer paired. Review the paused task on a paired device.",
            ),
            task => return Ok(task),
        };
        self.ledger.finish(run, status, reason).await?;
        self.push.wake();
        Ok(None)
    }

    async fn revoke(&self, id: &str) -> Result<Value> {
        let result = self.devices.revoke(id).await?;
        // The worker may be opening its conversation between claim and turn/start.
        for active in self
            .active
            .values()
            .filter(|a| a.task_device.as_deref() == Some(id))
        {
            active.cancel.send_replace(true);
        }
        Ok(result)
    }
}

struct Service {
    scripts: scripts::Scripts,
    hindsight: Option<hindsight::Client>,
    indexing: Mutex<()>,
    endpoint: Option<Endpoint>,
    store: Mutex<Store>,
    work: HashMap<Agent, Notify>,
    reminders: Notify,
    changed: watch::Sender<()>,
    device_waiters: tokio::sync::Semaphore,
}

fn bind(path: &Path) -> Result<UnixListener> {
    // Only the exclusive profile owner may replace a socket left by a crash.
    if let Ok(meta) = path.symlink_metadata() {
        ensure!(
            meta.file_type().is_socket() && meta.uid() == geteuid().as_raw(),
            "Refusing to replace a non-service file."
        );
        fs::remove_file(path)?;
    }
    UnixListener::bind(path)
        .context("Cannot bind local socket. Try a shorter private MEESEEKS_HOME.")
}

fn now() -> Result<i64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

pub async fn reset_devices(home: &Path) -> Result<Value> {
    let state = State::open(home).await?;
    Ledger::open(state.db.clone()).await?;
    Devices::open(state.db.clone()).await?;
    invitations::Invitations::open(state.db.clone()).await?;
    // Work in a snapshot may have finished later. Revoke first so the hold sends no alert.
    state
        .db
        .execute_batch(
            "BEGIN IMMEDIATE;
             UPDATE devices SET revoked=1;
             DELETE FROM invitations;
             UPDATE reminders SET paused=1 WHERE paused=0;
             UPDATE jobs SET status='attention',
                 output='Restored from backup. Check what already happened before retrying.'
             WHERE status IN ('queued','running');
             COMMIT;",
        )
        .await?;
    Ok(json!({"devices_reset":true}))
}

pub async fn serve(home: &Path, network: Option<(std::net::SocketAddr, String)>) -> Result<()> {
    private_home(home)?;
    let state = State::open(home).await?;
    let mut profiles = Vec::with_capacity(Agent::ALL.len());
    for agent in Agent::ALL {
        if agent != state.agent {
            profiles.push(state.specialist(home, agent).await?);
        }
    }
    let https = match network {
        Some((addr, host)) => Some(tls::Listener::listen(home, addr, host).await?),
        None => None,
    };
    let path = home.join("core.sock");
    let device_path = home.join("device.sock");
    let mut ledger = Ledger::open(state.db.clone()).await?;
    let devices = Devices::open(state.db.clone()).await?;
    let apns = meeseeks_notify::Apns::from_env()?;
    let push = push::Outbox::open(state.db.clone(), apns.is_some()).await?;
    ledger.recover().await?;
    let hindsight = std::env::var_os("MEESEEKS_HINDSIGHT_CONFIG").and_then(|path| {
        hindsight::Client::open(Path::new(&path), home)
            .map_err(|_| {
                eprintln!(
                    "Check the private Hindsight configuration. Local notes are still available."
                );
            })
            .ok()
    });
    let scripts =
        scripts::Scripts::open(std::env::var_os("MEESEEKS_SCRIPTS").map(Into::into), home)
            .unwrap_or_else(|_| {
                eprintln!("Check the private scripts directory. Scheduled scripts are disabled.");
                scripts::Scripts::default()
            });
    let service = Arc::new(Service {
        scripts,
        hindsight,
        indexing: Mutex::new(()),
        endpoint: https.as_ref().map(|listener| Endpoint {
            host: listener.host.clone(),
            port: listener.port(),
            certificate: listener.certificate().to_owned(),
        }),
        store: Mutex::new(Store {
            ledger,
            notes: Notebook::open(state.db.clone()).await?,
            devices,
            push,
            invitations: invitations::Invitations::open(state.db.clone()).await?,
            active: HashMap::new(),
            stopping: None,
        }),
        work: Agent::ALL.into_iter().map(|a| (a, Notify::new())).collect(),
        reminders: Notify::new(),
        changed: watch::channel(()).0,
        device_waiters: tokio::sync::Semaphore::new(gateway::MAX_WAITERS),
    });
    let listener = bind(&path)?;
    let device_listener = match bind(&device_path) {
        Ok(socket) => socket,
        Err(e) => {
            fs::remove_file(path)?;
            return Err(e);
        }
    };
    // A new server must not replace these sockets while the last worker shuts down.
    let profile_lock = state.profile_lock.clone();
    profiles.push(state);
    let mut workers = JoinSet::new();
    for profile in profiles {
        let server = service.clone();
        workers.spawn(async move {
            let mut runtime = None;
            let result = server.worker(profile, &mut runtime).await;
            if let Some(codex) = runtime {
                codex.shutdown().await?;
            }
            result
        });
    }
    let result = tokio::select! {
        result = service.listen(listener) => result,
        result = service.deliver_reminders() => result,
        result = push::dispatch(&service,apns) => result,
        result = gateway::serve(device_listener, https, service.clone()) => result,
        result = async {
            while let Some(worker) = workers.join_next().await {
                worker??;
            }
            Ok::<_, anyhow::Error>(())
        } => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    workers.shutdown().await;
    fs::remove_file(path)?;
    fs::remove_file(device_path)?;
    result?;
    let stopping = service.store.lock().await.stopping.take();
    if let Some(mut socket) = stopping {
        // Release the profile lock before acknowledging a clean stop.
        drop(service);
        drop(profile_lock);
        let response: Response = Ok(json!({"stopped":true}));
        timeout(IO_LIMIT, send(&mut socket, &response, RESPONSE_LIMIT)).await??;
    }
    Ok(())
}

impl Service {
    fn busy(&self, store: &Store) -> bool {
        !store.active.is_empty() || store.push.sending || self.indexing.try_lock().is_err()
    }

    async fn listen(self: &Arc<Self>, listener: UnixListener) -> Result<()> {
        // Dropping the listener also cancels clients before we release the profile.
        let mut clients = JoinSet::new();
        loop {
            let (mut socket, _) = tokio::select! {
                result = listener.accept(), if clients.len() < 64 => result?,
                _ = clients.join_next(), if !clients.is_empty() => continue,
            };
            if authenticate(&socket).is_err() {
                continue;
            }
            let server = self.clone();
            clients.spawn(async move {
                let Ok(Ok(request)) = timeout(IO_LIMIT, receive(&mut socket, REQUEST_LIMIT)).await
                else {
                    return;
                };
                let response: Response = if matches!(request, Request::Stop) {
                    let mut store = server.store.lock().await;
                    if server.busy(&store) {
                        Err("Work is active. Wait for completion before stopping.".into())
                    } else if store.stopping.is_some() {
                        Err("Service is stopping.".into())
                    } else {
                        store.stopping = Some(socket);
                        for wake in server.work.values() {
                            wake.notify_one();
                        }
                        return;
                    }
                } else {
                    server
                        .handle(request, None)
                        .await
                        .map_err(|e| e.to_string())
                };
                let _ = timeout(IO_LIMIT, send(&mut socket, &response, RESPONSE_LIMIT)).await;
            });
        }
    }

    async fn handle(&self, request: Request, device: Option<&str>) -> Result<Value> {
        // Subscribe before the first read so a completion between read and wait is visible.
        let mut changes = self.changed.subscribe();
        let deadline = tokio::time::Instant::now() + LONG_POLL;
        loop {
            let mut store = self.store.lock().await;
            ensure!(store.stopping.is_none(), "Service is stopping.");
            // A long poll must reauthorize after every wake, before reading any data.
            if let Some(id) = device {
                ensure!(
                    matches!(
                        request,
                        Request::Submit { .. }
                            | Request::Updates { .. }
                            | Request::React(_)
                            | Request::Cancel { .. }
                            | Request::Push { .. }
                            | Request::Logout
                            | Request::Job { .. }
                            | Request::Jobs { .. }
                            | Request::Events { .. }
                    ) && store.devices.active(id).await?,
                    gateway::Denied
                );
            }
            let expired = tokio::time::Instant::now() >= deadline;
            let mut progress = None;
            match &request {
                Request::Status => {
                    let (enabled, paused) = store.ledger.reminder_counts().await?;
                    return Ok(json!({
                        "pid": std::process::id(),
                        "version": env!("CARGO_PKG_VERSION"),
                        "profile_format": PROFILE_FORMAT,
                        "active": self.busy(&store),
                        "https_port": self.endpoint.as_ref().map(|endpoint|endpoint.port),
                        "notifications": store.push.status().await?,
                        "reminders": {"enabled":enabled,"paused":paused},
                        "memory": {
                            "configured": self.hindsight.is_some(),
                            "chat_queries": self.hindsight.as_ref().is_some_and(|c| c.chat_queries)
                        },
                        "device_waiters": gateway::MAX_WAITERS-self.device_waiters.available_permits()
                    }));
                }
                Request::Invite { digest } => {
                    let endpoint = self.endpoint.as_ref().context(
                        "Start the service with --https PORT before issuing an invitation.",
                    )?;
                    store.invitations.issue(digest, now()?).await?;
                    return Ok(serde_json::to_value(endpoint)?);
                }
                Request::Logout => {
                    let result = store
                        .revoke(device.context("Logout requires a paired device.")?)
                        .await?;
                    self.changed.send_replace(());
                    return Ok(result);
                }
                Request::Pair { id } => return store.devices.pair(id).await,
                Request::Devices => return store.devices.list().await,
                Request::Revoke { id } => {
                    let result = store.revoke(id).await?;
                    self.changed.send_replace(());
                    return Ok(result);
                }
                Request::Push { token } => {
                    return store
                        .push
                        .register(
                            device.context("Push requires a paired device.")?,
                            token.as_deref(),
                        )
                        .await;
                }
                Request::Cancel { id } => {
                    if let Some(active) = store.active.values().find(|a| a.id == *id) {
                        active.cancel.send_replace(true);
                    } else if store.ledger.cancel_queued(*id).await? {
                        self.reminders.notify_one();
                        self.changed.send_replace(());
                    } else {
                        let job = store.ledger.get(*id).await?.context("Unknown job.")?;
                        return Ok(summary(job));
                    }
                    return Ok(json!({"id":id,"stopping":true}));
                }
                Request::React(edit) => {
                    if store.ledger.react(edit).await? {
                        self.changed.send_replace(());
                    }
                    return Ok(serde_json::to_value(edit)?);
                }
                Request::Updates {
                    after,
                    follow,
                    seen,
                    stream,
                    reactions_after,
                    activity,
                } => {
                    let mut page = store.ledger.changes(*after).await?;
                    page.agents = Agent::ALL.to_vec();
                    let current: Vec<_> = Agent::ALL
                        .into_iter()
                        .filter_map(|agent| {
                            let task = store.active.get(&agent)?;
                            Some((agent, *task.activity.borrow()))
                        })
                        .collect();
                    let activity_changed = activity.as_ref().is_some_and(|seen| *seen != current);
                    page.activity = Some(current);
                    page.commands = meeseeks_device::Commands::ALL;
                    // Leave the full reply budget available to existing timelines.
                    let reactions = match reactions_after {
                        Some(cursor) if page.changes.is_empty() => {
                            store.ledger.reactions(*cursor).await?
                        }
                        _ => Vec::new(),
                    };
                    let reacted = !reactions.is_empty();
                    page.more |= reactions.len() == PAGE as usize;
                    page.reactions = Some(reactions);
                    if *stream
                        && !page.more
                        && let Some(active) = store.active.get(&Agent::Chad)
                    {
                        let (fragment, subscription) = active.follow(*seen);
                        page.live = fragment;
                        progress = Some(subscription);
                    }
                    if !follow
                        || expired
                        || !page.changes.is_empty()
                        || activity_changed
                        || page.live.is_some()
                        || reacted
                    {
                        return Ok(serde_json::to_value(page)?);
                    }
                }
                Request::Stop => unreachable!("stop transfers the client socket to serve"),
                Request::Submit {
                    agent,
                    request,
                    prompt,
                    image,
                    archive_review,
                    recall,
                    reminder,
                    reminder_tools,
                    task_tools,
                    script_tools,
                } => {
                    use meeseeks_device::recall::{question, valid_question};
                    ensure!(
                        recall.is_none() || question(prompt).is_some(),
                        "Expected a note search."
                    );
                    ensure!(
                        reminder.is_none() || meeseeks_device::reminder::body(prompt).is_some(),
                        "Expected a reminder."
                    );
                    ensure!(
                        !*archive_review || batch::retired(prompt),
                        "Expected a lead batch."
                    );
                    ensure!(
                        request.len() <= 128
                            && request
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                        "Use a request ID with up to 128 letters, digits, dots, underscores or hyphens."
                    );
                    ensure!(prompt.len() < REQUEST_LIMIT, "Message too large.");
                    ensure!(
                        (!task_tools || *reminder_tools) && (!script_tools || *task_tools),
                        "Tasks require an updated chat."
                    );
                    let job = if *reminder_tools {
                        ensure!(image.is_none(), "Reminder tools require plain text.");
                        let tools = if *script_tools {
                            ChatTools::Scripts
                        } else if *task_tools {
                            ChatTools::Tasks
                        } else {
                            ChatTools::Reminders
                        };
                        store
                            .ledger
                            .accept_chat(*agent, request, prompt, device, tools)
                            .await?
                    } else if *reminder == Some(true) {
                        let job = store
                            .ledger
                            .accept_reminder(
                                *agent,
                                request,
                                prompt,
                                image.as_deref(),
                                jiff::Timestamp::now().as_millisecond(),
                            )
                            .await?;
                        self.reminders.notify_one();
                        job
                    } else if *recall == Some(true)
                        && image.is_none()
                        && question(prompt).is_some_and(valid_question)
                        && let Some(client) = self.hindsight.as_ref().filter(|c| c.chat_queries)
                    {
                        store
                            .ledger
                            .accept_lookup(*agent, request, prompt, &client.destination)
                            .await?
                    } else {
                        store
                            .ledger
                            .accept_for(*agent, request, prompt, image.as_deref())
                            .await?
                    };
                    if job.status == "queued" {
                        self.work[agent].notify_one();
                    }
                    if reminder.is_some() || matches!(job.status.as_str(), "queued" | "failed") {
                        self.changed.send_replace(());
                    }
                    return Ok(summary(job));
                }
                Request::ReminderTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    let (agent, id) = store
                        .active
                        .iter()
                        .find(|(_, a)| a.accepts(thread, turn))
                        .map(|(&agent, a)| (agent, a.id))
                        .context("This turn cannot use reminders.")?;
                    let (origin, access) = store.ledger.reminder_origin(id).await?;
                    let Ok(action) = ReminderAction::deserialize(arguments) else {
                        return Ok(
                            json!({"ok":false,"message":"Check the fields for this schedule."}),
                        );
                    };
                    let scripts = if access == ChatTools::Scripts
                        && self.scripts.configured()
                        && matches!(
                            action,
                            ReminderAction::Script { .. }
                                | ReminderAction::List {}
                                | ReminderAction::Resume { .. }
                        ) {
                        drop(store);
                        let approved = self.scripts.approvals(agent).await;
                        store = self.store.lock().await;
                        ensure!(
                            store.stopping.is_none()
                                && store
                                    .active
                                    .get(&agent)
                                    .is_some_and(|a| a.id == id && a.accepts(thread, turn)),
                            "This turn has ended."
                        );
                        approved
                    } else {
                        Default::default()
                    };
                    if let Some(origin) = origin {
                        ensure!(
                            store.devices.active(&origin).await?,
                            "This device is no longer paired."
                        );
                    }
                    let now = jiff::Timestamp::now();
                    let result = store
                        .ledger
                        .apply_with_scripts(id, &action, now.as_millisecond(), &scripts)
                        .await?;
                    if !matches!(action, ReminderAction::List {})
                        && matches!(result, ReminderReply::Confirm(_))
                    {
                        self.reminders.notify_one();
                    }
                    return Ok(tools::result(&action, result, now));
                }
                Request::Report { id } => return store.ledger.report(*id).await,
                Request::MemorySet {
                    scope,
                    key,
                    version,
                    text,
                } => {
                    let note = store.notes.set(scope, key, *version, Some(text)).await?;
                    return Ok(json!({"scope":scope, "key":key, "revision":note.revision}));
                }
                Request::MemoryRetire {
                    scope,
                    key,
                    version,
                } => {
                    let note = store.notes.set(scope, key, *version, None).await?;
                    return Ok(
                        json!({"scope":scope, "key":key, "revision":note.revision, "retired":true}),
                    );
                }
                Request::MemoryIndex {
                    scope,
                    key,
                    version,
                } => {
                    drop(store);
                    return self.index_note(scope, key, *version).await;
                }
                Request::MemorySearch { agent, question } => {
                    drop(store);
                    let lookup = self.lookup(*agent, question, None).await?;
                    let notes = self
                        .store
                        .lock()
                        .await
                        .notes
                        .search(*agent, question, &lookup.hits)
                        .await?;
                    return Ok(json!({"notes": notes, "source":lookup.source}));
                }
                Request::MemoryList { scope } => {
                    return Ok(serde_json::to_value(store.notes.list(scope).await?)?);
                }
                Request::MemoryRecall { agent, question } => {
                    return Ok(serde_json::to_value(
                        store.notes.recall(*agent, question).await?,
                    )?);
                }
                Request::Job { id, wait, agent } => {
                    let job = store.ledger.get(*id).await?.context("No such job.")?;
                    ensure!(
                        agent.is_none_or(|a| a == job.agent),
                        "This job belongs to another agent."
                    );
                    if !wait || expired || !matches!(job.status.as_str(), "queued" | "running") {
                        return Ok(serde_json::to_value(job)?);
                    }
                }
                Request::Jobs { agent } => {
                    let jobs = store.ledger.recent_for(*agent, 20).await?;
                    return Ok(Value::Array(jobs.into_iter().map(summary).collect()));
                }
                Request::Events { after, follow } => {
                    let events = store.ledger.events(*after, PAGE).await?;
                    if !follow || expired || !events.is_empty() {
                        return Ok(serde_json::to_value(events)?);
                    }
                }
            }
            let _permit = device
                .map(|_| self.device_waiters.try_acquire())
                .transpose()?;
            drop(store);
            // Only explicit stream readers should wake and query the ledger on each token.
            let wait = tokio::time::timeout_at(deadline, changes.changed());
            if let Some(mut progress) = progress {
                tokio::select! {
                    _ = wait => (),
                    _ = progress.changed() => (),
                }
            } else {
                let _ = wait.await;
            }
        }
    }

    async fn deliver_reminders(&self) -> Result<()> {
        loop {
            let mut store = self.store.lock().await;
            if store.stopping.is_some() {
                drop(store);
                // Let the workers finish and acknowledge the stop.
                return std::future::pending().await;
            }
            let time = jiff::Timestamp::now().as_millisecond();
            let due = match store.ledger.poll_reminders(time).await? {
                ReminderPoll::Queued(agent) => {
                    self.work[&agent].notify_one();
                    self.changed.send_replace(());
                    continue;
                }
                ReminderPoll::Delivered => {
                    store.push.wake();
                    self.changed.send_replace(());
                    continue;
                }
                ReminderPoll::WaitUntil(due) => due,
            };
            drop(store);
            if let Some(due) = due {
                // A wall clock correction must not stretch a long monotonic sleep.
                let wait = Duration::from_millis((due - time).min(60_000) as u64);
                let _ = timeout(wait, self.reminders.notified()).await;
            } else {
                self.reminders.notified().await;
            }
        }
    }

    async fn worker(&self, mut state: State, runtime: &mut Option<Codex>) -> Result<()> {
        let agent = state.agent;
        loop {
            let mut store = self.store.lock().await;
            if store.stopping.is_some() {
                return Ok(());
            }
            let Some(job) = store.ledger.claim_for(agent).await? else {
                drop(store);
                self.work[&agent].notified().await;
                continue;
            };
            let task = if job.request.starts_with(meeseeks_device::reminder::TASK) {
                let Some(task) = store.authorize_task(job.id).await? else {
                    self.reminders.notify_one();
                    self.changed.send_replace(());
                    continue;
                };
                Some(task)
            } else {
                None
            };
            let (mut active, cancel) = Active::start(job.id);
            active.task_device = task.as_ref().and_then(|task| task.device.clone());
            if task.is_some() || meeseeks_device::recall::question(&job.prompt).is_some() {
                active.withhold();
            }
            let image = if job.has_image {
                store.ledger.image(job.id).await?
            } else {
                None
            };
            store.active.insert(agent, active.clone());
            drop(store);
            self.changed.send_replace(());
            let mut selected = None;
            let (mut status, mut output) = if let Some(script) =
                task.as_ref().and_then(|t| t.script.as_ref())
            {
                self.scripts
                    .run(agent, &script.name, &script.digest, cancel)
                    .await
            } else {
                match self.prepare_chat(&job).await? {
                    notes::Prepared::Missing(detail) => {
                        if *cancel.borrow() {
                            ("failed", "Stopped by you.".to_owned())
                        } else {
                            ("failed", detail.to_owned())
                        }
                    }
                    notes::Prepared::Selection(selection) => {
                        let (text, schema) = selection.input();
                        selected = Some(selection);
                        let input = Input {
                            text: &text,
                            image: None,
                            schema: Some(&schema),
                        };
                        self.execute(&mut state, runtime, input, active, cancel)
                            .await
                    }
                    notes::Prepared::Prompt(mut question) => {
                        if let Some(condition) = task.as_ref().and_then(|t| t.only_if.as_ref()) {
                            question.to_mut().push_str(&format!(
                            "\nOnly notify if {condition}\nIf the condition is false, reply with exactly NO_UPDATE. If you cannot check, explain why."
                        ));
                        }
                        let input = Input {
                            text: &question,
                            image: image.as_deref(),
                            schema: None,
                        };
                        let turn = self.execute(&mut state, runtime, input, active, cancel);
                        if task.is_none() {
                            turn.await
                        } else if let Ok(result) = timeout(Duration::from_secs(300), turn).await {
                            result
                        } else {
                            if let Some(stalled) = runtime.take() {
                                let _ = stalled.shutdown().await;
                            }
                            ("attention","The task took over five minutes. Check the result before trying again.".into())
                        }
                    }
                }
            };
            let mut store = self.store.lock().await;
            if status == "complete"
                && let Some(selection) = selected
            {
                if let Some(reply) = selection.answer(&store.notes, &output).await? {
                    output = reply;
                } else {
                    status = "failed";
                    output = meeseeks_device::recall::EMPTY.to_owned();
                }
            }
            if let Some(task) = task {
                store
                    .ledger
                    .finish_task(job.id, &task, status, output)
                    .await?;
                self.reminders.notify_one();
            } else {
                store.ledger.finish(job.id, status, &output).await?;
            }
            if status == "failed" && store.active.get(&agent).is_some_and(|a| *a.cancel.borrow()) {
                store.push.suppress(job.id).await?;
            } else {
                store.push.wake();
            }
            store.active.remove(&agent);
            self.changed.send_replace(());
        }
    }

    async fn execute(
        &self,
        state: &mut State,
        runtime: &mut Option<Codex>,
        input: Input<'_>,
        output: Active,
        cancel: watch::Receiver<bool>,
    ) -> (&'static str, String) {
        // Structured checks must neither use nor update the agent’s ongoing conversation.
        let ephemeral = input.schema.is_some();
        let mut temporary = None;
        let runtime = if ephemeral { &mut temporary } else { runtime };
        let opened = async {
            if runtime.is_some() {
                return state
                    .thread_id
                    .clone()
                    .context("Missing Codex conversation.");
            }
            let codex = runtime.insert(Codex::launch(state)?);
            let id = codex
                .open(
                    state,
                    if ephemeral {
                        Mode::Selection
                    } else {
                        Mode::Chat
                    },
                )
                .await?;
            if !ephemeral && state.needs_policy(Mode::Chat.policy()) {
                // State and Ledger share the same Turso connection.
                let _guard = self.store.lock().await;
                state.remember(&id, Mode::Chat.policy()).await?;
            }
            Ok(id)
        }
        .await;
        let result = match opened {
            Ok(thread) => {
                let codex = runtime.as_mut().expect("opened a Codex process");
                let active = output.clone();
                turn::reply(
                    codex,
                    &thread,
                    input,
                    output,
                    Some(cancel),
                    |event| match event {
                        turn::Progress::Accepted(id) => {
                            if !ephemeral {
                                active.bind(&thread, id);
                            }
                        }
                        turn::Progress::Activity(next) => {
                            if active.activity.send_replace(next) != next {
                                self.changed.send_replace(());
                            }
                        }
                    },
                )
                .await
            }
            Err(err) => {
                if let Some(codex) = runtime.take() {
                    let _ = codex.shutdown().await;
                }
                return ("failed", format!("Could not open Codex. {err}"));
            }
        };
        if (ephemeral || !matches!(result, Ok(turn::Outcome::Done(_))))
            && let Some(codex) = runtime.take()
        {
            let _ = codex.shutdown().await;
        }
        match result {
            Ok(turn::Outcome::Done(mut answer)) => {
                // Keep the line ending expected by the terminal and exported history.
                answer.push('\n');
                ("complete", answer)
            }
            Ok(turn::Outcome::Interrupted) => ("failed", "Stopped by you.".into()),
            Ok(turn::Outcome::Stalled) => (
                "failed",
                "Codex stopped the turn. No automatic retry.".into(),
            ),
            Err(err) => (
                "attention",
                format!("Check the conversation before retrying. {err}"),
            ),
        }
    }
}

fn summary(job: Job) -> Value {
    json!({"id":job.id,"request":job.request,"status":job.status,"agent":job.agent})
}

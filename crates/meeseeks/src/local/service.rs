use super::*;
use crate::{
    codex::{Codex, Input, Mode},
    state::{Profile, State},
    turn,
};
use meeseeks::ledger::{
    ChatAccess, ChatTools, Job, Ledger, ReminderAction, ReminderPoll, ReminderReply, Task,
};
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
mod context;
use active::Active;
mod agents;
mod computer;
mod delegation;
mod gateway;
mod invitations;
mod library;
pub(crate) use library::check_terminal;
mod notes;
mod push;
mod scripts;
#[cfg(test)]
mod tests;
use gateway::Devices;

struct Store {
    profile: Profile,
    roster: meeseeks_device::roster::Roster,
    workers: HashMap<Agent, Arc<Notify>>,
    ledger: Ledger,
    notes: Notebook,
    library: library::Library,
    computer: computer::Computer,
    policies: HashMap<Agent, meeseeks::memory::Capture>,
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

    async fn revoke(&mut self, id: &str) -> Result<Value> {
        let result = self.devices.revoke(id).await?;
        // The worker may be opening its conversation between claim and turn/start.
        for active in self
            .active
            .values()
            .filter(|a| a.task_device.as_deref() == Some(id))
        {
            active.cancel.send_replace(true);
        }
        self.handoff_deadline(jiff::Timestamp::now().as_millisecond())
            .await?;
        Ok(result)
    }
}

struct Service {
    scripts: scripts::Scripts,
    hindsight: Option<hindsight::Client>,
    indexing: Mutex<()>,
    endpoint: Option<Endpoint>,
    store: Mutex<Store>,
    roster_changed: Notify,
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
    let state = Profile::open(home).await?;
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
    let state = Profile::open(home).await?;
    let roster = state.registry.snapshot().await?;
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
    let computer = computer::Computer::open(state.db.clone()).await?;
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
    let notes = Notebook::open(state.db.clone()).await?;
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
            computer,
            policies: notes.policies().await?,
            library: library::Library::open(
                &state,
                std::env::var_os("MEESEEKS_CONNECTIONS").map(Into::into),
            )
            .await?,
            notes,
            devices,
            push,
            invitations: invitations::Invitations::open(state.db.clone()).await?,
            active: HashMap::new(),
            stopping: None,
            workers: HashMap::new(),
            profile: state,
            roster,
        }),
        roster_changed: Notify::new(),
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
    let mut workers = JoinSet::new();
    let result = tokio::select! {
        result = service.listen(listener) => result,
        result = service.deliver_reminders() => result,
        result = push::dispatch(&service,apns) => result,
        result = gateway::serve(device_listener, https, service.clone()) => result,
        result = service.supervise(&mut workers) => result,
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
                        server.roster_changed.notify_one();
                        for wake in store.workers.values() {
                            wake.notify_one();
                        }
                        return;
                    }
                } else if let Request::ComputerTool {
                    thread,
                    turn,
                    arguments,
                } = request
                {
                    server
                        .computer_tool(&thread, &turn, &arguments, &mut socket)
                        .await
                        .map_err(|e| e.to_string())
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

    async fn handle(
        &self,
        request: Request,
        caller: Option<gateway::DeviceCall<'_>>,
    ) -> Result<Value> {
        let device = caller.map(|c| c.id);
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
                            | Request::Roster
                            | Request::RosterEdit { .. }
                            | Request::AgentSoul { .. }
                            | Request::MemoryOwner { .. }
                            | Request::LibraryOwner { .. }
                            | Request::ComputerOwner { .. }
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
                if matches!(
                    request,
                    Request::MemoryOwner { .. }
                        | Request::LibraryOwner { .. }
                        | Request::ComputerOwner { .. }
                        | Request::Submit {
                            context: Some(_),
                            ..
                        }
                ) {
                    ensure!(
                        caller.is_some_and(|c| c.roster && c.context),
                        gateway::ClientError::Upgrade
                    );
                }
                if caller.is_some_and(|c| !c.roster)
                    && !matches!(request, Request::Logout | Request::Push { .. })
                {
                    ensure!(
                        store.roster.revision == 1
                            && !matches!(
                                request,
                                Request::Roster
                                    | Request::RosterEdit { .. }
                                    | Request::AgentSoul { .. }
                                    | Request::Submit {
                                        agent_tools: 1..,
                                        ..
                                    }
                            ),
                        gateway::ClientError::Upgrade
                    );
                }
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
                Request::Roster => return Ok(serde_json::to_value(&store.roster)?),
                Request::LibraryOwner { request, operation } => {
                    return self.library_owner(&mut store, request, operation).await;
                }
                Request::ImportSkill {
                    request,
                    expected_revision,
                    package,
                } => {
                    return self
                        .import_skill(&mut store, request, *expected_revision, package)
                        .await;
                }
                Request::ComputerOwner {
                    request,
                    agent,
                    operation,
                } => {
                    return self
                        .computer_owner(&mut store, request, *agent, operation)
                        .await;
                }
                Request::ComputerTool { .. } => anyhow::bail!(gateway::Denied),
                Request::AgentSoul { agent, revision } => {
                    return Ok(serde_json::to_value(
                        store.profile.registry.soul(*agent, *revision).await?,
                    )?);
                }
                Request::RosterEdit {
                    request,
                    expected_revision,
                    action,
                } => {
                    ensure!(
                        request.len() <= 110
                            && !request.is_empty()
                            && request
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                        "Invalid roster request ID."
                    );
                    let (receipt, _) = store
                        .edit(
                            &format!("owner.{request}"),
                            *expected_revision,
                            action,
                            None,
                        )
                        .await
                        .map_err(|err| {
                            if *expected_revision != store.roster.revision {
                                anyhow::Error::msg(gateway::ClientError::Changed)
                            } else {
                                err
                            }
                        })?;
                    store.reconcile_library(None).await?;
                    self.announce_roster();
                    return Ok(serde_json::to_value(receipt)?);
                }
                Request::MemoryOwner {
                    agent,
                    request,
                    arguments,
                } => {
                    return self
                        .memory_owner(&mut store, *agent, request.as_deref(), arguments)
                        .await;
                }
                Request::LibraryTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    drop(store);
                    return self.library_tool(thread, turn, arguments).await;
                }
                Request::HistoryTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    drop(store);
                    return self.history_tool(thread, turn, arguments).await;
                }
                Request::DelegationTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    return self
                        .delegation_tool(&mut store, thread, turn, arguments)
                        .await;
                }
                Request::MemoryTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    return self.memory_tool(&mut store, thread, turn, arguments).await;
                }
                Request::AgentTool {
                    thread,
                    turn,
                    arguments,
                } => {
                    return self.agent_tool(&mut store, thread, turn, arguments).await;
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
                    if let Some(link) = store.ledger.delegation(*id).await?
                        && !link.closed
                        && store.stop_handoff(&link, "Stopped by you.").await?
                    {
                        store.push.suppress(link.current()).await?;
                        self.reminders.notify_one();
                        self.changed.send_replace(());
                    } else if let Some(active) = store.active.values().find(|a| a.id == *id) {
                        active.cancel.send_replace(true);
                        self.changed.send_replace(());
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
                    roster_revision,
                    context_revision,
                } => {
                    let mut page = store.ledger.changes(*after).await?;
                    for change in &mut page.changes {
                        delegation::present(&mut change.job);
                    }
                    page.agents = store.roster.active().collect();
                    let roster_changed =
                        roster_revision.is_some_and(|rev| rev != store.roster.revision);
                    if caller.is_none_or(|c| c.roster) {
                        page.roster = Some(store.roster.clone());
                    }
                    let mut context_changed = false;
                    if caller.is_none_or(|c| c.roster && c.context) {
                        self.refresh_computer(&mut store).await?;
                        let settings = store.context_settings()?;
                        context_changed =
                            context_revision.map_or(caller.is_some(), |r| r != settings.revision);
                        page.context = Some(settings);
                    }
                    let current: Vec<_> = store
                        .roster
                        .active()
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
                        || roster_changed
                        || context_changed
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
                    agent_tools,
                    context,
                } => {
                    ensure!(
                        store
                            .roster
                            .profile(*agent)
                            .is_some_and(|info| !info.archived),
                        gateway::ClientError::Changed
                    );
                    ensure!(
                        *agent_tools <= meeseeks::ledger::delegation::VERSION
                            && ((*agent_tools == 0 && context.is_none()) || *reminder_tools),
                        "Unsupported chat capabilities."
                    );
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
                        if context.is_some_and(|grant| grant.capability_revision.is_some()) {
                            self.refresh_computer(&mut store).await?;
                        }
                        let access = store.chat_access(*agent, tools, *agent_tools, *context)?;
                        store
                            .ledger
                            .accept_with_access(*agent, request, prompt, device, &access)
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
                        store.wake(*agent);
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
                    store.memory_scope(scope)?;
                    let note = store.notes.set(scope, key, *version, Some(text)).await?;
                    store.protect_context(None).await?;
                    return Ok(json!({"scope":scope, "key":key, "revision":note.revision}));
                }
                Request::MemoryRetire {
                    scope,
                    key,
                    version,
                } => {
                    store.memory_scope(scope)?;
                    let note = store.notes.set(scope, key, *version, None).await?;
                    store.protect_context(None).await?;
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
                    store.active_profile(*agent)?;
                    drop(store);
                    let lookup = self.lookup(*agent, question, None).await?;
                    let store = self.store.lock().await;
                    store.active_profile(*agent)?;
                    let notes = store.notes.search(*agent, question, &lookup.hits).await?;
                    return Ok(json!({"notes": notes, "source":lookup.source}));
                }
                Request::MemoryList { scope } => {
                    store.memory_scope(scope)?;
                    return Ok(serde_json::to_value(store.notes.list(scope).await?)?);
                }
                Request::MemoryRecall { agent, question } => {
                    store.active_profile(*agent)?;
                    return Ok(serde_json::to_value(
                        store.notes.recall(*agent, question).await?,
                    )?);
                }
                Request::Job { id, wait, agent } => {
                    let mut job = store.ledger.get(*id).await?.context("No such job.")?;
                    ensure!(
                        agent.is_none_or(|a| a == job.agent),
                        "This job belongs to another agent."
                    );
                    if !wait || expired || !matches!(job.status.as_str(), "queued" | "running") {
                        delegation::present(&mut job);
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
            let (deadline, changed) = store.handoff_deadline(time).await?;
            if changed {
                self.changed.send_replace(());
            }
            let due = match store.ledger.poll_reminders(time).await? {
                ReminderPoll::Queued(agent) => {
                    store.wake(agent);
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
            if let Some(due) = due.into_iter().chain(deadline).min() {
                // A wall clock correction must not stretch a long monotonic sleep.
                let wait = Duration::from_millis((due - time).min(60_000) as u64);
                let _ = timeout(wait, self.reminders.notified()).await;
            } else {
                self.reminders.notified().await;
            }
        }
    }

    async fn worker(
        &self,
        agent: Agent,
        wake: Arc<Notify>,
        runtime: &mut Option<Codex>,
    ) -> Result<()> {
        let mut loaded: Option<State> = None;
        loop {
            let mut store = self.store.lock().await;
            if store.stopping.is_some() {
                return Ok(());
            }
            self.check_external_policy(&mut store).await?;
            let identity = store.roster.profile(agent).context("Missing agent.")?;
            let main = store.roster.main == agent;
            let automatic_memory = store.policies.get(&agent).is_some_and(|p| p.enabled);
            let context_revision = store.ledger.context_revision(agent).await?;
            if loaded.as_ref().is_some_and(|s| {
                s.identity != *identity
                    || s.main != main
                    || s.automatic_memory != automatic_memory
                    || s.context_revision != context_revision
            }) {
                drop(store);
                loaded = None;
                if let Some(previous) = runtime.take() {
                    previous.shutdown().await?;
                }
                continue;
            }
            if identity.archived {
                drop(store);
                wake.notified().await;
                continue;
            }
            if loaded.is_none() {
                let mut state = store.profile.state(identity, main).await?;
                state.automatic_memory = automatic_memory;
                loaded = Some(state);
            }
            let state = loaded.as_mut().expect("agent state loaded");
            let Some(job) = store.ledger.claim_for(agent).await? else {
                drop(store);
                // A dormant specialist does not need a permanent App Server process.
                if runtime.is_some() {
                    if timeout(Duration::from_secs(300), wake.notified())
                        .await
                        .is_err()
                        && let Some(idle) = runtime.take()
                    {
                        idle.shutdown().await?;
                    }
                } else {
                    wake.notified().await;
                }
                continue;
            };
            let handoff = if job
                .request
                .starts_with(meeseeks::ledger::delegation::PREFIX)
            {
                let Some(link) = store.claim_handoff(&job).await? else {
                    self.changed.send_replace(());
                    continue;
                };
                Some(link)
            } else {
                None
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
            let (mut active, cancel) = Active::start(job.id, context_revision);
            active.task_device = task.as_ref().and_then(|task| task.device.clone());
            if handoff.is_some()
                || task.is_some()
                || meeseeks_device::recall::question(&job.prompt).is_some()
            {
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
            if let Some(link) = handoff {
                // Neither private memories nor a saved Codex thread may enter this turn.
                let input = Input {
                    text: &job.prompt,
                    image: None,
                    schema: None,
                };
                let (status, output) = self
                    .execute(state, runtime, Mode::Delegation, input, active, cancel)
                    .await;
                let mut store = self.store.lock().await;
                store.handoff_finished(&job, &link, status, &output).await?;
                store.active.remove(&agent);
                store.push.wake();
                self.changed.send_replace(());
                continue;
            }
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
                        self.execute(state, runtime, Mode::Selection, input, active, cancel)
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
                        let turn =
                            self.execute(state, runtime, Mode::chat(state), input, active, cancel);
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
            // A closed turn must settle its one reservation before the ledger closes the job.
            if let Some(mut pending) = store
                .active
                .get_mut(&agent)
                .and_then(|a| a.computer_pending.take())
            {
                drop(store);
                let _ = pending.changed().await;
                store = self.store.lock().await;
            }
            self.check_external_policy(&mut store).await?;
            if store.ledger.context_revision(agent).await? != state.context_revision {
                // A completed provider turn can race a withdrawal. Never publish its stale text.
                if let Some(message) = store.active.get(&agent).and_then(|a| a.withdrawal) {
                    status = "complete";
                    output = message.into();
                } else {
                    status = "failed";
                    output = "Access changed during this request. Ask again to use the current information.".into();
                }
            } else if status == "complete"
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
                if store.active.get(&agent).is_some_and(|a| a.delegating) {
                    store.owner_finished(job.id, status).await?;
                }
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
        mode: Mode,
        input: Input<'_>,
        output: Active,
        mut cancel: watch::Receiver<bool>,
    ) -> (&'static str, String) {
        let ephemeral = mode.ephemeral();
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
            // If a handoff expires during startup, close the temporary process
            // immediately. There is no accepted turn to interrupt yet.
            let id = tokio::select! {
                biased;
                _ = cancel.wait_for(|stopped| *stopped), if ephemeral => {
                    anyhow::bail!("The isolated turn was stopped.");
                }
                opened = codex.open(state, mode) => opened?,
            };
            if let Some(policy) = (!ephemeral).then(|| mode.policy(state))
                && state.needs_policy(&policy)
            {
                // State and Ledger share the same Turso connection.
                let _guard = self.store.lock().await;
                state.remember(&id, &policy).await?;
            }
            Ok(id)
        }
        .await;
        let result =
            match opened {
                Ok(thread) => {
                    let codex = runtime.as_mut().expect("opened a Codex process");
                    let active = output.clone();
                    turn::reply(codex, &thread, mode, input, output, Some(cancel), |event| {
                        match event {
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
                        }
                    })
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

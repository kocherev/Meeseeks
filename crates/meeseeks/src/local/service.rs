use super::*;
use crate::{codex::Codex, state::State, turn};
use meeseeks::ledger::{Job, Ledger};
use serde_json::json;
use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::sync::{Mutex, Notify, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
mod gateway;
use gateway::Devices;

struct Store {
    ledger: Ledger,
    devices: Devices,
    active: bool,
    stopping: Option<UnixStream>,
}

struct Service {
    store: Mutex<Store>,
    work: Notify,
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

pub async fn serve(home: &Path) -> Result<()> {
    private_home(home)?;
    let mut state = State::open(home).await?;
    let path = home.join("core.sock");
    let device_path = home.join("device.sock");
    let mut ledger = Ledger::open(state.db.clone()).await?;
    ledger.recover().await?;
    let service = Arc::new(Service {
        store: Mutex::new(Store {
            ledger,
            devices: Devices::open(state.db.clone()).await?,
            active: false,
            stopping: None,
        }),
        work: Notify::new(),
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
    let mut runtime = None;
    let result = tokio::select! {
        result = service.listen(listener) => result,
        result = gateway::serve(device_listener, service.clone()) => result,
        result = service.worker(&mut state, &mut runtime) => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    let shutdown = match runtime {
        Some(codex) => codex.shutdown().await,
        None => Ok(()),
    };
    fs::remove_file(path)?;
    fs::remove_file(device_path)?;
    shutdown?;
    result?;
    let stopping = service.store.lock().await.stopping.take();
    if let Some(mut socket) = stopping {
        // Release the profile lock before acknowledging a clean stop.
        drop(service);
        drop(state);
        let response: Response = Ok(json!({"stopped":true}));
        timeout(IO_LIMIT, send(&mut socket, &response, RESPONSE_LIMIT)).await??;
    }
    Ok(())
}

impl Service {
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
                    if store.active {
                        Err("Work is active. Wait for completion before stopping.".into())
                    } else if store.stopping.is_some() {
                        Err("Service is stopping.".into())
                    } else {
                        store.stopping = Some(socket);
                        server.work.notify_one();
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
                            | Request::Job { .. }
                            | Request::Jobs
                            | Request::Events { .. }
                    ) && store.devices.active(id).await?,
                    gateway::Denied
                );
            }
            let expired = tokio::time::Instant::now() >= deadline;
            match &request {
                Request::Status => {
                    return Ok(json!({"pid":std::process::id(),"active":store.active,
                        "device_waiters":gateway::MAX_WAITERS-self.device_waiters.available_permits()}));
                }
                Request::Pair { id } => return store.devices.pair(id).await,
                Request::Devices => return store.devices.list().await,
                Request::Revoke { id } => {
                    let result = store.devices.revoke(id).await?;
                    self.changed.send_replace(());
                    return Ok(result);
                }
                Request::Stop => unreachable!("stop transfers the client socket to serve"),
                Request::Submit { request, prompt } => {
                    ensure!(
                        request.len() <= 128
                            && request
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                        "Use a request ID with up to 128 letters, digits, dots, underscores or hyphens."
                    );
                    let job = store.ledger.accept(request, prompt).await?;
                    if job.status == "queued" {
                        self.work.notify_one();
                        self.changed.send_replace(());
                    }
                    return Ok(summary(job));
                }
                Request::Job { id, wait } => {
                    let job = store.ledger.get(*id).await?.context("No such job.")?;
                    if !wait || expired || !matches!(job.status.as_str(), "queued" | "running") {
                        return Ok(serde_json::to_value(job)?);
                    }
                }
                Request::Jobs => {
                    let jobs = store.ledger.recent(20).await?;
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
            let _ = tokio::time::timeout_at(deadline, changes.changed()).await;
        }
    }

    async fn worker(&self, state: &mut State, runtime: &mut Option<Codex>) -> Result<()> {
        loop {
            let mut store = self.store.lock().await;
            if store.stopping.is_some() {
                return Ok(());
            }
            let Some(job) = store.ledger.claim().await? else {
                drop(store);
                self.work.notified().await;
                continue;
            };
            store.active = true;
            drop(store);
            self.changed.send_replace(());

            let (status, output) = self.execute(state, runtime, &job.prompt).await;
            if status != "complete"
                && let Some(codex) = runtime.take()
            {
                let _ = codex.shutdown().await;
            }
            let mut store = self.store.lock().await;
            store.ledger.finish(job.id, status, &output).await?;
            store.active = false;
            self.changed.send_replace(());
        }
    }

    async fn execute(
        &self,
        state: &mut State,
        runtime: &mut Option<Codex>,
        prompt: &str,
    ) -> (&'static str, String) {
        if runtime.is_none() {
            let opened = async {
                let codex = runtime.insert(Codex::launch(state)?);
                let id = codex
                    .open(
                        &state.workspace,
                        state.thread_id.as_deref(),
                        &state.instructions,
                    )
                    .await?;
                if state.thread_id.is_none() {
                    // State and Ledger share the same Turso connection.
                    let _guard = self.store.lock().await;
                    state.remember(&id).await?;
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(err) = opened {
                return ("failed", format!("Could not open Codex. {err}"));
            }
        }
        let mut output = Vec::new();
        let (Some(codex), Some(thread)) = (runtime.as_mut(), state.thread_id.as_deref()) else {
            return ("failed", "Missing Codex conversation.".into());
        };
        let result = turn::reply(codex, thread, prompt, &mut output).await;
        match result {
            Ok(turn::Outcome::Done) => ("complete", String::from_utf8_lossy(&output).into_owned()),
            Ok(turn::Outcome::Stalled | turn::Outcome::Interrupted) => (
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
    json!({"id":job.id,"request":job.request,"status":job.status})
}

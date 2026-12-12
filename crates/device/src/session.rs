//! One device actor owns SQLite. Only network waits are interrupted by UI commands.
use crate::reactions::Edit;
pub use crate::reactions::{Reaction, Reactions, Side};
use crate::{AccessDenied, Agent, AlertScope, Device, Job, Request, Updates, pairing};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path, time::Duration};
use tokio::time::Instant;

use std::path::PathBuf;
use tokio::sync::mpsc;

#[cfg(test)]
mod push_tests;

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub agent: Agent,
    pub agents: Vec<Agent>,
    pub busy_agents: Vec<Agent>,
    pub selected: Option<Agent>,
    pub located: Option<i64>,
    pub paired: bool,
    pub sent: Option<String>,
    pub send_failed: bool,
    pub logout_failed: bool,
    pub connected: bool,
    pub draft: String,
    pub notice: Option<String>,
    pub jobs: Vec<Message>,
    pub notifications: bool,
    pub push_ready: bool,
    pub alert_scope: Option<AlertScope>,
    pub has_more: bool,
}

impl Snapshot {
    /// A cold-start tap can arrive before the current APNs registration is ready.
    pub fn accepts_alert(&self, job: i64, route: &str) -> bool {
        self.paired
            && self.notifications
            && job > 0
            && self
                .alert_scope
                .is_some_and(|scope| scope.route(job) == route)
    }
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: Option<i64>,
    pub request: String,
    pub prompt: String,
    pub output: String,
    pub status: String,
    pub has_image: bool,
    pub reactions: Reactions,
}

impl Message {
    /// A draft generated during a turn is neither readable nor actionable.
    pub fn reply(&self) -> Option<&str> {
        (matches!(self.status.as_str(), "complete" | "attention" | "failed")
            && !self.output.trim().is_empty())
        .then_some(&self.output)
    }

    pub fn reaction(&self, side: Side) -> Option<Reaction> {
        match side {
            Side::User => self.reactions.user,
            Side::Chad => self.reactions.chad,
        }
    }
}

pub enum Command {
    Select(Agent),
    Locate(i64),
    Pair(String),
    Send(String),
    SendImage {
        prompt: String,
        path: PathBuf,
    },
    Older,
    Logout,
    Retry,
    Draft(String),
    Cancel(i64),
    React {
        request: String,
        side: Side,
        reaction: Option<Reaction>,
    },
    PushToken(String),
    Notifications(bool),
}

pub struct Session(mpsc::UnboundedSender<Command>);
type Publish = dyn Fn(Snapshot);

impl Session {
    pub fn start(home: PathBuf, notify: impl Fn(Snapshot) + Send + Sync + 'static) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|rt| rt.block_on(run(&home, &mut rx, &notify)));
            if result.is_err() {
                notify(Snapshot{notice:Some("Couldn’t open the private conversation. Check storage and close any other copy.".into()),..Snapshot::default()});
            }
        });
        Self(tx)
    }

    pub fn send(&self, cmd: Command) -> Result<(), String> {
        self.0.send(cmd).map_err(|_| "Session stopped.".to_owned())
    }
}

fn unpaired(publish: &Publish, reason: Option<&str>) {
    publish(Snapshot {
        notice: reason.map(str::to_owned),
        ..Snapshot::default()
    })
}

async fn run(
    home: &Path,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    publish: &Publish,
) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(home)?;
    let dir = home.join("device");
    let mut notice = None;
    loop {
        if !pairing::confirmed(&dir).await.unwrap_or_else(|_| {
            notice = Some("Pairing unconfirmed. Reconnect and open the invitation again.");
            false
        }) {
            unpaired(publish, notice.take());
            let Some(command) = rx.recv().await else {
                return Ok(());
            };
            if let Command::Pair(input) = command {
                if dir.exists() && fs::read_dir(&dir)?.next().is_none() {
                    fs::remove_dir(&dir)?;
                }
                if pairing::import(&input, &dir).await.is_err() {
                    notice = Some("Couldn’t pair. Check the address or open a new invitation.");
                }
            }
            continue;
        }
        notice = None;
        let device = Device::open(&dir).await?;
        let mut state = Conversation::open(&device).await?;
        publish(state.view.clone());
        loop {
            match state.listen(&device, rx, publish).await {
                Ok(false) => return Ok(()),
                Err(err) if err.is::<AccessDenied>() => {
                    notice = Some(if device.retire().await? {
                        "Access removed. Unsent work is saved in a private recovery folder on this device."
                    } else {
                        "Access removed. Pair again with a new invitation."
                    });
                    break;
                }
                Err(err) => return Err(err),
                Ok(true) => (),
            }
            if device.request_logout().await.is_ok() {
                device.clear()?;
                break;
            }
            // Only this response may release a pending sign-out on a paired client.
            publish(Snapshot {
                logout_failed: true,
                notice: Some("Couldn’t sign out. Reconnect and sync unsent messages first.".into()),
                ..state.view.clone()
            });
        }
    }
}

impl From<Job> for Message {
    fn from(j: Job) -> Self {
        Self {
            id: (j.id > 0).then_some(j.id),
            request: j.request,
            prompt: j.prompt,
            output: j.output,
            status: j.status,
            has_image: j.has_image,
            reactions: Reactions::default(),
        }
    }
}

enum Action {
    Command(Option<Command>),
    Acknowledged(String, Value),
    Reacted(Edit),
    Page(Updates),
    Push,
}

// Keep a failed registration separate from a failed message or history request.
#[derive(Debug)]
struct PushSync;

impl std::fmt::Display for PushSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notification setting unconfirmed.")
    }
}

struct PendingPush {
    token: Option<String>,
    due: Instant,
}

impl PendingPush {
    fn new(token: Option<String>) -> Self {
        Self {
            token,
            due: Instant::now(),
        }
    }
}

const WINDOW: i64 = 200;
struct Conversation {
    view: Snapshot,
    limit: i64,
    next: Instant,
    backoff: Duration,
    follow: bool,
    gap_at: Option<i64>,
    pending_push: Option<PendingPush>,
    reactions_after: Option<i64>,
    pending_reaction: Option<Edit>,
}

impl Conversation {
    async fn open(device: &Device) -> Result<Self> {
        let (draft, notifications) = device.preferences().await?;
        let mut session = Self {
            view: Snapshot {
                paired: true,
                agents: device.known_agents().await?,
                draft,
                notifications,
                alert_scope: Some(device.alert_scope()),
                ..Snapshot::default()
            },
            limit: WINDOW,
            next: Instant::now(),
            backoff: Duration::from_millis(150),
            follow: false,
            gap_at: None,
            reactions_after: None,
            pending_reaction: device.pending_reaction().await?,
            pending_push: device
                .pending_opt_out()
                .await?
                .then(|| PendingPush::new(None)),
        };
        session.reload(device).await?;
        Ok(session)
    }

    async fn select(&mut self, device: &Device, agent: Agent) -> Result<()> {
        if self.view.agent != agent {
            self.view.draft = device.read_draft(agent).await?;
            self.view.agent = agent;
            self.limit = WINDOW;
            self.reload(device).await?;
        }
        Ok(())
    }

    async fn reload(&mut self, device: &Device) -> Result<()> {
        self.view.busy_agents = device.busy_agents().await?;
        let mut jobs = device.timeline_for(self.view.agent, self.limit + 1).await?;
        self.view.has_more = jobs.iter().filter(|job| job.id > 0).count() > self.limit as usize;
        if self.view.has_more {
            jobs.remove(0);
        }
        self.view.jobs = jobs.into_iter().map(Message::from).collect();
        device.load_reactions(&mut self.view.jobs).await
    }

    async fn next(
        &mut self,
        device: &Device,
        rx: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<Action> {
        let cursor = device.cursor().await?;
        let pending = device.pending().await?;
        let remote = async {
            tokio::time::sleep_until(self.next).await;
            if let Some(push) = &self.pending_push
                && push.due <= Instant::now()
            {
                device
                    .register(push.token.clone())
                    .await
                    .context(PushSync)?;
                return Ok(Action::Push);
            }
            let refresh_roster = pending.is_some();
            if let Some(item) = pending
                && let Some((id, receipt)) = device.submit_pending(item).await?
            {
                return Ok(Action::Acknowledged(id, receipt));
            }
            if !refresh_roster
                && self.reactions_after.is_some()
                && let Some(edit) = &self.pending_reaction
            {
                let reply: Edit = device.request(Request::React(edit.clone())).await?;
                ensure!(&reply == edit, "Unexpected reaction receipt.");
                return Ok(Action::Reacted(reply));
            }
            Ok(Action::Page(
                device
                    .request(Request::Updates {
                        after: cursor,
                        follow: self.follow && !refresh_roster,
                        seen: None,
                        stream: false,
                        reactions_after: self.reactions_after,
                    })
                    .await?,
            ))
        };
        tokio::pin!(remote);
        loop {
            tokio::select! {
                command=rx.recv()=> match command {
                    Some(Command::Draft(text))=>{
                        if self.view.draft!=text {
                            device.draft_for(self.view.agent, &text).await?;
                            self.view.draft=text;
                        }
                    }
                    other=>return Ok(Action::Command(other)),
                },
                action=&mut remote=>return action,
            }
        }
    }

    async fn enqueue(&mut self, device: &Device, prompt: String, path: Option<&Path>) {
        if !self.view.agents.contains(&self.view.agent) {
            self.view.send_failed = true;
            self.view.notice = Some("This agent is unavailable. Choose another agent.".into());
            return;
        }
        match device.enqueue_for(self.view.agent, &prompt, path).await {
            Ok(_) => {
                if self.view.draft == prompt {
                    self.view.draft.clear();
                }
                self.view.sent = Some(prompt);
                self.follow = false;
                self.next = Instant::now();
            }
            Err(_) => {
                self.view.send_failed = true;
                self.view.notice = Some(
                    "Couldn’t save this message. Check its size and the available storage.".into(),
                );
            }
        }
    }

    async fn react(
        &mut self,
        device: &Device,
        request: String,
        side: Side,
        reaction: Option<Reaction>,
    ) {
        let Some(job) = self.view.jobs.iter_mut().find(|job| job.request == request) else {
            return;
        };
        if job.reaction(side) == reaction {
            return;
        }
        if side == Side::Chad && job.reply().is_none() {
            self.view.notice = Some("Wait for the full reply before reacting.".into());
            return;
        }
        let edit = Edit {
            operation: uuid::Uuid::new_v4().to_string(),
            request,
            side,
            reaction,
        };
        if device.queue_reaction(&edit).await.is_err() {
            self.view.notice = Some("Couldn’t save the reaction. Check storage.".into());
            return;
        }
        job.reactions.apply(&edit);
        self.pending_reaction.get_or_insert(edit);
        self.next = Instant::now();
        self.follow = false;
        if self.view.connected && self.reactions_after.is_none() {
            self.view.notice =
                Some("Saved on this device. Update the server to sync reactions.".into());
        }
    }

    async fn listen(
        &mut self,
        device: &Device,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        publish: &Publish,
    ) -> Result<bool> {
        loop {
            let next = self.next(device, rx).await;
            let online = self.view.connected;
            let mut reload = false;
            let mut visible = true;
            self.view.notice = None;
            match next {
                Ok(Action::Command(None)) => return Ok(false),
                Ok(Action::Command(Some(cmd))) => match cmd {
                    Command::Logout => return Ok(true),
                    Command::Select(agent) => {
                        self.view.selected = Some(agent);
                        if self.view.agents.contains(&agent) {
                            self.select(device, agent).await?;
                        } else {
                            self.view.notice =
                                Some("This agent is unavailable. Choose another agent.".into());
                        }
                    }
                    Command::Locate(id) => {
                        self.view.located = Some(id);
                        if let Some(agent) = device.agent_for_job(id).await? {
                            self.select(device, agent).await?;
                        } else {
                            self.follow = false;
                            self.next = Instant::now();
                        }
                    }
                    Command::Older => {
                        self.limit += WINDOW;
                        reload = true;
                    }
                    Command::Send(prompt) => {
                        self.enqueue(device, prompt, None).await;
                        reload = true;
                    }
                    Command::SendImage { prompt, path } => {
                        self.enqueue(device, prompt, Some(&path)).await;
                        reload = true;
                    }
                    Command::Cancel(id) => {
                        if device.cancel(id).await.is_err() {
                            self.view.notice =
                                Some("Stop wasn’t confirmed. Check the latest status.".into());
                        }
                        self.follow = false;
                    }
                    Command::React {
                        request,
                        side,
                        reaction,
                    } => self.react(device, request, side, reaction).await,
                    Command::Notifications(on) => {
                        device.notifications(on).await?;
                        self.view.notifications = on;
                        self.view.push_ready = false;
                        self.pending_push = (!on).then(|| PendingPush::new(None));
                        self.next = Instant::now();
                    }
                    Command::PushToken(token) if self.view.notifications => {
                        self.view.push_ready = false;
                        self.pending_push = Some(PendingPush::new(Some(token)));
                        self.next = Instant::now();
                    }
                    Command::Retry => {
                        self.follow = false;
                        self.next = Instant::now();
                        if let Some(push) = &mut self.pending_push {
                            push.due = self.next;
                        }
                    }
                    _ => continue,
                },
                Ok(action) => {
                    self.view.connected = true;
                    self.backoff = Duration::from_millis(150);
                    self.next = Instant::now();
                    match action {
                        Action::Acknowledged(id, receipt) => {
                            device.acknowledge(&id, receipt).await?;
                            self.follow = false;
                            reload = true;
                        }
                        Action::Reacted(edit) => {
                            device.confirm_reaction(&edit).await?;
                            self.pending_reaction = device.pending_reaction().await?;
                            self.follow = false;
                            visible = !online;
                        }
                        Action::Push => {
                            if !self.view.notifications {
                                device.confirm_opt_out().await?;
                            }
                            self.view.push_ready = self.view.notifications;
                            self.pending_push = None;
                            self.follow = false;
                        }
                        Action::Page(page) => {
                            let roster = if page.agents.is_empty() {
                                &[Agent::Chad][..]
                            } else {
                                &page.agents
                            };
                            let roster_changed = self.view.agents != roster;
                            if roster_changed {
                                device.remember_agents(roster).await?;
                                self.view.agents = roster.to_vec();
                            }
                            let updates = !page.changes.is_empty();
                            let gap = device.apply(page.changes).await?;
                            if gap {
                                let cursor = device.cursor().await?;
                                ensure!(self.gap_at != Some(cursor), "Unrecovered event gap.");
                                self.gap_at = Some(cursor);
                            } else {
                                self.gap_at = None;
                            }
                            let reacted = page
                                .reactions
                                .as_ref()
                                .is_some_and(|edits| !edits.is_empty());
                            if let Some(edits) = page.reactions {
                                if reacted || self.reactions_after.is_none() {
                                    self.reactions_after =
                                        Some(device.apply_reactions(edits).await?);
                                }
                            } else {
                                self.reactions_after = None;
                            }
                            if updates {
                                self.reload(device).await?;
                            } else if reacted {
                                device.load_reactions(&mut self.view.jobs).await?;
                            }
                            self.follow = !gap && !page.more;
                            visible = updates || reacted || !online || roster_changed;
                        }
                        Action::Command(_) => unreachable!(),
                    }
                }
                Err(err) => {
                    self.follow = false;
                    if err.is::<AccessDenied>() {
                        return Err(err);
                    } else if err.is::<PushSync>()
                        && let Some(push) = &mut self.pending_push
                    {
                        // Keep syncing the conversation even if the provider is disabled.
                        push.due = Instant::now() + Duration::from_secs(30);
                        let message = if self.view.notifications {
                            "Notifications are waiting for confirmation. We’ll retry."
                        } else {
                            "Alerts may still arrive until the server confirms. We’ll retry."
                        };
                        self.view.notice = Some(message.into());
                        self.view.push_ready = false;
                    } else {
                        self.reactions_after = None;
                        self.view.connected = false;
                        visible = online;
                        self.next = Instant::now() + self.backoff;
                        self.backoff = (self.backoff * 2).min(Duration::from_secs(2));
                    }
                }
            }
            if reload {
                self.reload(device).await?;
            }
            if visible {
                publish(self.view.clone());
            }
            self.view.sent = None;
            self.view.send_failed = false;
            self.view.selected = None;
            self.view.located = None;
        }
    }
}

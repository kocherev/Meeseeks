//! One device actor owns SQLite. Only network waits are interrupted by UI commands.
use crate::reactions::Edit;
pub use crate::reactions::{Reaction, Reactions, Side};
use crate::{
    AccessDenied, Agent, AlertScope, Device, Job, Request, Updates, computer, library, memory,
    pairing, roster,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashMap, fs, os::unix::fs::DirBuilderExt, path::Path, time::Duration};
use tokio::time::Instant;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;

#[cfg(test)]
mod draft_tests;
#[cfg(test)]
mod push_tests;

/// Facts about the device. The client chooses wording and recovery actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice {
    CannotOpen,
    PairingUnconfirmed,
    InvitationRejected,
    AccessRemoved { recovered: bool },
    LogoutFailed,
    AgentUnavailable,
    SendFailed,
    DraftSaveFailed,
    ReplyPending,
    ReactionFailed,
    ReactionLocal,
    StopUnconfirmed,
    PushPending { enabled: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerError {
    Unavailable,
    Busy,
    Conflict,
    Rejected,
    Unconfirmed,
}

pub use OwnerError as RosterError;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JobLocation {
    #[default]
    AwaitingSync,
    Found,
    Unavailable,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub agent: Agent,
    pub agents: Vec<Agent>,
    /// All profiles, including archived ones. The agents list contains only active IDs.
    pub roster: Option<roster::Roster>,
    pub context: Option<crate::context::Settings>,
    pub memory: Option<memory::Reply>,
    pub library: Option<library::Reply>,
    pub computer: Option<computer::Reply>,
    pub roster_receipt: Option<roster::Receipt>,
    pub soul: Option<roster::Soul>,
    pub roster_error: Option<RosterError>,
    pub busy_agents: Vec<Agent>,
    pub activity: Option<Vec<(Agent, crate::Activity)>>,
    pub selected: Option<Agent>,
    pub located: Option<i64>,
    /// The result of this snapshot's one-shot Locate receipt, when present.
    pub location: JobLocation,
    pub paired: bool,
    pub commands: crate::Commands,
    pub sent: Option<String>,
    pub send_failed: bool,
    pub logout_failed: bool,
    pub connected: bool,
    pub draft: String,
    pub draft_unsaved: bool,
    pub notice: Option<Notice>,
    pub jobs: Vec<Message>,
    pub notifications: bool,
    pub push_ready: bool,
    pub alert_scope: Option<AlertScope>,
    pub has_more: bool,
}

impl Snapshot {
    fn supports_context(&self, version: u8) -> bool {
        self.connected
            && self.roster.is_some()
            && self.context.as_ref().is_some_and(|c| c.version >= version)
    }

    pub fn supports_library(&self) -> bool {
        self.supports_context(crate::context::CAPABILITIES)
    }

    pub fn supports_computer(&self) -> bool {
        self.supports_context(crate::context::COMPUTER)
    }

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
    /// Only a finished answer belongs in chat, reactions and search.
    pub fn reply(&self) -> Option<&str> {
        (self.status == "complete" && !self.output.trim().is_empty()).then_some(&self.output)
    }

    pub fn reaction(&self, side: Side) -> Option<Reaction> {
        match side {
            Side::User => self.reactions.user,
            Side::Chad => self.reactions.chad,
        }
    }
}

pub enum Command {
    Memory(memory::Query),
    Library(library::Query),
    Computer(computer::Query),
    Select(Agent),
    EditRoster {
        request: String,
        expected_revision: i64,
        action: roster::Action,
    },
    ReadSoul {
        agent: Agent,
        revision: Option<i64>,
    },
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
    PathChanged,
    Draft(String),
    SaveDraft(String),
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
                notify(Snapshot {
                    notice: Some(Notice::CannotOpen),
                    ..Snapshot::default()
                });
            }
        });
        Self(tx)
    }

    /// The first path describes startup. Later usable paths can replace a
    /// stalled connection even if the device never reported going offline.
    pub fn path_updates(&self) -> impl Fn(bool) + Send + Sync + 'static {
        let started = AtomicBool::new(false);
        let session = self.0.downgrade();
        move |usable| {
            if started.swap(true, Ordering::Relaxed)
                && usable
                && let Some(session) = session.upgrade()
            {
                let _ = session.send(Command::PathChanged);
            }
        }
    }

    pub fn send(&self, cmd: Command) -> Result<(), String> {
        self.0.send(cmd).map_err(|_| "Session stopped.".to_owned())
    }
}

fn unpaired(publish: &Publish, reason: Option<Notice>) {
    publish(Snapshot {
        notice: reason,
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
            notice = Some(Notice::PairingUnconfirmed);
            false
        }) {
            unpaired(publish, notice.take());
            let command = loop {
                match rx.recv().await {
                    None => return Ok(()),
                    Some(Command::PathChanged) => continue,
                    Some(command) => break command,
                }
            };
            if let Command::Pair(input) = command {
                if dir.exists() && fs::read_dir(&dir)?.next().is_none() {
                    fs::remove_dir(&dir)?;
                }
                if pairing::import(&input, &dir).await.is_err() {
                    notice = Some(Notice::InvitationRejected);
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
                    notice = Some(Notice::AccessRemoved {
                        recovered: device.retire(state.unsaved).await?,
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
                notice: Some(Notice::LogoutFailed),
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
    DraftStatus,
    Acknowledged(String, Value),
    Reacted(Edit),
    Page(Updates),
    Edited(roster::Receipt),
    Read(roster::Soul),
    Memory(memory::Response),
    Library(library::Response),
    Computer(computer::Response),
    OwnerFailed(OwnerError),
    Push,
}

// Local commands may interrupt a network wait. Keep the original request key
// until a receipt arrives so a retry cannot create a second agent.
enum PendingOwner {
    Memory(memory::Query),
    Library(library::Query),
    Computer(computer::Query),
    Edit(String, i64, roster::Action),
    Read(Agent, Option<i64>),
}

impl PendingOwner {
    async fn send(&self, device: &Device) -> Result<Action> {
        use reqwest::StatusCode;
        let response = match self {
            Self::Memory(query) => device.memory(query).await.map(Action::Memory),
            Self::Library(query) => device.library(query).await.map(Action::Library),
            Self::Computer(query) => device.computer(query).await.map(Action::Computer),
            Self::Edit(request, expected, action) => device
                .edit_roster(request, *expected, action)
                .await
                .map(Action::Edited),
            Self::Read(agent, revision) => device.soul(*agent, *revision).await.map(Action::Read),
        };
        match response {
            Ok(action) => Ok(action),
            Err(e) if e.is::<AccessDenied>() => Err(e),
            Err(e) => {
                let status = e
                    .downcast_ref::<reqwest::Error>()
                    .and_then(reqwest::Error::status);
                Ok(Action::OwnerFailed(match status {
                    Some(StatusCode::CONFLICT) => OwnerError::Conflict,
                    Some(s) if s.is_client_error() => OwnerError::Rejected,
                    _ => OwnerError::Unconfirmed,
                }))
            }
        }
    }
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
    unsaved: HashMap<Agent, String>,
    limit: i64,
    next: Instant,
    backoff: Duration,
    follow: bool,
    gap_at: Option<i64>,
    pending_push: Option<PendingPush>,
    pending_owner: Option<PendingOwner>,
    refresh_roster: bool,
    reactions_after: Option<i64>,
    pending_reaction: Option<Edit>,
}

async fn save_draft(
    device: &Device,
    view: &mut Snapshot,
    unsaved: &mut HashMap<Agent, String>,
    text: String,
) {
    let agent = view.agent;
    if text == view.draft || device.draft_for(agent, &text).await.is_ok() {
        view.draft = text;
        unsaved.remove(&agent);
        view.draft_unsaved = false;
    } else {
        // On revocation the local recovery copy must include the last edit, even a deletion.
        unsaved.insert(agent, text);
        view.draft_unsaved = true;
    }
}

impl Conversation {
    async fn open(device: &Device) -> Result<Self> {
        let (draft, notifications) = device.preferences().await?;
        let roster = device.roster().await?;
        let mut session = Self {
            refresh_roster: roster.is_some(),
            pending_owner: None,
            view: Snapshot {
                paired: true,
                agent: roster.as_ref().map_or(Agent::Chad, |r| r.main),
                context: device.context_for(roster.as_ref()).await?,
                roster,
                agents: device.known_agents().await?,
                draft,
                notifications,
                alert_scope: Some(device.alert_scope()),
                ..Snapshot::default()
            },
            unsaved: HashMap::new(),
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

    fn owner_failure(&mut self, request: PendingOwner, reason: OwnerError) {
        match request {
            PendingOwner::Memory(query) => {
                self.view.memory = Some(memory::Reply {
                    agent: query.agent,
                    request: query.request,
                    result: Err(reason),
                })
            }
            PendingOwner::Library(query) => {
                self.view.library = Some(library::Reply {
                    request: query.request,
                    result: Err(reason),
                })
            }
            PendingOwner::Computer(query) => {
                self.view.computer = Some(computer::Reply {
                    request: query.request,
                    agent: query.agent,
                    result: Err(reason),
                })
            }
            _ => self.view.roster_error = Some(reason),
        }
    }

    fn request_owner(&mut self, request: PendingOwner) {
        if self.view.roster.is_none()
            || matches!(&request, PendingOwner::Memory(_) if self.view.context.is_none())
            || matches!(&request, PendingOwner::Library(_) if !self.view.supports_library())
            || matches!(&request, PendingOwner::Computer(q)
                if !self.view.supports_computer() || !self.view.agents.contains(&q.agent))
        {
            self.owner_failure(request, OwnerError::Unavailable);
        } else if self.pending_owner.is_some() {
            self.owner_failure(request, OwnerError::Busy);
        } else {
            self.pending_owner = Some(request);
            self.next = Instant::now();
        }
    }

    async fn select(&mut self, device: &Device, agent: Agent) -> Result<()> {
        if self.view.agent != agent {
            self.view.draft = device.read_draft(agent).await?;
            self.view.agent = agent;
            self.view.draft_unsaved = self.unsaved.contains_key(&agent);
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
        let roster_revision = self.view.roster.as_ref().map(|r| r.revision);
        let context_revision = self.view.context.as_ref().map(|c| c.revision);
        let needs_roster = self
            .view
            .roster
            .as_ref()
            .is_some_and(roster::Roster::has_archived_builtin);
        let pending = if self.refresh_roster || self.pending_owner.is_some() {
            None
        } else {
            device.pending(self.view.commands).await?
        };
        let activity = self.view.activity.clone();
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
            if let Some(request) = &self.pending_owner {
                return request.send(device).await;
            }
            let refresh_roster = self.refresh_roster || pending.is_some();
            if let Some(item) = pending
                && let crate::replica::Submission::Accepted(id, receipt) =
                    device.submit_pending(item).await?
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
            let page: Updates = device
                .request(Request::Updates {
                    after: cursor,
                    follow: self.follow && !refresh_roster,
                    roster_revision,
                    context_revision,
                    seen: None,
                    stream: false,
                    reactions_after: self.reactions_after,
                    // Older servers reject unknown fields. Wait for an advertised list.
                    activity,
                })
                .await?;
            ensure!(
                !needs_roster || page.roster.is_some(),
                "Update Core to preserve archived agents."
            );
            Ok(Action::Page(page))
        };
        tokio::pin!(remote);
        let mut handoff = None;
        loop {
            let reconnect = async {
                match handoff {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                command = rx.recv() => match command {
                    Some(Command::PathChanged) => {
                        // Let a receipt already in flight win. A burst of route
                        // updates must not push this deadline back indefinitely.
                        handoff.get_or_insert_with(|| Instant::now() + Duration::from_millis(150));
                    }
                    Some(Command::Draft(text)) => {
                        let previous = self.view.draft_unsaved;
                        save_draft(device, &mut self.view, &mut self.unsaved, text).await;
                        // Only a change of save state should interrupt the network wait.
                        if self.view.draft_unsaved != previous {
                            return Ok(Action::DraftStatus);
                        }
                    }
                    other => return Ok(Action::Command(other)),
                },
                action = &mut remote => return action,
                _ = reconnect => return Ok(Action::Command(Some(Command::PathChanged))),
            }
        }
    }

    async fn enqueue(&mut self, device: &Device, prompt: String, path: Option<&Path>) {
        if !self.view.agents.contains(&self.view.agent) {
            self.view.send_failed = true;
            self.view.notice = Some(Notice::AgentUnavailable);
            return;
        }
        if self.view.draft_unsaved {
            // Otherwise a prior saved draft can reappear after this message is sent.
            save_draft(device, &mut self.view, &mut self.unsaved, prompt.clone()).await;
            if self.view.draft_unsaved {
                self.view.send_failed = true;
                self.view.notice = Some(Notice::SendFailed);
                return;
            }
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
                self.view.notice = Some(Notice::SendFailed);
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
            self.view.notice = Some(Notice::ReplyPending);
            return;
        }
        let edit = Edit {
            operation: uuid::Uuid::new_v4().to_string(),
            request,
            side,
            reaction,
        };
        if device.queue_reaction(&edit).await.is_err() {
            self.view.notice = Some(Notice::ReactionFailed);
            return;
        }
        job.reactions.apply(&edit);
        self.pending_reaction.get_or_insert(edit);
        self.next = Instant::now();
        self.follow = false;
        if self.view.connected && self.reactions_after.is_none() {
            self.view.notice = Some(Notice::ReactionLocal);
        }
    }

    async fn listen(
        &mut self,
        device: &Device,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        publish: &Publish,
    ) -> Result<bool> {
        loop {
            let mut next = self.next(device, rx).await;
            let mut metadata_changed = false;
            if let Ok(Action::Page(page)) = &next {
                // A stale server must leave the last accepted roster and consent usable offline.
                match device
                    .remember_page(page, self.view.roster.as_ref(), self.view.context.as_ref())
                    .await
                {
                    Ok(changed) => metadata_changed = changed,
                    Err(error) => next = Err(error),
                }
            }
            let online = self.view.connected;
            let mut reload = false;
            let mut visible = true;
            self.view.notice = None;
            match next {
                Ok(Action::DraftStatus) => {}
                Ok(Action::Command(None)) => return Ok(false),
                Ok(Action::Command(Some(cmd))) => match cmd {
                    Command::Logout => return Ok(true),
                    Command::SaveDraft(text) => {
                        save_draft(device, &mut self.view, &mut self.unsaved, text).await;
                        if self.view.draft_unsaved {
                            self.view.notice = Some(Notice::DraftSaveFailed);
                        }
                    }
                    Command::Select(agent) => {
                        self.view.selected = Some(agent);
                        if self.view.agents.contains(&agent)
                            || self
                                .view
                                .roster
                                .as_ref()
                                .is_some_and(|r| r.profile(agent).is_some())
                        {
                            self.select(device, agent).await?;
                        } else {
                            self.view.notice = Some(Notice::AgentUnavailable);
                        }
                    }
                    Command::Memory(query) => self.request_owner(PendingOwner::Memory(query)),
                    Command::Library(query) => self.request_owner(PendingOwner::Library(query)),
                    Command::Computer(query) => self.request_owner(PendingOwner::Computer(query)),
                    Command::EditRoster {
                        request,
                        expected_revision,
                        action,
                    } => {
                        self.request_owner(PendingOwner::Edit(request, expected_revision, action));
                    }
                    Command::ReadSoul { agent, revision } => {
                        self.request_owner(PendingOwner::Read(agent, revision));
                    }
                    Command::Locate(id) => {
                        self.view.located = Some(id);
                        if let Some(agent) = device.agent_for_job(id).await? {
                            self.select(device, agent).await?;
                            self.view.location = JobLocation::Found;
                        } else if device.inbox_reached(id).await? {
                            self.view.location = JobLocation::Unavailable;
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
                            self.view.notice = Some(Notice::StopUnconfirmed);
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
                    Command::PathChanged => {
                        self.follow = false;
                        self.refresh_roster = self.view.roster.is_some();
                        self.next = Instant::now();
                        continue;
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
                        Action::Edited(receipt) => {
                            self.pending_owner = None;
                            self.refresh_roster = true;
                            self.view.roster_receipt = Some(receipt);
                        }
                        Action::Read(soul) => {
                            self.pending_owner = None;
                            self.view.soul = Some(soul);
                        }
                        Action::Memory(response) => {
                            let Some(PendingOwner::Memory(query)) = self.pending_owner.take()
                            else {
                                anyhow::bail!("Missing memory request.");
                            };
                            self.refresh_roster |= matches!(response, memory::Response::Capture(_));
                            self.view.memory = Some(memory::Reply {
                                agent: query.agent,
                                request: query.request,
                                result: Ok(response),
                            });
                        }
                        Action::Library(response) => {
                            let Some(PendingOwner::Library(query)) = self.pending_owner.take()
                            else {
                                anyhow::bail!("Missing library request.");
                            };
                            self.view.library = Some(library::Reply {
                                request: query.request,
                                result: Ok(response),
                            });
                        }
                        Action::Computer(response) => {
                            let Some(PendingOwner::Computer(query)) = self.pending_owner.take()
                            else {
                                anyhow::bail!("Missing computer request.");
                            };
                            self.view.computer = Some(computer::Reply {
                                request: query.request,
                                agent: query.agent,
                                result: Ok(response),
                            });
                        }
                        Action::OwnerFailed(reason) => {
                            let request = self
                                .pending_owner
                                .take()
                                .context("Missing owner request.")?;
                            self.refresh_roster = true;
                            self.view.connected = reason != OwnerError::Unconfirmed;
                            self.owner_failure(request, reason);
                        }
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
                            self.refresh_roster = false;
                            if metadata_changed {
                                self.view.agents = device.known_agents().await?;
                                self.view.roster = page.roster;
                                self.view.context = page.context;
                            }
                            let activity_changed = self.view.activity != page.activity;
                            self.view.activity = page.activity;
                            let support_changed = self.view.commands != page.commands;
                            self.view.commands = page.commands;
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
                            visible = updates
                                || reacted
                                || !online
                                || metadata_changed
                                || support_changed
                                || activity_changed;
                        }
                        Action::Command(_) | Action::DraftStatus => unreachable!(),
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
                        self.view.notice = Some(Notice::PushPending {
                            enabled: self.view.notifications,
                        });
                        self.view.push_ready = false;
                    } else {
                        self.reactions_after = None;
                        self.view.activity = None;
                        self.view.connected = false;
                        self.refresh_roster = self.view.roster.is_some();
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
            self.view.soul = None;
            self.view.memory = None;
            self.view.library = None;
            self.view.computer = None;
            self.view.roster_receipt = None;
            self.view.roster_error = None;
            self.view.send_failed = false;
            self.view.selected = None;
            self.view.located = None;
            self.view.location = JobLocation::default();
        }
    }
}

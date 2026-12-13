//! Shared protocol and the local replica used by both the terminal and Apple clients.
mod agent;
pub use agent::{AgentId, AgentId as Agent};
pub mod batch;
pub mod computer;
pub mod connections;
pub mod context;
pub mod image;
pub mod library;
pub mod memory;
pub mod pairing;
pub mod reactions;
pub mod recall;
pub mod reminder;
mod replica;
pub mod roster;
pub mod session;
pub mod skills;
pub use replica::{AccessDenied, Device};

use anyhow::{Context, Result, ensure};
use rustix::process::geteuid;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub agent: Agent,
    pub id: i64,
    pub request: String,
    pub prompt: String,
    pub status: String,
    pub output: String,
    #[serde(default)]
    pub has_image: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub job: i64,
    pub status: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Change {
    pub seq: i64,
    /// Advance the cursor but retire the pending row after a quiet check.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    pub job: Job,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    // Older servers execute these requests. Send only after explicit archival support.
    pub archive_review: bool,
    pub recall: bool,
    pub reminder: bool,
}

impl Commands {
    pub const ALL: Self = Self {
        archive_review: true,
        recall: true,
        reminder: true,
    };

    pub fn supports(self, prompt: &str) -> bool {
        (self.archive_review || !batch::retired(prompt))
            && (self.recall || recall::question(prompt).is_none())
            && (self.reminder || reminder::body(prompt).is_none())
    }
}

/// Transient presentation hints. Never include prompts, tool arguments or model output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Activity {
    Thinking,
    Viewing,
    Doing,
    Replying,
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Updates {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roster: Option<roster::Roster>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<context::Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Vec<(Agent, Activity)>>,
    #[serde(flatten)]
    pub commands: Commands,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<Agent>,
    pub changes: Vec<Change>,
    pub more: bool,
    pub live: Option<Fragment>,
    // Old peers ignore the empty list. New peers then opt in to the independent cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<reactions::Revision>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fragment {
    pub id: i64,
    pub offset: usize,
    pub text: String,
}

pub const IO_LIMIT: Duration = Duration::from_secs(5);
pub const LONG_POLL: Duration = Duration::from_secs(20);
pub const REQUEST_LIMIT: usize = 64 * 1024;
pub const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
pub const PAGE: i64 = 128;
pub const FRAGMENT_LIMIT: usize = 64 * 1024;
// The largest roster needs 32 KiB, plus policies, active IDs, activity and envelope.
// A control byte in a live fragment may take six bytes in JSON.
pub const CHANGES_LIMIT: usize = RESPONSE_LIMIT - 6 * FRAGMENT_LIMIT - 48 * 1024;

// Serde otherwise ignores extra fields on internally tagged unit variants.
fn no_arguments<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(input).map(|_| ())
}

fn valid_request_id(request: &str) -> bool {
    (1..=110).contains(&request.len())
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn no_agent_tools(level: &u8) -> bool {
    *level == 0
}

// Old terminals assume all receipts are Chad’s. Only an explicit null requests all agents.
fn legacy_chat() -> Option<Agent> {
    Some(Agent::Chad)
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Invite {
        digest: String,
    },
    Logout,
    Pair {
        id: String,
    },
    Devices,
    Revoke {
        id: String,
    },
    Status,
    Submit {
        #[serde(
            default,
            alias = "qualification",
            skip_serializing_if = "std::ops::Not::not"
        )]
        archive_review: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recall: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reminder: Option<bool>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reminder_tools: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        task_tools: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        script_tools: bool,
        #[serde(default, skip_serializing_if = "no_agent_tools")]
        agent_tools: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<context::Grant>,
        #[serde(default, skip_serializing_if = "Agent::is_default")]
        agent: Agent,
        request: String,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    ReminderTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    AgentTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    DelegationTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    HistoryTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    MemoryTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    MemoryOwner {
        agent: Agent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        arguments: serde_json::Value,
    },
    LibraryTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    LibraryOwner {
        request: String,
        operation: library::Operation,
    },
    ImportSkill {
        request: String,
        expected_revision: i64,
        package: serde_json::Value,
    },
    ComputerTool {
        thread: String,
        turn: String,
        arguments: serde_json::Value,
    },
    ComputerOwner {
        request: String,
        agent: Agent,
        operation: computer::Operation,
    },
    Roster,
    RosterEdit {
        request: String,
        expected_revision: i64,
        action: roster::Action,
    },
    AgentSoul {
        agent: Agent,
        revision: Option<i64>,
    },
    Report {
        id: i64,
    },
    MemorySet {
        scope: String,
        key: String,
        version: i64,
        text: String,
    },
    MemoryRetire {
        scope: String,
        key: String,
        version: i64,
    },
    MemoryIndex {
        scope: String,
        key: String,
        version: i64,
    },
    MemorySearch {
        agent: Agent,
        question: String,
    },
    MemoryList {
        scope: String,
    },
    MemoryRecall {
        agent: Agent,
        question: String,
    },
    Job {
        #[serde(default = "legacy_chat")]
        agent: Option<Agent>,
        id: i64,
        #[serde(default)]
        wait: bool,
    },
    Jobs {
        #[serde(default = "legacy_chat")]
        agent: Option<Agent>,
    },
    Events {
        after: i64,
        #[serde(default)]
        follow: bool,
    },
    Updates {
        after: i64,
        follow: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roster_revision: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_revision: Option<i64>,
        seen: Option<(i64, usize)>,
        #[serde(default)]
        stream: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reactions_after: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<Vec<(Agent, Activity)>>,
    },
    Cancel {
        id: i64,
    },
    React(reactions::Edit),
    Push {
        token: Option<String>,
    },
    Stop,
}

impl Request {
    pub fn with_context(mut self, grant: context::Grant) -> Self {
        if let Self::Submit {
            context,
            prompt,
            image: None,
            ..
        } = &mut self
            && context.is_none()
            && reminder::chat(prompt)
            && grant.version > 0
        {
            *context = Some(context::Grant {
                version: grant.version.min(context::VERSION),
                capture_revision: grant.capture_revision.filter(|&r| r > 0),
                roster_revision: grant
                    .roster_revision
                    .filter(|&r| r > 0 && grant.version >= context::DELEGATION),
                capability_revision: grant
                    .capability_revision
                    .filter(|&r| r > 0 && grant.version >= context::CAPABILITIES),
            });
        }
        self
    }

    /// Call only when composing a new chat. Restoration keeps its exact saved grant.
    pub fn with_delegation(mut self, roster: &roster::Roster) -> Self {
        if let Self::Submit {
            agent,
            agent_tools,
            context: Some(grant),
            reminder_tools: true,
            image: None,
            ..
        } = &mut self
            && *agent_tools == 1
            && *agent == roster.main
            && roster.revision > 0
            && grant.version >= context::DELEGATION
            && grant.roster_revision.is_none()
        {
            grant.roster_revision = Some(roster.revision);
            *agent_tools = 2;
        }
        self
    }

    pub fn submission(
        agent: Agent,
        request: String,
        prompt: String,
        image: Option<String>,
    ) -> Self {
        Self::queued(agent, request, prompt, image, true, reminder::PROGRAMS, 0)
    }

    /// Only for newly composed messages to the owner's known main agent.
    pub fn submission_with_agent_tools(
        agent: Agent,
        request: String,
        prompt: String,
        image: Option<String>,
    ) -> Self {
        Self::queued(agent, request, prompt, image, true, reminder::PROGRAMS, 1)
    }

    fn queued(
        agent: Agent,
        request: String,
        prompt: String,
        image: Option<String>,
        allow_lookup: bool,
        grant: i64,
        agent_tools: u8,
    ) -> Self {
        let allow_reminder = matches!(
            grant,
            reminder::MESSAGES | reminder::SCHEDULES | reminder::PROGRAMS
        );
        let chat = image.is_none() && reminder::chat(&prompt);
        // Unknown fields also protect a client if the server rolls back after sync.
        Self::Submit {
            recall: recall::question(&prompt).map(|_| allow_lookup),
            archive_review: batch::retired(&prompt),
            reminder: reminder::body(&prompt).map(|_| allow_reminder),
            reminder_tools: allow_reminder && chat,
            task_tools: matches!(grant, reminder::SCHEDULES | reminder::PROGRAMS) && chat,
            script_tools: grant == reminder::PROGRAMS && chat,
            agent_tools: if chat { agent_tools } else { 0 },
            context: None,
            agent,
            request,
            prompt,
            image,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub certificate: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redemption {
    pub invitation: String,
    pub device_id: String,
}

pub fn fingerprint(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

/// A pairing survives APNs token rotation and changes on every new invitation.
#[derive(Clone, Copy)]
pub struct AlertScope([u8; 32]);

impl AlertScope {
    pub fn for_device(device_id: &str) -> Self {
        Self(Sha256::digest(format!("meeseeks:tap:v1:{device_id}")).into())
    }

    /// Bind each tap to one job without sending the device identifier to Apple.
    pub fn route(&self, job: i64) -> String {
        let digest = Sha256::new()
            .chain_update(self.0)
            .chain_update(job.to_be_bytes())
            .finalize();
        format!("{digest:x}")
    }
}

impl std::fmt::Debug for AlertScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AlertScope(..)")
    }
}

pub fn private_home(home: &Path) -> Result<()> {
    let meta = home.metadata()?;
    ensure!(
        meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "Choose a private MEESEEKS_HOME owned by you with mode 700."
    );
    Ok(())
}

pub fn save_private(file: &Path, value: &impl Serialize) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut out = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(file)?;
    out.write_all(&serde_json::to_vec(value)?)?;
    out.sync_all()?;
    Ok(())
}

pub fn read_private<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let info = std::fs::symlink_metadata(path)?;
    ensure!(
        info.is_file()
            && info.uid() == geteuid().as_raw()
            && info.mode() & 0o077 == 0
            && info.len() <= REQUEST_LIMIT as u64,
        "Expected a private file owned by this account."
    );
    serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| anyhow::anyhow!("Invalid private file."))
}

use super::{Chat, ImageSource, Page, RecoveredDraft};
use crate::roster::Bot;
use crate::session::{Command, Snapshot};
use meeseeks_device::Agent;
use rune::{Image, TextEdit, Tx};
use std::{collections::HashMap, mem};

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Agent(Agent),
    Job(i64),
}

struct Editor {
    draft: TextEdit,
    attachment: Option<(ImageSource, Image)>,
    error: Option<crate::help::Help>,
}

#[derive(Default)]
pub struct Routes {
    waiting: Option<Target>,
    parked: HashMap<Bot, Editor>,
    pub(super) navigated: bool,
    keep_roster: bool,
    pub generation: u64,
}

impl Routes {
    pub(super) fn clear(&mut self) {
        self.waiting = None;
        self.parked.clear();
        self.navigated = false;
        self.keep_roster = false;
        self.generation += 1;
    }

    // Only the matching one-shot receipt can authorize a change of conversation.
    // Earlier snapshots of the current agent may still contain a send receipt.
    pub(super) fn accepts(&mut self, current: &Snapshot, next: &Snapshot) -> bool {
        if !next.paired || !current.paired {
            return true;
        }
        let receipt = next
            .selected
            .map(Target::Agent)
            .or_else(|| next.located.map(Target::Job));
        match receipt {
            None => current.agent == next.agent,
            Some(target) if self.waiting == Some(target) => {
                self.waiting = None;
                true
            }
            _ => false,
        }
    }
}

impl Chat {
    pub fn profile(&self, agent: Agent) -> Option<&meeseeks_device::roster::AgentProfile> {
        self.latest.roster.as_ref()?.profile(agent)
    }

    // A fatal storage error closes the session. Only local text is available to copy out.
    pub(super) fn keep_local_text(&mut self) {
        for (bot, mut editor) in mem::take(&mut self.routes.parked) {
            if let Bot::Connected(agent) = bot
                && !editor.draft.text.is_empty()
            {
                self.recovery.insert(
                    agent,
                    RecoveredDraft {
                        name: bot.name(self).to_owned(),
                        text: mem::take(&mut editor.draft.text),
                    },
                );
            }
        }
        if !self.draft.text.is_empty() {
            self.recovery.insert(
                self.latest.agent,
                RecoveredDraft {
                    name: self.bot().name(self).to_owned(),
                    text: mem::take(&mut self.draft.text),
                },
            );
        }
    }

    pub fn active_agents(&self) -> impl Iterator<Item = Agent> + '_ {
        let roster = self.latest.roster.as_ref();
        let legacy = Agent::ALL.into_iter().filter(move |agent| {
            roster.is_none()
                && (self.latest.agents.contains(agent)
                    || (self.latest.agents.is_empty() && *agent == Agent::Chad))
        });
        roster.into_iter().flat_map(|r| r.active()).chain(legacy)
    }

    pub fn available(&self, agent: Agent) -> bool {
        self.active_agents().any(|id| id == agent)
    }

    // Pairing can publish a provisional Chad snapshot before the first roster arrives.
    pub(super) fn open_main(&mut self, tx: &mut Tx) {
        let Some(roster) = &self.latest.roster else {
            return;
        };
        if !self.latest.paired
            || self.routes.navigated
            || self.blocked()
            || self.reveal.is_some()
            || self.pending.is_some()
            || self.attachment.is_some()
            || !self.draft.text.is_empty()
            || self.draft.is_composing()
            || !matches!(self.page, Page::Chat | Page::Roster)
        {
            return;
        }
        if self.latest.agent != roster.main && self.session.is_some() {
            let keep_roster = self.page == Page::Roster && roster.agents.len() > 1;
            self.select(roster.main, tx);
            self.routes.keep_roster = keep_roster && self.routes.waiting.is_some();
        } else if self.page == Page::Roster
            && roster.main == Agent::Chad
            && roster.agents.len() == 1
        {
            self.enter_chat(tx);
        }
    }

    pub fn blocked(&self) -> bool {
        self.signing_out || self.routes.waiting.is_some()
    }

    pub fn current(&self, generation: u64) -> bool {
        !self.blocked() && self.routes.generation == generation
    }

    pub fn select(&mut self, agent: Agent, tx: &mut Tx) {
        if self.blocked() || !self.latest.paired || !self.available(agent) {
            return;
        }
        self.routes.navigated = true;
        self.routes.keep_roster = false;
        self.reveal = None;
        if self.latest.agent == agent {
            self.enter_chat(tx);
            return;
        }
        #[cfg(feature = "preview")]
        if self.session.is_none() {
            self.routes.waiting = Some(Target::Agent(agent));
            let mut data = crate::preview::conversation(agent);
            if self.latest.roster.is_some() {
                data.roster = self.latest.roster.clone();
                data.agents = self.latest.agents.clone();
            }
            data.selected = Some(agent);
            self.update(data, tx);
            return;
        }
        self.request_switch(Target::Agent(agent), tx);
    }

    pub(super) fn locate(&mut self, job: i64, tx: &mut Tx) {
        self.request_switch(Target::Job(job), tx);
    }

    fn request_switch(&mut self, target: Target, tx: &mut Tx) {
        let command = match target {
            Target::Agent(agent) => Command::Select(agent),
            Target::Job(job) => Command::Locate(job),
        };
        if self.dispatch(command) {
            self.routes.waiting = Some(target);
            self.picker = None;
            tx.blur();
            #[cfg(target_os = "ios")]
            crate::ios::blur();
        }
    }

    pub(super) fn change_agent(&mut self, next: &Snapshot, tx: &mut Tx) {
        self.change_editor(Bot::Connected(next.agent), &next.draft, tx);
        if mem::take(&mut self.routes.keep_roster) && self.reveal.is_none() {
            self.page = Page::Roster;
        }
    }

    pub(crate) fn change_editor(&mut self, target: Bot, draft: &str, tx: &mut Tx) {
        let current = self.bot();
        // Keep unsent, device-local edits here. The actor supplies the durable
        // draft on first visit and processes earlier sends before the switch.
        self.routes.parked.insert(
            current,
            Editor {
                draft: mem::take(&mut self.draft),
                attachment: self.attachment.take(),
                error: self.error.take().or_else(|| {
                    self.latest
                        .notice
                        .take()
                        .filter(|_| self.latest.send_failed)
                        .map(Into::into)
                }),
            },
        );
        if let Some(editor) = self.routes.parked.remove(&target) {
            self.draft = editor.draft;
            self.attachment = editor.attachment;
            self.error = editor.error;
        } else {
            self.draft = TextEdit::new(draft);
        }
        self.routes.generation += 1;
        self.pending = None;
        self.requested_older = None;
        self.at_bottom = true;
        #[cfg(target_os = "ios")]
        {
            self.editor_height = 0.;
        }
        let link = self.reveal.take();
        self.enter_chat(tx);
        self.reveal = link;
    }
}

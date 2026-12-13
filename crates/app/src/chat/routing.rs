use super::{Chat, ImageSource};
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
    pub generation: u64,
}

impl Routes {
    pub(super) fn clear(&mut self) {
        self.waiting = None;
        self.parked.clear();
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
    // A fatal storage error closes the session. Only local text is available to copy out.
    pub(super) fn keep_local_text(&mut self) {
        for (agent, mut editor) in self.routes.parked.drain() {
            if let Bot::Connected(agent) = agent
                && !editor.draft.text.is_empty()
            {
                self.recovery
                    .insert(agent, mem::take(&mut editor.draft.text));
            }
        }
        if !self.draft.text.is_empty() {
            self.recovery
                .insert(self.latest.agent, mem::take(&mut self.draft.text));
        }
    }

    pub fn available(&self, agent: Agent) -> bool {
        self.latest.agents.contains(&agent)
            || (self.latest.agents.is_empty() && agent == Agent::Chad)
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
        self.reveal = None;
        if self.latest.agent == agent {
            self.enter_chat(tx);
            return;
        }
        #[cfg(feature = "preview")]
        if self.session.is_none() {
            self.routes.waiting = Some(Target::Agent(agent));
            let mut data = crate::preview::conversation(agent);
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

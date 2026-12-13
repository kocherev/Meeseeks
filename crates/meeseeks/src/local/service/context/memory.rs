use super::*;
mod amount;
use meeseeks::memory::validate_capture;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    List {
        query: Option<String>,
        offset: Option<usize>,
    },
    Settings {},
    History {
        key: String,
        offset: Option<usize>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    key: String,
    expected_revision: i64,
    reason: Option<Reason>,
    excerpt: Option<String>,
}

struct Edit {
    input: Input,
    action: Action,
}

impl Edit {
    fn parse(args: &Value) -> Result<Self> {
        let mut fields = args
            .as_object()
            .cloned()
            .context("Missing memory action.")?;
        let input = ["key", "expected_revision", "reason", "excerpt"]
            .into_iter()
            .filter_map(|name| fields.remove_entry(name))
            .collect();
        let input = Input::deserialize(Value::Object(input))?;
        let action = Action::deserialize(Value::Object(fields))?;
        Ok(Self { input, action })
    }

    async fn source(
        &mut self,
        store: &Store,
        job: &Job,
        grant: Grant,
        recipient: Option<&str>,
    ) -> Result<Origin> {
        let reason = self.input.reason.unwrap_or(Reason::Requested);
        let capture_revision = if reason == Reason::Requested {
            ensure!(
                intent::requested(&self.action, &job.prompt, recipient),
                "Ask the owner to request this change directly in a new message."
            );
            None
        } else {
            Some(
                grant
                    .capture_revision
                    .context("Automatic memory is off for this message.")?,
            )
        };
        let correction = matches!(self.action, Action::Correct { .. });
        let excerpt = match &mut self.action {
            Action::Save { text } | Action::Correct { text } => {
                let excerpt = self
                    .input
                    .excerpt
                    .as_deref()
                    .context("Provide the complete original statement.")?;
                if correction
                    && grant.version >= meeseeks_device::context::HISTORY
                    && matches!(reason, Reason::Decision | Reason::BusinessRule)
                    && let Some(change) = amount::Change::parse(&job.prompt)
                {
                    *text = change
                        .resolve(store, job, &self.input, excerpt, text)
                        .await?;
                } else {
                    validate_capture(reason, &job.prompt, excerpt, text)?;
                }
                Some(excerpt.to_owned())
            }
            action => {
                ensure!(
                    reason == Reason::Requested && self.input.excerpt.is_none(),
                    "Only the owner can request this action."
                );
                subject::verify(
                    store,
                    job,
                    grant,
                    &self.input.key,
                    self.input.expected_revision,
                    action,
                    recipient,
                )
                .await?;
                None
            }
        };
        Ok(Origin {
            agent: job.agent,
            job: Some(job.id),
            reason,
            capture_revision,
            excerpt,
            at_ms: jiff::Timestamp::now().as_millisecond(),
        })
    }
}

enum Caller<'a> {
    Owner(Option<&'a str>),
    Chat(&'a Job, Grant),
}

impl Service {
    pub(in crate::local::service) async fn memory_owner(
        &self,
        store: &mut Store,
        agent: Agent,
        request: Option<&str>,
        args: &Value,
    ) -> Result<Value> {
        self.memory_action(store, agent, Caller::Owner(request), args)
            .await
    }

    pub(in crate::local::service) async fn memory_tool(
        &self,
        store: &mut Store,
        thread: &str,
        turn: &str,
        args: &Value,
    ) -> Result<Value> {
        let (job, grant) = store.context_turn(thread, turn).await?;
        let result = self
            .memory_action(store, job.agent, Caller::Chat(&job, grant), args)
            .await;
        match result {
            Ok(data) => Ok(json!({"ok":true,"message":serde_json::to_string(&data)?})),
            Err(error) => {
                // Never pass storage errors, prompt fragments or profile paths to the model.
                let message = if error.is::<gateway::ClientError>() {
                    "The version changed. Check the current entry before asking for a new decision."
                } else {
                    "No memory change confirmed. Check the topic, version, owner request, capture setting and exact source. Do not change the requested scope or invent an approval."
                };
                Ok(json!({"ok":false,"message":message}))
            }
        }
    }

    async fn memory_action(
        &self,
        store: &mut Store,
        agent: Agent,
        caller: Caller<'_>,
        args: &Value,
    ) -> Result<Value> {
        store.active_profile(agent)?;
        if let Ok(read) = Read::deserialize(args) {
            if matches!(read, Read::Settings {}) {
                self.refresh_computer(store).await?;
            }
            return store.read_memory(agent, read, &caller).await;
        }
        if args["action"] == "capture" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Choice {
                action: String,
                enabled: bool,
                expected_revision: i64,
            }
            let choice = Choice::deserialize(args)?;
            ensure!(
                choice.action == "capture" && choice.expected_revision >= 0,
                "Invalid setting."
            );
            if let Caller::Chat(job, _) = caller {
                ensure!(
                    intent::capture(&job.prompt, choice.enabled),
                    "Ask the owner to turn automatic memory on or off directly."
                );
            }
            let current = store.notes.capture(agent).await?;
            ensure!(
                current.revision == choice.expected_revision
                    || (current.enabled == choice.enabled
                        && current.revision - 1 == choice.expected_revision),
                gateway::ClientError::Changed
            );
            let setting = store
                .notes
                .set_capture(agent, choice.expected_revision, choice.enabled)
                .await?;
            store.policies.insert(agent, setting);
            store.wake(agent);
            self.changed.send_replace(());
            return Ok(serde_json::to_value(setting)?);
        }
        let mut edit = Edit::parse(args)?;
        let recipient = match &edit.action {
            Action::Share { recipient } => Some(store.active_profile(*recipient)?.name.as_str()),
            Action::Unshare { recipient } => Some(
                store
                    .roster
                    .profile(*recipient)
                    .context("Unknown recipient.")?
                    .name
                    .as_str(),
            ),
            _ => None,
        };
        let (mut origin, key) = match caller {
            Caller::Chat(job, grant) => (
                edit.source(store, job, grant, recipient).await?,
                format!("chat.{}", job.id),
            ),
            Caller::Owner(request) => {
                let key = request.context("Supply a memory request ID.")?;
                ensure!(
                    !key.is_empty()
                        && key.len() <= 110
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                    "Invalid memory request ID."
                );
                ensure!(
                    edit.input.reason.is_none() && edit.input.excerpt.is_none(),
                    "A manual change cannot supply a chat source."
                );
                (
                    Origin {
                        agent,
                        job: None,
                        reason: Reason::Requested,
                        excerpt: None,
                        capture_revision: None,
                        at_ms: jiff::Timestamp::now().as_millisecond(),
                    },
                    format!("owner.{key}"),
                )
            }
        };
        let input = &edit.input;
        if let Some(job) = origin.job {
            origin.at_ms = store
                .ledger
                .job_time(job)
                .await?
                .context("Missing memory source time.")?
                .checked_mul(1000)
                .context("Invalid source time.")?;
        }
        let result = store
            .notes
            .apply(
                &origin,
                &key,
                &input.key,
                input.expected_revision,
                &edit.action,
            )
            .await;
        let receipt = match result {
            Ok(receipt) => receipt,
            Err(error) => {
                if store
                    .notes
                    .get(agent.id(), &input.key)
                    .await?
                    .map_or(0, |n| n.revision)
                    != input.expected_revision
                {
                    return Err(anyhow::Error::msg(gateway::ClientError::Changed));
                }
                return Err(error);
            }
        };
        let confirmation = match edit.action {
            Action::Forget {} => Some(
                "I forgot that saved memory. Your chat history and backups stay intact. Earlier messages in this conversation are no longer used as context.",
            ),
            Action::Undo {} => Some(
                "I undid the last memory change. Earlier messages in this conversation are no longer used as context.",
            ),
            _ => None,
        };
        store.protect_context(origin.job.zip(confirmation)).await?;
        self.changed.send_replace(());
        Ok(json!({"saved":true,"receipt":receipt,"automatic":origin.capture_revision.is_some()}))
    }
}

impl Store {
    pub(in crate::local::service) fn memory_scope(&self, scope: &str) -> Result<()> {
        if scope != "company" {
            self.active_profile(scope.parse()?)?;
        }
        Ok(())
    }

    pub(in crate::local::service) async fn protect_context(
        &mut self,
        confirmation: Option<(i64, &'static str)>,
    ) -> Result<()> {
        for (agent, active) in &mut self.active {
            if self.ledger.context_revision(*agent).await? != active.context_revision {
                active.withdraw(
                    confirmation
                        .filter(|(id, _)| *id == active.id)
                        .map(|(_, text)| text),
                );
            }
        }
        Ok(())
    }

    pub(in crate::local::service) fn active_profile(
        &self,
        agent: Agent,
    ) -> Result<&meeseeks_device::roster::AgentProfile> {
        self.roster
            .profile(agent)
            .filter(|p| !p.archived)
            .context("Choose an active agent.")
    }

    async fn read_memory(&self, agent: Agent, read: Read, caller: &Caller<'_>) -> Result<Value> {
        match read {
            Read::Settings {} => {
                let capture = self.notes.capture(agent).await?;
                let available = match caller {
                    Caller::Chat(_, grant) => grant.capture_revision.is_some(),
                    Caller::Owner(_) => capture.enabled,
                };
                let agents: Vec<_> = self
                    .roster
                    .agents
                    .iter()
                    .filter(|p| !p.archived && p.id != agent)
                    .map(|p| json!({"id":p.id,"name":p.name}))
                    .collect();
                Ok(
                    json!({"agent":agent,"capture":capture,"allowed_for_message":available,
                        "recipients":agents,"context_version":VERSION,"context_revision":self.context_settings()?.revision}),
                )
            }
            Read::List { query, offset } => {
                let mut entries = self.notes.visible(agent).await?;
                if let Some(q) = query {
                    ensure!(!q.trim().is_empty() && q.len() <= 160, "Use a short topic.");
                    let terms: Vec<_> = q.split_whitespace().map(str::to_lowercase).collect();
                    entries.retain(|note| {
                        let data =
                            format!("{} {}", note.key, note.text.as_deref().unwrap_or_default())
                                .to_lowercase();
                        terms.iter().all(|t| data.contains(t))
                    });
                }
                page(entries, offset)
            }
            Read::History { key, offset } => {
                let mut revisions = self.notes.history(agent, &key).await?;
                if let Caller::Chat(job, _) = caller
                    && !intent::history(&job.prompt)
                {
                    revisions.truncate(1);
                }
                page(revisions, offset)
            }
        }
    }
}

fn page<T: serde::Serialize>(values: Vec<T>, offset: Option<usize>) -> Result<Value> {
    let offset = offset.unwrap_or(0);
    ensure!(offset <= values.len(), "Refresh this page.");
    let end = (offset + 10).min(values.len());
    Ok(json!({"entries":&values[offset..end],"next":(end<values.len()).then_some(end)}))
}

//! The job transaction queues a private alert for each opted-in device.
use super::{Service, now};
use anyhow::{Result, ensure};
use meeseeks_notify::{Alert, Apns, Delivery, valid_token};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use turso::Connection;
use uuid::Uuid;

pub(super) struct Outbox {
    db: Connection,
    enabled: bool,
    // A durable "uncertain" receipt can outlive the process that sent it.
    pub(super) sending: bool,
    wake: Arc<Notify>,
}

struct Attempt {
    device: String,
    registration: String,
    token: String,
    job: i64,
    kind: Alert,
    number: i64,
}

impl Attempt {
    fn route(&self) -> String {
        meeseeks_device::AlertScope::for_device(&self.device).route(self.job)
    }
}

enum Next {
    Wait(Duration),
    Send(Attempt),
}

impl Outbox {
    pub async fn open(db: Connection, enabled: bool) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS push_targets (
                device TEXT PRIMARY KEY NOT NULL, token TEXT UNIQUE NOT NULL,
                registration TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1
             );
             CREATE TABLE IF NOT EXISTS push_outbox (
                device TEXT NOT NULL, job INTEGER NOT NULL, kind TEXT NOT NULL,
                created INTEGER NOT NULL, due INTEGER NOT NULL DEFAULT 0,
                attempts INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL DEFAULT 'pending',
                PRIMARY KEY(device,job)
             );
             CREATE INDEX IF NOT EXISTS push_ready ON push_outbox(state,due,job);
             CREATE INDEX IF NOT EXISTS push_age ON push_outbox(created);
             DROP TRIGGER IF EXISTS push_job;
             DROP TRIGGER IF EXISTS push_final_job;
             CREATE TRIGGER push_final_job AFTER UPDATE OF status ON jobs
             WHEN OLD.status='running' AND NEW.status IN ('complete','attention','failed')
             AND EXISTS (SELECT 1 FROM push_targets WHERE enabled=1)
             AND NEW.request NOT GLOB 'sales:*'
             AND (NEW.status!='complete' OR
                 (NEW.request NOT GLOB 'delegation:peer:*' AND
                    NOT EXISTS (SELECT 1 FROM delegations WHERE source=NEW.id)))
             AND NOT EXISTS (SELECT 1 FROM quiet_runs WHERE run=NEW.id)
             AND (NEW.status!='complete' OR NOT EXISTS
                 (SELECT 1 FROM reminder_actions WHERE job=NEW.id AND used=1)) BEGIN
                DELETE FROM push_outbox WHERE created < unixepoch() - 86400;
                INSERT INTO push_outbox(device, job, kind, created)
                    SELECT device, NEW.id, NEW.status, unixepoch() FROM push_targets WHERE enabled=1;
             END;
             CREATE TRIGGER IF NOT EXISTS push_reminder AFTER INSERT ON jobs
             WHEN NEW.status='complete' AND NEW.request GLOB 'reminder:*'
             AND EXISTS (SELECT 1 FROM push_targets WHERE enabled=1) BEGIN
                DELETE FROM push_outbox WHERE created < unixepoch() - 86400;
                INSERT INTO push_outbox(device,job,kind,created)
                    SELECT device,NEW.id,'reminder',unixepoch() FROM push_targets WHERE enabled=1;
             END;
             CREATE TRIGGER IF NOT EXISTS push_revoked AFTER UPDATE OF revoked ON devices
             WHEN NEW.revoked=1 BEGIN
                DELETE FROM push_targets WHERE device=NEW.id;
             END;
             CREATE TRIGGER IF NOT EXISTS push_removed AFTER DELETE ON push_targets BEGIN
                DELETE FROM push_outbox WHERE device=OLD.device;
             END;"
        ).await?;
        db.execute(
            "UPDATE push_targets SET enabled=?1 WHERE enabled<>?1",
            [i64::from(enabled)],
        )
        .await?;
        Ok(Self {
            db,
            enabled,
            sending: false,
            wake: Arc::new(Notify::new()),
        })
    }

    pub async fn status(&self) -> Result<Value> {
        let count: i64 = self
            .db
            .query("SELECT count(*) FROM push_targets WHERE enabled=1", ())
            .await?
            .next()
            .await?
            .ok_or_else(|| anyhow::anyhow!("Missing registration count."))?
            .get(0)?;
        let mut states = self.db.query(
            "SELECT state,count(*) FROM push_outbox WHERE created>unixepoch()-86400 GROUP BY state", ()
        ).await?;
        let mut alerts = serde_json::Map::new();
        while let Some(row) = states.next().await? {
            alerts.insert(row.get(0)?, Value::from(row.get::<i64>(1)?));
        }
        Ok(json!({"configured":self.enabled, "registered":count, "alerts":alerts}))
    }

    pub fn wake(&self) {
        if self.enabled {
            self.wake.notify_one();
        }
    }

    pub async fn suppress(&self, job: i64) -> Result<()> {
        if self.enabled {
            self.db
                .execute(
                    "DELETE FROM push_outbox WHERE job=?1 AND state='pending'",
                    [job],
                )
                .await?;
        }
        Ok(())
    }

    pub async fn register(&self, device: &str, token: Option<&str>) -> Result<Value> {
        if let Some(token) = token {
            ensure!(self.enabled, "Notifications are disabled on this server.");
            ensure!(valid_token(token), "Invalid push registration.");
            let token = token.to_ascii_lowercase();
            let transaction = self.db.unchecked_transaction().await?;
            // One installation may pair again or rotate its token. Keep pending
            // alerts only when the device and token both stayed the same.
            transaction
                .execute(
                    "DELETE FROM push_targets WHERE (device=?1 AND token<>?2)
                     OR (token=?2 AND device<>?1)",
                    (device, token.as_str()),
                )
                .await?;
            let registration = Uuid::new_v4().to_string();
            ensure!(
                transaction
                    .execute(
                        "INSERT INTO push_targets(device,token,registration)
                         SELECT id,?2,?3 FROM devices WHERE id=?1 AND revoked=0
                         ON CONFLICT(device) DO UPDATE SET registration=excluded.registration",
                        (device, token.as_str(), registration.as_str())
                    )
                    .await?
                    == 1,
                "Unknown device."
            );
            transaction.commit().await?;
        } else {
            self.db
                .execute("DELETE FROM push_targets WHERE device=?1", [device])
                .await?;
        }
        Ok(json!({"enabled": token.is_some()}))
    }

    async fn claim(&mut self, time: i64) -> Result<Next> {
        let mut rows = self
            .db
            .query(
                "SELECT q.device,t.registration,t.token,q.job,q.kind,q.attempts,q.due
                 FROM push_outbox q JOIN push_targets t ON q.device=t.device
                 JOIN devices d ON d.id=t.device
                 WHERE q.state='pending' AND t.enabled=1 AND d.revoked=0 AND q.created>?1
                 ORDER BY q.due,q.job LIMIT 1",
                [time - 3600],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(Next::Wait(Duration::from_secs(3600)));
        };
        let due: i64 = row.get(6)?;
        if due > time {
            return Ok(Next::Wait(Duration::from_secs((due - time) as u64)));
        }
        let attempt = Attempt {
            device: row.get(0)?,
            registration: row.get(1)?,
            token: row.get(2)?,
            job: row.get(3)?,
            kind: match row.get::<String>(4)?.as_str() {
                "complete" => Alert::Complete,
                "reminder" => Alert::Reminder,
                "failed" => Alert::Failed,
                "attention" => Alert::Attention,
                _ => anyhow::bail!("Unexpected notification status."),
            },
            number: row.get::<i64>(5)? + 1,
        };
        drop(rows);
        // A crash after submitting to Apple can lose the receipt. Mark the
        // attempt first so a restart never submits that alert again blindly.
        ensure!(
            self.db
                .execute(
                    "UPDATE push_outbox SET state='uncertain', attempts=attempts+1
                     WHERE device=?1 AND job=?2 AND state='pending'",
                    (attempt.device.as_str(), attempt.job)
                )
                .await?
                == 1,
            "Notification already claimed."
        );
        self.sending = true;
        Ok(Next::Send(attempt))
    }

    async fn record(&mut self, attempt: &Attempt, result: Delivery, time: i64) -> Result<()> {
        self.sending = false;
        let (state, due) = match result {
            Delivery::Accepted => ("accepted", 0),
            Delivery::Uncertain => return Ok(()),
            Delivery::InvalidToken => {
                self.db
                    .execute(
                        "DELETE FROM push_targets WHERE device=?1 AND registration=?2",
                        (attempt.device.as_str(), attempt.registration.as_str()),
                    )
                    .await?;
                ("rejected", 0)
            }
            Delivery::RetryAfter(delay) if attempt.number < 3 => {
                ("pending", time + delay.as_secs() as i64)
            }
            _ => ("rejected", 0),
        };
        self.db.execute(
            "UPDATE push_outbox SET state=?1,due=?2 WHERE device=?3 AND job=?4 AND state='uncertain'",
            (state, due, attempt.device.as_str(), attempt.job)
        ).await?;
        Ok(())
    }
}

pub(super) async fn dispatch(service: &Service, apns: Option<Apns>) -> Result<()> {
    let Some(apns) = apns else {
        return std::future::pending().await;
    };
    let wake = service.store.lock().await.push.wake.clone();
    loop {
        let next = {
            let mut store = service.store.lock().await;
            if store.stopping.is_some() {
                Next::Wait(Duration::from_secs(3600))
            } else {
                store.push.claim(now()?).await?
            }
        };
        match next {
            Next::Wait(delay) => tokio::select! {
                _ = wake.notified() => (),
                _ = tokio::time::sleep(delay) => (),
            },
            Next::Send(attempt) => {
                let outcome = apns
                    .send(&attempt.token, attempt.job, attempt.kind, &attempt.route())
                    .await;
                service
                    .store
                    .lock()
                    .await
                    .push
                    .record(&attempt, outcome, now()?)
                    .await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::gateway::Devices;
    use super::*;
    use meeseeks::ledger::ChatTools;
    use meeseeks::ledger::Ledger;

    const PHONE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MAC: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    async fn setup() -> Result<(Connection, Ledger, Devices, Outbox)> {
        let db = turso::Builder::new_local(":memory:")
            .build()
            .await?
            .connect()?;
        let ledger = Ledger::open(db.clone()).await?;
        let devices = Devices::open(db.clone()).await?;
        devices.pair(PHONE).await?;
        devices.pair(MAC).await?;
        let outbox = Outbox::open(db.clone(), true).await?;
        Ok((db, ledger, devices, outbox))
    }

    async fn start(ledger: &mut Ledger, request: &str) -> Result<i64> {
        ledger.accept(request, "synthetic").await?;
        Ok(ledger.claim().await?.unwrap().id)
    }

    async fn next(queue: &mut Outbox, time: i64) -> Result<Attempt> {
        let Next::Send(item) = queue.claim(time).await? else {
            anyhow::bail!("Expected a ready alert");
        };
        Ok(item)
    }

    #[tokio::test]
    async fn reminder_creation_is_quiet_and_only_the_due_message_alerts() -> Result<()> {
        use meeseeks::ledger::ReminderPoll;
        use meeseeks_device::Agent;
        let (_, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("02")).await?;
        ledger
            .accept_reminder(Agent::Sales, "tea", "/remind in 1m Tea", None, 1000)
            .await?;
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::Delivered
        );
        let alert = next(&mut queue, now()?).await?;
        assert_eq!(
            (&*alert.device, alert.job, alert.kind),
            (PHONE, 2, Alert::Reminder)
        );
        assert_eq!(ledger.get(alert.job).await?.unwrap().agent, Agent::Sales);
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::WaitUntil(None)
        );
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn only_the_due_message_alerts_after_a_chat_action_and_restart() -> Result<()> {
        use meeseeks::ledger::{ReminderAction, ReminderPoll};
        use meeseeks_device::Agent::Sales;

        let (db, mut ledger, _, queue) = setup().await?;
        queue.register(PHONE, Some("02")).await?;
        queue.register(MAC, Some("03")).await?;
        let id = ledger
            .accept_chat(
                Sales,
                "ask",
                "Remind me in 1m",
                Some(PHONE),
                ChatTools::Reminders,
            )
            .await?
            .id;
        ledger.claim_for(Sales).await?;
        ledger
            .apply_reminder(
                id,
                &ReminderAction::Create {
                    when: "in 1m".into(),
                    message: "Tea".into(),
                },
                1000,
            )
            .await?;
        ledger.recover().await?;
        let id = ledger
            .accept_chat(
                Sales,
                "list",
                "What is scheduled?",
                None,
                ChatTools::Reminders,
            )
            .await?
            .id;
        ledger.claim_for(Sales).await?;
        ledger
            .apply_reminder(id, &ReminderAction::List {}, 5000)
            .await?;
        ledger.finish(id, "complete", "Tea").await?;
        let mut queue = Outbox::open(db, true).await?;
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::Delivered
        );
        let mut alerted = Vec::new();
        for _ in 0..2 {
            let alert = next(&mut queue, now()?).await?;
            assert_eq!(alert.kind, Alert::Reminder);
            assert_eq!(ledger.get(alert.job).await?.unwrap().agent, Sales);
            alerted.push(alert.device);
        }
        alerted.sort();
        assert_eq!(alerted, [PHONE, MAC]);
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn only_the_final_review_or_a_handoff_failure_alerts() -> Result<()> {
        use meeseeks::ledger::ChatAccess;
        use meeseeks_device::{Agent, context};
        let (db, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("04")).await?;
        let access = ChatAccess {
            tools: ChatTools::Scripts,
            management: 2,
            context: Some(context::Grant {
                version: 3,
                roster_revision: Some(1),
                capability_revision: None,
                capture_revision: None,
            }),
        };
        for (key, status) in [("first", "complete"), ("second", "failed")] {
            let job = ledger
                .accept_with_access(
                    Agent::Chad,
                    key,
                    "Ask Sales to compare",
                    Some(PHONE),
                    &access,
                )
                .await?;
            ledger.claim().await?;
            let receipt = ledger
                .delegate(
                    job.id,
                    Agent::Sales,
                    "compare",
                    jiff::Timestamp::now().as_millisecond(),
                )
                .await?;
            ledger.finish(job.id, "complete", "Started").await?;
            assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
            ledger.claim_for(Agent::Sales).await?;
            let link = ledger
                .finish_delegation(
                    receipt.peer,
                    status,
                    "Specialist reply",
                    jiff::Timestamp::now().as_millisecond(),
                )
                .await?;
            if let Some(review) = link.review {
                assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
                ledger.claim().await?;
                ledger
                    .finish_delegation(
                        review,
                        "complete",
                        "Reviewed",
                        jiff::Timestamp::now().as_millisecond(),
                    )
                    .await?;
            }
            let alert = next(&mut queue, now()?).await?;
            assert_eq!(
                (alert.job, alert.kind),
                (
                    link.current(),
                    if status == "complete" {
                        Alert::Complete
                    } else {
                        Alert::Failed
                    }
                )
            );
            assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        }
        assert!(matches!(
            Outbox::open(db, true).await?.claim(now()?).await?,
            Next::Wait(_)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn a_scheduled_turn_only_alerts_once_and_after_the_result_is_saved() -> Result<()> {
        use meeseeks::ledger::{ReminderAction, ReminderPoll};
        let (db, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("01")).await?;
        let agent = meeseeks_device::Agent::Sales;
        let id = ledger
            .accept_chat(
                agent,
                "report",
                "Summarize in one minute",
                Some(PHONE),
                ChatTools::Tasks,
            )
            .await?
            .id;
        ledger.claim_for(agent).await?;
        ledger
            .apply_reminder(
                id,
                &ReminderAction::Task {
                    when: "in 1m".into(),
                    message: "Write a brief.".into(),
                    only_if: None,
                },
                1000,
            )
            .await?;
        ledger.finish(id, "complete", "Scheduled").await?;
        assert_eq!(
            ledger.poll_reminders(61_000).await?,
            ReminderPoll::Queued(agent)
        );
        let run = ledger.claim_for(agent).await?.unwrap();
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        ledger
            .finish(run.id, "complete", "Here is the brief.")
            .await?;
        let mut queue = Outbox::open(db, true).await?;
        let alert = next(&mut queue, now()?).await?;
        assert_eq!(
            (&*alert.device, alert.job, alert.kind),
            (PHONE, run.id, Alert::Complete)
        );
        assert_eq!(ledger.get(alert.job).await?.unwrap().agent, agent);
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn only_an_explicit_negative_check_can_suppress_a_result() -> Result<()> {
        use meeseeks::ledger::ReminderAction;
        let agent = meeseeks_device::Agent::Chad;
        for (condition, status, answer, hidden) in [
            (Some("A date changed."), "complete", "NO_UPDATE\n", true),
            (None, "complete", "NO_UPDATE", false),
            (Some("A date changed."), "complete", "A date moved.", false),
            (Some("A date changed."), "failed", "NO_UPDATE", false),
            (
                Some("A date changed."),
                "attention",
                "Check the last run.",
                false,
            ),
        ] {
            let (db, mut ledger, _, queue) = setup().await?;
            queue.register(PHONE, Some("02")).await?;
            let id = ledger
                .accept_chat(agent, "ask", "Watch for changes", None, ChatTools::Tasks)
                .await?
                .id;
            ledger.claim().await?;
            ledger
                .apply_reminder(
                    id,
                    &ReminderAction::Task {
                        when: "every 1m".into(),
                        message: "Read the project notes.".into(),
                        only_if: condition.map(Into::into),
                    },
                    1000,
                )
                .await?;
            ledger.finish(id, "complete", "Scheduled.").await?;
            ledger.poll_reminders(61000).await?;
            let run = ledger.claim().await?.unwrap();
            let task = ledger.task(run.id).await?.unwrap();
            assert_eq!(task.only_if.as_deref(), condition);
            ledger
                .finish_task(run.id, &task, status, answer.into())
                .await?;
            let mut queue = Outbox::open(db.clone(), true).await?;
            let status = ledger.get(run.id).await?.unwrap();
            assert_eq!(status.output, if hidden { "No update." } else { answer });
            let events = ledger.changes(0).await?.changes;
            assert_eq!(
                events.iter().filter(|c| c.hidden).count(),
                usize::from(hidden)
            );
            assert_eq!(events.last().unwrap().hidden, hidden);
            if !hidden {
                assert_eq!(next(&mut queue, now()?).await?.job, run.id);
            }
            assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        }
        Ok(())
    }

    #[tokio::test]
    async fn recovered_internal_reviews_do_not_alert_as_direct_replies() -> Result<()> {
        let (db, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("01")).await?;
        db.execute("INSERT INTO jobs(request,prompt,status,agent) VALUES('sales:3','Review','running','sales')",()).await?;
        ledger.recover().await?;
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn owner_stop_waits_only_for_an_in_flight_alert() -> Result<()> {
        use super::super::{Request, Response, Store, invitations::Invitations, receive, send};
        use meeseeks::memory::Notebook;
        use tokio::net::{UnixListener, UnixStream};

        let (db, ledger, devices, push) = setup().await?;
        push.register(PHONE, Some("01")).await?;
        let dir = tempfile::tempdir_in("/tmp")?;
        let profile = crate::state::Profile::open(&dir.path().canonicalize()?).await?;
        let service = Arc::new(Service {
            scripts: Default::default(),
            hindsight: None,
            indexing: Default::default(),
            endpoint: None,
            store: tokio::sync::Mutex::new(Store {
                roster: profile.registry.snapshot().await?,
                library: super::super::library::Library::open(&profile, None).await?,
                computer: super::super::computer::Computer::open(db.clone()).await?,
                profile,
                workers: Default::default(),
                ledger,
                policies: Default::default(),
                notes: Notebook::open(db.clone()).await?,
                invitations: Invitations::open(db).await?,
                devices,
                push,
                active: Default::default(),
                stopping: None,
            }),
            roster_changed: Default::default(),
            reminders: Notify::new(),
            changed: tokio::sync::watch::channel(()).0,
            device_waiters: tokio::sync::Semaphore::new(super::super::gateway::MAX_WAITERS),
        });
        let path = dir.path().join("core.sock");
        let listener = UnixListener::bind(&path)?;
        let check = async {
            for (request, outcome) in [("one", Delivery::Accepted), ("two", Delivery::Uncertain)] {
                let attempt = {
                    let mut store = service.store.lock().await;
                    let id = start(&mut store.ledger, request).await?;
                    store.ledger.finish(id, "complete", "synthetic").await?;
                    next(&mut store.push, now()?).await?
                };
                assert_eq!(service.handle(Request::Status, None).await?["active"], true);
                let mut owner = UnixStream::connect(&path).await?;
                send(&mut owner, &Request::Stop, 1024).await?;
                let response: Response = receive(&mut owner, 1024).await?;
                assert!(response.unwrap_err().contains("active"));
                {
                    let mut store = service.store.lock().await;
                    store.push.record(&attempt, outcome, now()?).await?;
                }
                assert_eq!(
                    service.handle(Request::Status, None).await?["active"],
                    false
                );
            }
            Ok(())
        };
        tokio::select! {
            result = service.listen(listener) => result,
            result = tokio::time::timeout(Duration::from_secs(5), check) => result?,
        }
    }

    #[tokio::test]
    async fn intentional_stops_and_expired_results_never_send() -> Result<()> {
        let (_, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("01")).await?;
        let queued = ledger.accept("queued", "synthetic").await?;
        assert!(ledger.cancel_queued(queued.id).await?);
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        let running = start(&mut ledger, "running").await?;
        ledger.finish(running, "failed", "synthetic").await?;
        queue.suppress(running).await?;
        assert!(matches!(queue.claim(now()?).await?, Next::Wait(_)));
        let id = start(&mut ledger, "expired").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        assert!(matches!(queue.claim(now()? + 3600).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn only_committed_terminal_jobs_create_alerts() -> Result<()> {
        let (db, mut ledger, devices, mut queue) = setup().await?;
        let now = now()?;
        queue.register(PHONE, Some("abba")).await?;
        queue.register(MAC, Some("bead")).await?;
        let id = start(&mut ledger, "one").await?;
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        db.execute("BEGIN IMMEDIATE", ()).await?;
        ledger.finish(id, "complete", "synthetic").await?;
        db.execute("ROLLBACK", ()).await?;
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        ledger.finish(id, "complete", "synthetic").await?;
        ledger.accept("one", "synthetic").await?;
        devices.revoke(PHONE).await?;
        let first = next(&mut queue, now).await?;
        assert_eq!(
            (&*first.device, first.job, first.kind),
            (MAC, id, Alert::Complete)
        );
        let receiver = meeseeks_device::session::Snapshot {
            paired: true,
            notifications: true,
            alert_scope: Some(meeseeks_device::AlertScope::for_device(MAC)),
            ..Default::default()
        };
        assert!(receiver.accepts_alert(id, &first.route()));
        queue.record(&first, Delivery::Accepted, now).await?;
        ledger
            .react(&meeseeks_device::reactions::Edit {
                operation: Uuid::new_v4().to_string(),
                request: "one".into(),
                side: meeseeks_device::reactions::Side::Chad,
                reaction: Some(meeseeks_device::reactions::Reaction::Up),
            })
            .await?;
        assert_eq!(
            queue.status().await?,
            json!({"configured":true, "registered":1, "alerts":{"accepted":1}})
        );
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        let interrupted = start(&mut ledger, "two").await?;
        ledger.recover().await?;
        let mut reopened = Outbox::open(db.clone(), true).await?;
        let second = next(&mut reopened, now).await?;
        assert_eq!((second.job, second.kind), (interrupted, Alert::Attention));
        // A process exit after dispatch leaves the result unknown.
        let mut reopened = Outbox::open(db.clone(), true).await?;
        assert!(matches!(reopened.claim(now).await?, Next::Wait(_)));
        Ok(())
    }

    #[tokio::test]
    async fn offline_reset_holds_unfinished_work_without_alerts_and_keeps_results() -> Result<()> {
        use crate::state::Profile;
        use meeseeks_device::Agent;

        let dir = tempfile::tempdir()?;
        let home = dir.path().canonicalize()?;
        let (id, running, queued, reminder, task, cursor) = {
            let state = Profile::open(&home).await?;
            let mut ledger = Ledger::open(state.db.clone()).await?;
            let devices = Devices::open(state.db.clone()).await?;
            devices.pair(PHONE).await?;
            let queue = Outbox::open(state.db.clone(), true).await?;
            queue.register(PHONE, Some("abba")).await?;
            let id = start(&mut ledger, "one").await?;
            ledger.finish(id, "complete", "synthetic").await?;
            let schedule = ledger
                .accept_chat(
                    Agent::Chad,
                    "task",
                    "Write later",
                    Some(PHONE),
                    ChatTools::Tasks,
                )
                .await?;
            ledger.claim().await?;
            ledger
                .apply_reminder(
                    schedule.id,
                    &meeseeks::ledger::ReminderAction::Task {
                        when: "in 1m".into(),
                        message: "Write the brief.".into(),
                        only_if: None,
                    },
                    1000,
                )
                .await?;
            ledger.finish(schedule.id, "complete", "Scheduled").await?;
            let running = start(&mut ledger, "two").await?;
            let queued = ledger
                .accept_for(Agent::Sales, "three", "synthetic", None)
                .await?;
            let scheduled = ledger
                .accept_reminder(
                    Agent::Sales,
                    "schedule",
                    "/remind daily 09:00 UTC Review notes",
                    None,
                    0,
                )
                .await?;
            assert_eq!(scheduled.status, "complete");
            ledger.poll_reminders(61_000).await?;
            let run = ledger.recent(1).await?.remove(0);
            assert_eq!(run.status, "queued");
            let cursor = ledger.events(0, 20).await?.last().unwrap().seq;
            (id, running, queued.id, scheduled.id, run.id, cursor)
        };
        {
            let state = Profile::open(&home).await?;
            let mut queue = Outbox::open(state.db.clone(), true).await?;
            assert_eq!(next(&mut queue, now()?).await?.job, id);
        }
        super::super::reset_devices(&home).await?;
        super::super::reset_devices(&home).await?;
        let state = Profile::open(&home).await?;
        let mut ledger = Ledger::open(state.db.clone()).await?;
        assert_eq!(ledger.get(id).await?.unwrap().output, "synthetic");
        for (agent, request, original) in [
            (Agent::Sales, "three", queued),
            (Agent::Chad, "two", running),
        ] {
            let replay = ledger.accept_for(agent, request, "synthetic", None).await?;
            assert_eq!(replay.id, original);
            assert_eq!(replay.status, "attention");
            assert!(!replay.output.is_empty());
            assert!(ledger.claim_for(agent).await?.is_none());
        }
        let changes = ledger.changes(cursor).await?.changes;
        assert_eq!(changes.len(), 3);
        assert_eq!(ledger.get(task).await?.unwrap().status, "attention");
        assert_eq!(ledger.reminder_counts().await?, (0, 2));
        assert!(changes.iter().all(|c| c.job.status == "attention"));
        use meeseeks::ledger::ReminderPoll::WaitUntil;
        let tomorrow = 86_400_000;
        assert_eq!(ledger.poll_reminders(tomorrow).await?, WaitUntil(None));
        let resume = format!("/remind resume {reminder}");
        let receipt = ledger
            .accept_reminder(Agent::Sales, "resume", &resume, None, tomorrow)
            .await?;
        assert_eq!(receipt.status, "complete");
        assert_eq!(
            ledger.poll_reminders(tomorrow).await?,
            WaitUntil(Some(tomorrow + 9 * 3_600_000))
        );
        for table in ["push_targets", "push_outbox"] {
            let mut rows = state.db.query(format!("SELECT 1 FROM {table}"), ()).await?;
            assert!(rows.next().await?.is_none());
        }
        Ok(())
    }

    #[tokio::test]
    async fn token_refresh_rotation_opt_out_and_disable_respect_current_registration() -> Result<()>
    {
        let (db, mut ledger, devices, mut queue) = setup().await?;
        let now = now()?;
        assert!(queue.register(PHONE, Some("invalid")).await.is_err());
        queue.register(PHONE, Some("01")).await?;
        let id = start(&mut ledger, "one").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        let first = next(&mut queue, now).await?;
        queue.register(PHONE, Some("01")).await?;
        queue.record(&first, Delivery::InvalidToken, now).await?;
        let id = start(&mut ledger, "two").await?;
        ledger.finish(id, "failed", "synthetic").await?;
        let fresh = next(&mut queue, now).await?;
        assert_eq!(fresh.kind, Alert::Failed);
        queue.record(&fresh, Delivery::InvalidToken, now).await?;
        let id = start(&mut ledger, "three").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        queue.register(PHONE, Some("BB")).await?;
        let id = start(&mut ledger, "four").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        queue.register(PHONE, Some("cc")).await?;
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        queue.register(MAC, Some("CC")).await?;
        let id = start(&mut ledger, "five").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        queue.register(MAC, None).await?;
        assert!(matches!(queue.claim(now).await?, Next::Wait(_)));
        devices.revoke(PHONE).await?;
        assert!(queue.register(PHONE, Some("22")).await.is_err());
        let disabled = Outbox::open(db, false).await?;
        assert!(disabled.register(MAC, Some("11")).await.is_err());
        disabled.register(MAC, None).await?;
        Ok(())
    }

    #[tokio::test]
    async fn bounded_retries_survive_reopening_but_ambiguous_work_never_replays() -> Result<()> {
        let (db, mut ledger, _, mut queue) = setup().await?;
        queue.register(PHONE, Some("01")).await?;
        let id = start(&mut ledger, "one").await?;
        ledger.finish(id, "complete", "synthetic").await?;
        let retry = Delivery::RetryAfter(Duration::from_secs(60));
        let now = now()?;
        let first = next(&mut queue, now).await?;
        queue.record(&first, retry, now).await?;
        let mut queue = Outbox::open(db, true).await?;
        assert!(matches!(queue.claim(now + 59).await?, Next::Wait(_)));
        for attempt in 1..=2 {
            let due = now + attempt * 60;
            let item = next(&mut queue, due).await?;
            queue.record(&item, retry, due).await?;
        }
        assert!(matches!(queue.claim(now + 180).await?, Next::Wait(_)));
        let id = start(&mut ledger, "two").await?;
        ledger.finish(id, "failed", "synthetic").await?;
        let item = next(&mut queue, now).await?;
        queue.record(&item, Delivery::Uncertain, now).await?;
        assert!(matches!(queue.claim(now + 300).await?, Next::Wait(_)));
        Ok(())
    }
}

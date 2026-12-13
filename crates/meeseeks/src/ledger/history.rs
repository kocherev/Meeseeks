//! Read bounded quotations from completed jobs, without keeping a second transcript.

use super::{Agent, Connection, Ledger};
use anyhow::{Result, ensure};
use meeseeks_device::reminder;
use serde::Serialize;

const MAX_SOURCES: usize = 8;
const MAX_TERMS: usize = 8;
const SNIPPET_BYTES: usize = 768;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOrigin {
    OwnerPrompt,
    AgentReply,
    Review,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct HistorySource {
    pub agent: Agent,
    pub job: i64,
    pub origin: HistoryOrigin,
    pub routine: bool,
    /// UTC Unix seconds when the job was accepted. Older jobs have no known timestamp.
    pub created_at: Option<i64>,
    pub snippet: String,
    pub truncated: bool,
}

pub(super) async fn install(db: &Connection) -> Result<()> {
    // A trigger includes deliveries and script jobs and never dates a migrated row.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS job_times (
            job INTEGER PRIMARY KEY REFERENCES jobs(id), created_at INTEGER NOT NULL
         );
         CREATE TRIGGER IF NOT EXISTS record_job_time AFTER INSERT ON jobs BEGIN
            INSERT INTO job_times(job,created_at) VALUES(NEW.id,unixepoch());
         END;",
    )
    .await?;
    install_history_limits(db).await
}

pub async fn install_history_limits(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_floors (
            agent TEXT PRIMARY KEY NOT NULL, through INTEGER NOT NULL CHECK(through >= 0)
         );
         CREATE TABLE IF NOT EXISTS context_revisions (
            scope TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL CHECK(revision > 0)
         );",
    )
    .await?;
    Ok(())
}

pub async fn context_revision(db: &Connection, agent: Agent) -> Result<i64> {
    let mut rows = db
        .query(
            "SELECT coalesce(sum(revision),0) FROM context_revisions WHERE scope IN (?1,'company')",
            [agent.id()],
        )
        .await?;
    Ok(rows.next().await?.expect("sum returns one row").get(0)?)
}

async fn visible_after(db: &Connection, agent: Agent) -> Result<i64> {
    let row = db
        .query(
            "SELECT through FROM history_floors WHERE agent=?1",
            [agent.id()],
        )
        .await?
        .next()
        .await?;
    Ok(row.map(|r| r.get(0)).transpose()?.unwrap_or(0))
}

pub(super) async fn rotate(db: &Connection, scope: &str) -> Result<()> {
    // Standalone turns and failed turns can reach the model without a completed ledger job.
    db.execute(
        "INSERT INTO context_revisions(scope,revision) VALUES(?1,1)
         ON CONFLICT(scope) DO UPDATE SET revision=context_revisions.revision+1",
        [scope],
    )
    .await?;
    Ok(())
}

pub(crate) async fn withdraw_history(db: &Connection, scope: &str) -> Result<()> {
    rotate(db, scope).await?;
    if db
        .query(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='jobs'",
            (),
        )
        .await?
        .next()
        .await?
        .is_none()
    {
        return Ok(());
    }
    let mut rows = db
        .query(
            "SELECT agent,max(id) FROM jobs WHERE (?1='company' OR agent=?1)
           AND status!='queued' GROUP BY agent",
            [scope],
        )
        .await?;
    let mut limits = Vec::new();
    while let Some(row) = rows.next().await? {
        limits.push((row.get::<String>(0)?.parse()?, row.get::<i64>(1)?));
    }
    drop(rows);
    for (agent, through) in limits {
        advance_history_floor(db, agent, through).await?;
    }
    Ok(())
}

/// Call in the same transaction as the withdrawal. An older retry cannot reopen history.
pub async fn advance_history_floor(db: &Connection, agent: Agent, through: i64) -> Result<()> {
    ensure!(through >= 0, "Invalid history boundary.");
    db.execute(
        "INSERT INTO history_floors(agent,through) VALUES(?1,?2)
         ON CONFLICT(agent) DO UPDATE SET through=excluded.through
         WHERE history_floors.through < excluded.through",
        (agent.id(), through),
    )
    .await?;
    Ok(())
}

impl Ledger {
    pub async fn job_time(&self, id: i64) -> Result<Option<i64>> {
        let row = self
            .db
            .query("SELECT created_at FROM job_times WHERE job=?1", [id])
            .await?
            .next()
            .await?;
        Ok(row.map(|r| r.get(0)).transpose()?)
    }

    pub async fn context_revision(&self, agent: Agent) -> Result<i64> {
        context_revision(&self.db, agent).await
    }

    pub async fn history_floor(&self, agent: Agent) -> Result<i64> {
        visible_after(&self.db, agent).await
    }

    /// Bind the agent and exclusive upper bound to the authenticated turn.
    pub async fn search_history(
        &self,
        agent: Agent,
        before: i64,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistorySource>> {
        HistoryQuery::search(query, limit)?
            .run(&self.db, agent, before)
            .await
    }

    /// Read visible message prefixes with the same bounds as search.
    pub async fn history_job(
        &self,
        agent: Agent,
        before: i64,
        job: i64,
    ) -> Result<Vec<HistorySource>> {
        HistoryQuery::read(job)?.run(&self.db, agent, before).await
    }
}

/// The caller supplies an authenticated agent and upper bound only at execution.
pub struct HistoryQuery {
    job: Option<i64>,
    terms: Vec<String>,
    limit: usize,
}

impl HistoryQuery {
    pub fn search(query: &str, limit: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_SOURCES).contains(&limit),
            "Request one to eight sources."
        );
        ensure!(
            query.len() <= 256 && !query.chars().any(char::is_control),
            "Use a short single-line query."
        );
        let mut terms: Vec<_> = words(query).map(str::to_lowercase).collect();
        terms.sort_unstable();
        terms.dedup();
        ensure!(
            (1..=MAX_TERMS).contains(&terms.len()),
            "Search for one to eight words."
        );
        Ok(Self {
            job: None,
            terms,
            limit,
        })
    }

    pub fn read(job: i64) -> Result<Self> {
        ensure!(job > 0, "Invalid job.");
        Ok(Self {
            job: Some(job),
            terms: Vec::new(),
            limit: 2,
        })
    }

    pub async fn run(
        self,
        db: &Connection,
        agent: Agent,
        before: i64,
    ) -> Result<Vec<HistorySource>> {
        ensure!(before > 0, "Invalid current job.");
        let Self { job, terms, limit } = self;
        let first = job.unwrap_or(1);
        let last = job.unwrap_or(before - 1).min(before - 1);
        // A review quotes a specialist in its internal prompt. Select only the
        // published answer and apply withdrawals to the original owner request.
        let mut rows = db.query(
            "SELECT j.id,t.created_at,
                CASE WHEN d.review IS NULL AND j.request NOT GLOB 'reminder:*' THEN j.prompt END,
                j.output,d.source
             FROM jobs j LEFT JOIN job_times t ON t.job=j.id
             LEFT JOIN delegations d ON d.review=j.id
             WHERE j.agent=?1 AND j.status='complete' AND j.id BETWEEN ?2 AND ?3
               AND COALESCE(d.source,j.id) > COALESCE((SELECT through FROM history_floors WHERE agent=?1),0)
               AND j.image IS NULL AND j.request NOT GLOB 'sales:*'
               AND (j.request NOT GLOB 'delegation:*' OR (
                    j.request='delegation:review:' || d.source AND
                    EXISTS(SELECT 1 FROM jobs s WHERE s.id=d.source AND s.agent=j.agent AND s.status='complete')))
               AND NOT EXISTS(SELECT 1 FROM jobs child WHERE child.request='sales:' || j.id)
               AND NOT EXISTS(SELECT 1 FROM quiet_runs WHERE run=j.id)
               AND NOT EXISTS(SELECT 1 FROM lookup_jobs WHERE job=j.id)
               AND NOT EXISTS(SELECT 1 FROM hidden_sources WHERE job=j.id OR job=d.source)
             ORDER BY j.id DESC",
            (agent.id(), first, last),
        ).await?;
        // The existing agent queue index gives newest first. Keep only limited fallback
        // results so frequent routine messages cannot displace an interactive decision.
        let mut chat = Vec::new();
        let mut routines = Vec::new();
        let mut scanned = 0usize;
        while let Some(row) = rows.next().await? {
            // A long search shares Core's runtime with interactive messages.
            if scanned >= 256 * 1024 {
                tokio::task::yield_now().await;
                scanned = 0;
            }
            let prompt: Option<String> = row.get(2)?;
            if prompt.as_deref().is_some_and(|s| !reminder::chat(s)) {
                continue;
            }
            let review = row.get::<Option<i64>>(4)?.is_some();
            let routine = prompt.is_none() && !review;
            let results = if routine { &mut routines } else { &mut chat };
            if results.len() == limit {
                continue;
            }
            let output: String = row.get(3)?;
            scanned += prompt.as_ref().map_or(0, String::len) + output.len();
            let reply = if review {
                HistoryOrigin::Review
            } else {
                HistoryOrigin::AgentReply
            };
            for (origin, text) in [
                (
                    HistoryOrigin::OwnerPrompt,
                    prompt.as_deref().unwrap_or_default(),
                ),
                (reply, output.as_str()),
            ] {
                if let Some(snippet) = excerpt(text, &terms) {
                    results.push(HistorySource {
                        agent,
                        job: row.get(0)?,
                        origin,
                        routine,
                        created_at: row.get(1)?,
                        snippet: snippet.to_owned(),
                        truncated: snippet.len() != text.len(),
                    });
                    if results.len() == limit {
                        break;
                    }
                }
            }
            if chat.len() == limit {
                break;
            }
        }
        chat.extend(routines.into_iter().take(limit - chat.len()));
        Ok(chat)
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

fn excerpt<'a>(text: &'a str, terms: &[String]) -> Option<&'a str> {
    // A pasted image URL can carry the same payload as an attachment.
    let embedded = text.contains(':')
        && text
            .as_bytes()
            .windows(b"data:image/".len())
            .any(|p| p.eq_ignore_ascii_case(b"data:image/"));
    if text.trim().is_empty() || embedded {
        return None;
    }
    if terms.is_empty() {
        return Some(&text[..text.floor_char_boundary(SNIPPET_BYTES)]);
    }
    let mut positions = [None; MAX_TERMS];
    for word in words(text).filter(|w| w.len() <= SNIPPET_BYTES) {
        let folded = (!word.is_ascii()).then(|| word.to_lowercase());
        let candidate = folded.as_deref().unwrap_or(word);
        let Some(i) = terms
            .iter()
            .position(|term| term.eq_ignore_ascii_case(candidate))
        else {
            continue;
        };
        let range = text.substr_range(word)?;
        positions[i] = Some(range.start);
        // None sorts first until every search word has appeared in this same message.
        let Some(&Some(first)) = positions[..terms.len()].iter().min() else {
            continue;
        };
        let Some(spare) = SNIPPET_BYTES.checked_sub(range.end - first) else {
            continue;
        };
        let start = first
            .saturating_sub(spare / 2)
            .min(text.len().saturating_sub(SNIPPET_BYTES));
        let start = text.ceil_char_boundary(start);
        let end = text.floor_char_boundary(start + SNIPPET_BYTES);
        return Some(&text[start..end]);
    }
    None
}

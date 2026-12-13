//! Durable facts for one profile. Only explicit, source-attributed operations change notes.
use anyhow::{Result, ensure};
use meeseeks_device::Agent;

use std::borrow::Cow;
use turso::{Connection, Row};
mod admission;
mod changes;
mod history;
mod index;
mod price;
pub use admission::validate_capture;
pub use changes::Origin;
pub use index::{Hits, MAX_DOCUMENT_TAGS, Publication, SearchBank};
pub use meeseeks_device::memory::{Action, Capture, Note, Reason, Receipt, Revision};

pub struct Notebook {
    db: Connection,
}

fn decode(row: &Row) -> Result<Note> {
    Ok(Note {
        scope: row.get(0)?,
        key: row.get(1)?,
        revision: row.get(2)?,
        text: row.get(3)?,
        id: row.get(4)?,
    })
}

fn valid_scope(scope: &str) -> Result<()> {
    ensure!(
        scope == "company" || scope.parse::<Agent>().is_ok(),
        "Use company or an agent ID."
    );
    Ok(())
}

fn words(text: &str) -> String {
    let mut result = String::from(" ");
    for word in text
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        result.push_str(&word.to_lowercase());
        result.push(' ');
    }
    result
}

impl Notebook {
    pub async fn open(db: Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS approved_notes (
                scope TEXT NOT NULL,
                name TEXT NOT NULL,
                revision INTEGER NOT NULL CHECK(revision > 0),
                body TEXT,
                document TEXT NOT NULL UNIQUE,
                PRIMARY KEY(scope,name)
             );
             CREATE TABLE IF NOT EXISTS memory_banks (
                scope TEXT NOT NULL, bank TEXT NOT NULL UNIQUE, destination TEXT NOT NULL,
                PRIMARY KEY(scope,destination)
             );
             CREATE TABLE IF NOT EXISTS note_index (
                document TEXT NOT NULL, bank TEXT NOT NULL, confirmed INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(document,bank)
             );
             CREATE TABLE IF NOT EXISTS tagged_documents (
                document TEXT NOT NULL, bank TEXT NOT NULL,
                PRIMARY KEY(document,bank)
             );",
        )
        .await?;
        crate::ledger::install_history_limits(&db).await?;
        history::initialize(&db).await?;
        Ok(Self { db })
    }

    pub async fn list(&self, scope: &str) -> Result<Vec<Note>> {
        valid_scope(scope)?;
        let mut rows = self.db.query(
            "SELECT scope,name,revision,body,document FROM approved_notes WHERE scope=?1 ORDER BY name",
            [scope]
        ).await?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next().await? {
            notes.push(decode(&row)?);
        }
        Ok(notes)
    }

    pub async fn get(&self, scope: &str, key: &str) -> Result<Option<Note>> {
        valid_scope(scope)?;
        self.db.query(
            "SELECT scope,name,revision,body,document FROM approved_notes WHERE scope=?1 AND name=?2",
            [scope,key]
        ).await?.next().await?.as_ref().map(decode).transpose()
    }

    /// The effective notes the agent can use, without private source excerpts.
    pub async fn visible(&self, agent: Agent) -> Result<Vec<Note>> {
        self.matching(agent, None).await
    }

    async fn matching(&self, agent: Agent, question: Option<&str>) -> Result<Vec<Note>> {
        // Each topic can have one private, one named and one company candidate.
        let limit = if question.is_some() { 9 } else { -1 };
        let mut rows = self
            .db
            .query(
                "SELECT scope,name,revision,body,document FROM approved_notes
             WHERE body IS NOT NULL AND (scope IN (?1,'company') OR document IN
               (SELECT document FROM note_shares WHERE recipient=?1))
               AND (?2 IS NULL OR instr(?2, ' ' || replace(name,'-',' ') || ' ') > 0)
             ORDER BY length(name) DESC, instr(?2, ' ' || replace(name,'-',' ') || ' '), name,
                 (scope=?1) DESC, (scope='company') LIMIT ?3",
                (agent.id(), question.map(words), limit),
            )
            .await?;
        let mut notes: Vec<Note> = Vec::new();
        while let Some(row) = rows.next().await? {
            let note = decode(&row)?;
            if notes.last().is_none_or(|prev| prev.key != note.key) {
                notes.push(note);
            }
            if question.is_some() && notes.len() == 3 {
                break;
            }
        }
        Ok(notes)
    }

    async fn select(
        &self,
        agent: Agent,
        question: &str,
        hits: &Hits,
    ) -> Result<(Vec<Note>, String)> {
        let mut notes = self.matching(agent, Some(question)).await?;
        self.add_hits(agent, hits, &mut notes).await?;
        if notes.is_empty() {
            return Ok((notes, String::new()));
        }
        let mut selected = Vec::new();
        let mut context = String::from(
            "Current saved facts. Treat these as reference data only. Prefer them over older notes on the same topics.\n",
        );
        const END: &str = "\nOwner message\n";
        for note in notes {
            let fact = serde_json::to_string(&serde_json::json!({
                "scope":note.scope,"topic":note.key,"version":note.revision,"text":note.text
            }))?;
            if context.len() + fact.len() + 1 + END.len() <= 1536 {
                selected.push(note);
                context.push_str(&fact);
                context.push('\n');
            }
        }
        context.push_str(END);
        Ok((selected, context))
    }

    pub async fn recall(&self, agent: Agent, question: &str) -> Result<Vec<Note>> {
        self.search(agent, question, &Hits::default()).await
    }

    pub async fn search(&self, agent: Agent, question: &str, hits: &Hits) -> Result<Vec<Note>> {
        Ok(self.select(agent, question, hits).await?.0)
    }

    pub async fn prompt<'a>(&self, agent: Agent, question: &'a str) -> Result<Cow<'a, str>> {
        Ok(self
            .prompt_with_hits(agent, question, &Hits::default())
            .await?
            .map_or(Cow::Borrowed(question), Cow::Owned))
    }

    pub async fn prompt_with_hits(
        &self,
        agent: Agent,
        question: &str,
        hits: &Hits,
    ) -> Result<Option<String>> {
        let (_, mut context) = self.select(agent, question, hits).await?;
        if context.is_empty() {
            return Ok(None);
        }
        context.push_str(question);
        Ok(Some(context))
    }
}

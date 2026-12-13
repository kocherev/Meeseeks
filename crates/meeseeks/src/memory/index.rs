//! Remote search can rank document IDs. Only the local owner approves the text.
use super::{Agent, Note, Notebook, decode, history, valid_scope};
use anyhow::{Context, Result, ensure};
use uuid::Uuid;

/// A full list of UUIDs and a 512-byte escaped query fit in one private gate request.
pub const MAX_DOCUMENT_TAGS: usize = 64;

pub struct Publication {
    pub bank: String,
    pub document: String,
    pub text: String,
    pub indexed: bool,
    pub tagged: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SearchBank {
    pub id: String,
    /// An empty list keeps legacy ranking. Never send a partial list.
    pub tags: Vec<String>,
}

#[derive(Default)]
pub struct Hits {
    pub destination: String,
    pub agent: Vec<String>,
    pub company: Vec<String>,
}

async fn reserve(tx: &turso::Connection, scope: &str, destination: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO memory_banks(scope, bank, destination) VALUES(?1,?2,?3)",
        (scope, format!("m-{}-{scope}", Uuid::new_v4()), destination),
    )
    .await?;
    Ok(())
}

impl Notebook {
    /// Reserve identities for an operator's allowlist. No document is approved or sent.
    pub async fn reserve_banks(&mut self, destination: &str) -> Result<Vec<String>> {
        self.reserve_agent_banks(destination, &Agent::ALL).await
    }

    pub async fn reserve_agent_banks(
        &mut self,
        destination: &str,
        agents: &[Agent],
    ) -> Result<Vec<String>> {
        ensure!(!destination.is_empty(), "Missing memory destination.");
        let tx = self.db.unchecked_transaction().await?;
        let mut ids = Vec::new();
        for scope in agents.iter().map(Agent::id).chain(["company"]) {
            reserve(&tx, scope, destination).await?;
            let row = tx
                .query(
                    "SELECT bank FROM memory_banks WHERE scope=?1 AND destination=?2",
                    (scope, destination),
                )
                .await?
                .next()
                .await?
                .context("Missing memory bank.")?;
            ids.push(row.get(0)?);
        }
        tx.commit().await?;
        Ok(ids)
    }

    /// Record the exact revision before sending it. A lost response leaves it unconfirmed.
    pub async fn approve_index(
        &mut self,
        scope: &str,
        key: &str,
        revision: i64,
        destination: &str,
    ) -> Result<Publication> {
        valid_scope(scope)?;
        let note = self
            .get(scope, key)
            .await?
            .filter(|n| n.revision == revision)
            .context("Check the current note version before indexing.")?;
        let text = note.text.context("Retired notes cannot be indexed.")?;
        history::write(&mut self.db, async |tx| {
            reserve(tx, scope, destination).await?;
            tx.execute(
                "INSERT OR IGNORE INTO note_index(document,bank,confirmed)
             SELECT ?1,bank,0 FROM memory_banks WHERE scope=?2 AND destination=?3",
                (note.id.as_str(), scope, destination),
            )
            .await?;
            let row = tx
                .query(
                    "SELECT b.bank,i.confirmed,t.document IS NOT NULL FROM approved_notes n
             JOIN memory_banks b ON b.scope=n.scope
             JOIN note_index i ON n.document=i.document AND i.bank=b.bank
             LEFT JOIN tagged_documents t ON t.document=i.document AND t.bank=i.bank
             WHERE n.document=?1 AND b.destination=?2",
                    (note.id.as_str(), destination),
                )
                .await?
                .next()
                .await?
                .context("Note changed before indexing.")?;
            let bank = row.get(0)?;
            let indexed = row.get::<i64>(1)? == 1;
            Ok(Publication {
                bank,
                document: note.id,
                text,
                indexed,
                tagged: row.get::<i64>(2)? == 1,
            })
        })
        .await
    }

    pub async fn confirm_index(&mut self, item: &Publication) -> Result<()> {
        history::write(&mut self.db, async |tx| {
            let changed = tx
                .execute(
                    "UPDATE note_index SET confirmed=1 WHERE document=?1 AND bank=?2
                 AND EXISTS (SELECT 1 FROM approved_notes n JOIN memory_banks b ON n.scope=b.scope
                             WHERE n.document=?1 AND b.bank=?2 AND n.body=?3)",
                    (
                        item.document.as_str(),
                        item.bank.as_str(),
                        item.text.as_str(),
                    ),
                )
                .await?;
            ensure!(
                changed == 1,
                "The note changed during indexing. The earlier version may remain in Hindsight."
            );
            // An older gate can acknowledge the same document without supporting tags.
            let sql = if item.tagged {
                "INSERT OR IGNORE INTO tagged_documents(document,bank) VALUES(?1,?2)"
            } else {
                "DELETE FROM tagged_documents WHERE document=?1 AND bank=?2"
            };
            tx.execute(sql, (item.document.as_str(), item.bank.as_str()))
                .await?;
            Ok(())
        })
        .await
    }

    pub async fn banks(&self, agent: Agent, destination: &str) -> Result<[Option<String>; 2]> {
        Ok(self
            .search_banks(agent, destination)
            .await?
            .map(|bank| bank.map(|b| b.id)))
    }

    pub async fn search_banks(
        &self,
        agent: Agent,
        destination: &str,
    ) -> Result<[Option<SearchBank>; 2]> {
        let mut banks = [None, None];
        for (slot, scope) in banks.iter_mut().zip([agent.id(), "company"]) {
            let mut rows = self
                .db
                .query(
                    "SELECT b.bank,n.document,t.document IS NOT NULL FROM memory_banks b
                 JOIN approved_notes n ON n.scope=b.scope
                 JOIN note_index i ON i.document=n.document AND i.bank=b.bank
                 LEFT JOIN tagged_documents t ON t.document=i.document AND t.bank=i.bank
                 WHERE b.scope=?3 AND b.destination=?2 AND n.body IS NOT NULL AND i.confirmed=1
                   AND (n.scope=?1 OR (NOT EXISTS (
                     SELECT 1 FROM approved_notes a
                     WHERE a.scope=?1 AND a.name=n.name AND a.body IS NOT NULL)
                     AND NOT EXISTS (
                       SELECT 1 FROM note_shares s WHERE s.recipient=?1 AND s.name=n.name)))
                 LIMIT ?4",
                    (agent.id(), destination, scope, MAX_DOCUMENT_TAGS as i64 + 1),
                )
                .await?;
            while let Some(row) = rows.next().await? {
                let bank = match slot {
                    Some(bank) => bank,
                    None => slot.insert(SearchBank {
                        id: row.get(0)?,
                        tags: Vec::new(),
                    }),
                };
                if bank.tags.len() == MAX_DOCUMENT_TAGS || row.get::<i64>(2)? == 0 {
                    bank.tags.clear();
                    break;
                }
                bank.tags.push(row.get(1)?);
            }
        }
        Ok(banks)
    }

    pub(super) async fn add_hits(
        &self,
        agent: Agent,
        hits: &Hits,
        notes: &mut Vec<Note>,
    ) -> Result<()> {
        let slots = 3 - notes.len();
        if slots == 0 || hits.agent.is_empty() && hits.company.is_empty() {
            return Ok(());
        }
        let mut ranked: Vec<(usize, Note)> = Vec::new();
        for (scope, ids) in [(agent.id(), &hits.agent), ("company", &hits.company)] {
            if ids.is_empty() {
                continue;
            }
            // Resolve the bounded page in rank order with one query per bank.
            let mut rows = self
                .db
                .query(
                    "SELECT n.scope,n.name,n.revision,n.body,n.document
                 FROM json_each(?2) h JOIN approved_notes n ON n.document=h.value
                 JOIN note_index i ON i.document=n.document
                 JOIN memory_banks b ON b.bank=i.bank AND n.scope=b.scope
                 WHERE b.destination=?4 AND n.scope=?1 AND n.body IS NOT NULL AND i.confirmed=1
                   AND (n.scope=?3 OR (NOT EXISTS (
                     SELECT 1 FROM approved_notes a
                     WHERE a.scope=?3 AND a.name=n.name AND a.body IS NOT NULL)
                     AND NOT EXISTS (
                       SELECT 1 FROM note_shares s WHERE s.recipient=?3 AND s.name=n.name)))
                 ORDER BY h.key",
                    (
                        scope,
                        serde_json::to_string(ids)?,
                        agent.id(),
                        hits.destination.as_str(),
                    ),
                )
                .await?;
            let mut rank = 0;
            while let Some(row) = rows.next().await? {
                let note = decode(&row)?;
                if notes.iter().any(|n| n.key == note.key)
                    || ranked.iter().any(|(_, n)| n.key == note.key)
                {
                    continue;
                }
                ranked.push((rank, note));
                rank += 1;
                if rank == slots {
                    break;
                }
            }
        }
        // The two searches rank independently. Alternate eligible notes so one bot's
        // private results cannot fill all three slots before we check shared facts.
        ranked.sort_by_key(|(rank, _)| *rank);
        notes.extend(ranked.into_iter().take(slots).map(|(_, note)| note));
        Ok(())
    }
}

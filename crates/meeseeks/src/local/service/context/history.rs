//! A model can ask for evidence. Only Core determines whose history and how far back.
use super::*;
use meeseeks::ledger::HistoryQuery;
use meeseeks_device::context::HISTORY;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Search { query: String, limit: Option<usize> },
    Read { job: i64 },
}

impl Request {
    fn parse(args: &Value) -> Result<HistoryQuery> {
        match Self::deserialize(args)? {
            Self::Read { job } => HistoryQuery::read(job),
            Self::Search { query, limit } => {
                let limit = limit.unwrap_or(3);
                ensure!(limit <= 4, "Request up to four excerpts.");
                HistoryQuery::search(&query, limit)
            }
        }
    }
}

impl Service {
    pub(in crate::local::service) async fn history_tool(
        &self,
        thread: &str,
        turn: &str,
        args: &Value,
    ) -> Result<Value> {
        let query = Request::parse(args)?;
        let (job, reader) = {
            let mut store = self.store.lock().await;
            ensure!(store.stopping.is_none(), "Service is stopping.");
            let (job, grant) = store.context_turn(thread, turn).await?;
            ensure!(
                grant.version >= HISTORY,
                "Earlier messages are unavailable for this request."
            );
            let active = store
                .active
                .get_mut(&job.agent)
                .context("Missing active chat.")?;
            ensure!(active.history_reads < 4, "Lookup limit reached.");
            active.history_reads += 1;
            (job, store.profile.history_reader()?)
        };
        // Do not block cancellation or a change to memory while scanning an older conversation.
        let sources = timeout(
            Duration::from_secs(2),
            query.run(&reader, job.agent, job.id),
        )
        .await??;
        let mut store = self.store.lock().await;
        let (current, grant) = store.context_turn(thread, turn).await?;
        ensure!(
            current.id == job.id && current.agent == job.agent && grant.version >= HISTORY,
            "This chat changed."
        );
        let sources: Vec<_> = sources
            .into_iter()
            .map(|source| {
                let mut item = json!(source);
                item["date_utc"] = json!(
                    source
                        .created_at
                        .and_then(|v| jiff::Timestamp::from_second(v).ok())
                        .map(|t| t.to_string())
                );
                item
            })
            .collect();
        let page = json!({"sources":sources});
        Ok(json!({"ok":true,"message":page.to_string()}))
    }
}

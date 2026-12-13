//! Diagnostics for one accepted turn. Only cumulative counters cross the turn boundary.

use std::collections::HashSet;
use std::fmt;

use serde_json::Value;

use crate::codex::Tokens;

const MAX_COMPACTIONS: usize = 64;

impl Tokens {
    fn read(value: &Value) -> Option<Self> {
        let input = value["inputTokens"].as_u64()?;
        let cached = value["cachedInputTokens"].as_u64()?;
        let output = value["outputTokens"].as_u64()?;
        // Codex can put a context estimate in totalTokens with all three counters zero.
        (cached <= input && (input > 0 || output > 0)).then_some(Self {
            input,
            cached,
            output,
        })
    }

    fn since(self, before: Self) -> Option<Self> {
        let input = self.input.checked_sub(before.input)?;
        let cached = self.cached.checked_sub(before.cached)?;
        let output = self.output.checked_sub(before.output)?;
        (cached <= input).then_some(Self {
            input,
            cached,
            output,
        })
    }
}

impl fmt::Display for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} tokens in ({} cached) · {} out",
            self.input, self.cached, self.output
        )
    }
}

#[derive(Default)]
pub(super) struct Usage {
    start: Option<Tokens>,
    total: Option<Tokens>,
    last: Option<Tokens>,
    compactions: HashSet<String>,
}

impl Usage {
    pub fn new(start: Option<Tokens>) -> Self {
        Self {
            start,
            ..Self::default()
        }
    }

    pub fn update(&mut self, event: &Value) {
        let params = &event["params"];
        match event["method"].as_str() {
            Some("item/completed") => self.completed(&params["item"]),
            Some("thread/tokenUsage/updated") => {
                let usage = &params["tokenUsage"];
                let previous = self.total.or(self.start);
                self.total = Tokens::read(&usage["total"]);
                if let Some(before) = previous {
                    match self.total.and_then(|n| n.since(before)) {
                        Some(delta) if delta.input == 0 && delta.output == 0 => return,
                        Some(_) => (),
                        None => self.start = None,
                    }
                }
                self.last = Tokens::read(&usage["last"]);
            }
            _ => (),
        }
    }

    fn completed(&mut self, item: &Value) {
        if self.compactions.len() < MAX_COMPACTIONS
            && item["type"] == "contextCompaction"
            && let Some(id) = item["id"].as_str()
            && (1..=128).contains(&id.len())
        {
            self.compactions.insert(id.to_owned());
        }
    }

    fn restore_completions(&mut self, turn: &Value) {
        if turn["status"] == "completed"
            && let Some(items) = turn["items"].as_array()
            && items.len() > self.compactions.len()
        {
            // History can synthesize new IDs for the same live compactions.
            let mut saved = Self::default();
            for item in items {
                saved.completed(item);
            }
            if saved.compactions.len() > self.compactions.len() {
                self.compactions = saved.compactions;
            }
        }
    }

    pub fn report(mut self, turn: &Value) -> Option<Tokens> {
        self.restore_completions(turn);
        eprintln!("{self}");
        self.total
    }

    pub fn report_recovered(mut self, turn: &Value) {
        // A gap can hide the final usage update. A partial total would inflate the next turn.
        self.total = None;
        let _ = self.report(turn);
    }
}

impl fmt::Display for Usage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self
            .total
            .zip(self.start)
            .and_then(|(end, start)| end.since(start))
        {
            Some(delta) if delta.input > 0 || delta.output > 0 => {
                write!(f, "Reported turn · {delta}")?
            }
            _ => {
                write!(f, "Turn usage unavailable")?;
                if let Some(last) = self.last {
                    write!(f, " · last reported · {last}")?;
                }
            }
        }
        match self.compactions.len() {
            0 => Ok(()),
            1 => write!(f, " · 1 compaction"),
            MAX_COMPACTIONS => write!(f, " · {MAX_COMPACTIONS}+ compactions"),
            count => write!(f, " · {count} compactions"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(input: i64, cached: i64, output: i64) -> Value {
        json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{
            "inputTokens":input,"cachedInputTokens":cached,"outputTokens":output
        }}}})
    }

    #[test]
    fn resume_learns_a_baseline_and_a_missing_report_clears_it() {
        let mut resumed = Usage::new(None);
        resumed.update(&snapshot(100, 80, 4));
        assert_eq!(resumed.to_string(), "Turn usage unavailable");
        let mut next = Usage::new(resumed.report(&Value::Null));
        next.update(&snapshot(104, 82, 6));
        next.update(&snapshot(104, 82, 6));
        assert_eq!(
            next.to_string(),
            "Reported turn · 4 tokens in (2 cached) · 2 out"
        );
        let missing = Usage::new(next.report(&Value::Null));
        assert!(missing.report(&Value::Null).is_none());
    }

    #[test]
    fn impossible_or_reset_counters_cannot_become_a_turn_total() {
        for invalid in [
            snapshot(-1, 0, 0),
            snapshot(0, 0, 0),
            snapshot(10, 11, 6),
            snapshot(9, 4, 6),
            snapshot(11, 3, 6),
            snapshot(11, 4, 5),
            snapshot(11, 6, 6),
        ] {
            let mut usage = Usage::new(Some(Tokens::default()));
            usage.update(&snapshot(10, 4, 6));
            usage.update(&invalid);
            usage.update(&snapshot(12, 5, 7));
            assert_eq!(usage.to_string(), "Turn usage unavailable", "{invalid}");
        }
    }

    #[test]
    fn history_can_assign_new_ids_to_compactions_already_seen_in_the_stream() {
        let mut usage = Usage::new(None);
        usage.completed(&json!({"type":"contextCompaction","id":"stream"}));
        usage.restore_completions(&json!({"status":"completed","items":[
            {"type":"contextCompaction","id":"reconstructed"},
            {"type":"contextCompaction","id":"additional"}
        ]}));
        assert_eq!(usage.to_string(), "Turn usage unavailable · 2 compactions");
    }

    #[test]
    fn only_bounded_completed_compaction_ids_count() {
        let mut usage = Usage::new(None);
        let event = |method, id: &str| {
            json!({"method":method,"params":{
                "item":{"type":"contextCompaction","id":id}
            }})
        };
        usage.update(&event("item/started", "unfinished"));
        usage.update(&event("item/completed", ""));
        usage.update(&event("item/completed", &"x".repeat(129)));
        assert_eq!(usage.to_string(), "Turn usage unavailable");
        for i in 0..100 {
            usage.update(&event("item/completed", &i.to_string()));
        }
        assert_eq!(usage.compactions.len(), MAX_COMPACTIONS);
        assert_eq!(
            usage.to_string(),
            "Turn usage unavailable · 64+ compactions"
        );
    }
}

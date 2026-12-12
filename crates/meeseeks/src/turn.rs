use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tokio::time::{Instant, sleep_until, timeout};

use crate::codex::{Codex, timing};

const CHECK_AFTER: Duration = Duration::from_secs(8);
const SILENCE: Duration = Duration::from_secs(45);
const RETRY_WAIT: Duration = Duration::from_secs(90);
const STOP_WAIT: Duration = Duration::from_secs(10);

pub enum Outcome {
    Done,
    Stalled,
    Interrupted,
}

struct Wait {
    check: Instant,
    stop: Instant,
    retrying: bool,
}

impl Wait {
    fn new(now: Instant) -> Self {
        Self {
            check: now + CHECK_AFTER,
            stop: now + SILENCE,
            retrying: false,
        }
    }

    fn retry(&mut self, now: Instant) {
        // Allow server-directed backoff once per gap. Repeated notices cannot defer the stop.
        if !self.retrying {
            self.stop = now + RETRY_WAIT;
            self.retrying = true;
        }
    }
}

pub async fn reply(
    codex: &mut Codex,
    thread: &str,
    text: &str,
    mut out: impl Write,
) -> Result<Outcome> {
    let turn = tokio::select! {
        result = codex.start_turn(thread, text) => result?,
        _ = tokio::signal::ctrl_c() => bail!("Stopped while waiting for Codex to accept the message."),
    };
    let accepted = Instant::now();
    let mut wait = Wait::new(accepted);
    let mut probe = None;
    let mut stopping = None;
    let mut stalled = false;
    let mut reply = Reply::default();
    loop {
        let msg = tokio::select! {
            biased;
            _ = tokio::signal::ctrl_c() => {
                ensure!(stopping.is_none(), "Stopped before Codex confirmed the interruption.");
                None
            }
            _ = sleep_until(wait.stop) => {
                ensure!(stopping.is_none(), "Codex did not confirm the interruption. Turn outcome unknown.");
                eprintln!("\nNo reply progress. Stopping this turn…");
                stalled = true;
                None
            }
            _ = sleep_until(wait.check), if stopping.is_none() => {
                wait.check = Instant::now() + Duration::from_secs(20);
                eprintln!("\nWaiting for {}. Ctrl+C stops this turn.", if wait.retrying { "Codex to retry" } else { "reply text" });
                if probe.is_none() && reply.item.is_none() {
                    probe = Some(timeout(Duration::from_secs(2), codex.latest_turn(thread))
                        .await.context("Codex did not accept a status check.")??);
                }
                continue;
            }
            result = codex.event() => Some(result?),
        };
        let Some(msg) = msg else {
            wait.stop = Instant::now() + STOP_WAIT;
            stopping = Some(
                tokio::time::timeout_at(wait.stop, codex.interrupt(thread, &turn))
                    .await
                    .context("Could not request interruption.")??,
            );
            continue;
        };
        if let Some(id) = msg["id"].as_u64() {
            if stopping == Some(id) && msg.get("error").is_some() {
                bail!("Codex could not confirm the interruption.");
            }
            if probe == Some(id) {
                probe = None;
                let saved = &msg["result"]["data"][0];
                if stopping.is_none() && reply.restore(&mut out, &turn, saved)? {
                    writeln!(out)?;
                    timing("accepted to recovered reply", accepted);
                    eprintln!("Recovered the completed reply from Codex.");
                    return Ok(Outcome::Done);
                }
                if saved["id"] == turn && saved["status"] == "inProgress" {
                    eprintln!("Codex reports this turn is still running.");
                }
            }
            continue;
        }
        let params = &msg["params"];
        if params["threadId"] != thread {
            continue;
        }
        if msg["method"] == "turn/completed" && params["turn"]["id"] == turn {
            timing("accepted to completion", accepted);
            return reply.finish(&mut out, &params["turn"], stalled);
        }
        if params["turnId"] != turn {
            continue;
        }
        if msg["method"] == "error" && params["willRetry"] == true && stopping.is_none() {
            wait.retry(Instant::now());
            timing("accepted to retry notice", accepted);
            eprintln!("Codex is retrying…");
            continue;
        }
        let first = reply.item.is_none();
        if reply.update(&mut out, &msg)? && stopping.is_none() {
            if first {
                timing("accepted to first text", accepted);
            }
            wait = Wait::new(Instant::now());
        }
    }
}

#[derive(Default)]
struct Reply {
    item: Option<String>,
    shown: String,
    tokens: Value,
}

impl Reply {
    fn finish(&mut self, out: &mut impl Write, turn: &Value, stalled: bool) -> Result<Outcome> {
        if turn["status"] == "completed" {
            self.final_answer(out, turn)?;
        }
        writeln!(out)?;
        self.usage();
        match turn["status"].as_str() {
            Some("completed") if self.item.is_some() => Ok(Outcome::Done),
            Some("completed") => bail!("Codex returned no reply."),
            Some("interrupted") if stalled && self.item.is_none() => Ok(Outcome::Stalled),
            Some("interrupted") if stalled => bail!("Codex stopped after a partial reply."),
            Some("interrupted") => {
                eprintln!("Reply interrupted.");
                Ok(Outcome::Interrupted)
            }
            Some("failed") => match turn["error"]["codexErrorInfo"].as_str() {
                Some("unauthorized") => bail!(
                    "Sign in again with `meeseeks login` or `codex login` for a legacy profile."
                ),
                Some("usageLimitExceeded" | "rateLimitExceeded") => {
                    bail!("Codex usage limit reached. Try again later.")
                }
                _ => bail!("Codex could not finish this reply."),
            },
            _ => bail!("Unknown turn status."),
        }
    }

    fn update(&mut self, out: &mut impl Write, msg: &Value) -> Result<bool> {
        let params = &msg["params"];
        let advanced = match msg["method"].as_str() {
            Some("item/agentMessage/delta") => {
                self.show(out, &params["itemId"], &params["delta"], false)?
            }
            Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                self.show(out, &params["item"]["id"], &params["item"]["text"], true)?
            }
            Some("thread/tokenUsage/updated") => {
                self.tokens = params["tokenUsage"]["last"].clone();
                return Ok(false);
            }
            _ => return Ok(false),
        };
        Ok(advanced)
    }

    fn restore(&mut self, out: &mut impl Write, turn: &str, saved: &Value) -> Result<bool> {
        if self.item.is_some() || saved["id"] != turn || saved["status"] != "completed" {
            return Ok(false);
        }
        self.final_answer(out, saved)
    }

    fn final_answer(&mut self, out: &mut impl Write, saved: &Value) -> Result<bool> {
        let Some(item) = saved["items"].as_array().and_then(|items| {
            items
                .iter()
                .rev()
                .find(|i| i["type"] == "agentMessage" && i["phase"] != "commentary")
        }) else {
            return Ok(false);
        };
        self.show(out, &item["id"], &item["text"], true)
    }

    fn show(
        &mut self,
        out: &mut impl Write,
        id: &Value,
        text: &Value,
        complete: bool,
    ) -> Result<bool> {
        let id = id.as_str().context("Missing message ID.")?;
        let text = text.as_str().context("Missing reply text.")?;
        // A completion can repeat the stream or supply a missing suffix.
        let text = if complete && self.item.as_deref() == Some(id) {
            text.strip_prefix(&self.shown)
                .context("The completed reply differs from the text already displayed.")?
        } else {
            text
        };
        if !text
            .chars()
            .any(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        {
            return Ok(false);
        }
        if self.item.as_deref() != Some(id) {
            if self.item.is_some() {
                writeln!(out)?;
            }
            self.item = Some(id.to_owned());
            self.shown.clear();
        }
        self.shown.push_str(text);
        // Keep terminal control sequences out of streamed model output.
        for part in text.split(|c: char| c.is_control() && !matches!(c, '\n' | '\t')) {
            out.write_all(part.as_bytes())?;
        }
        out.flush()?;
        Ok(true)
    }

    fn usage(&self) {
        let n = &self.tokens;
        if let (Some(input), Some(cached), Some(output)) = (
            n["inputTokens"].as_u64(),
            n["cachedInputTokens"].as_u64(),
            n["outputTokens"].as_u64(),
        ) {
            eprintln!("Last call · {input} tokens in ({cached} cached) · {output} out");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retry_notices_allow_backoff_but_cannot_extend_the_wait_forever() {
        let start = Instant::now();
        let mut wait = Wait::new(start);
        let first = start + Duration::from_secs(2);
        wait.retry(first);
        assert!(wait.stop > first + SILENCE);
        let deadline = wait.stop;
        wait.retry(deadline - Duration::from_secs(1));
        assert_eq!(wait.stop, deadline);
    }

    #[test]
    fn only_new_reply_text_counts_as_progress() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        for msg in [
            json!({"method":"thread/tokenUsage/updated"}),
            json!({"method":"item/started","params":{"item":{"type":"reasoning"}}}),
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":""}}),
        ] {
            assert!(!reply.update(&mut out, &msg)?);
        }
        let delta =
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"OK"}});
        assert!(reply.update(&mut out, &delta)?);
        let repeated = json!({"method":"item/completed","params":{"item":{
            "id":"a","type":"agentMessage","text":"OK"
        }}});
        assert!(!reply.update(&mut out, &repeated)?);
        assert_eq!(out, b"OK");
        Ok(())
    }

    #[test]
    fn complete_item_supplies_only_the_missing_suffix() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        reply.show(&mut out, &json!("a"), &json!("ref"), false)?;
        let item = json!({"method":"item/completed","params":{"item":{
            "type":"agentMessage","id":"a","text":"ref007"
        }}});
        assert!(reply.update(&mut out, &item)?);
        assert!(!reply.update(&mut out, &item)?);
        assert_eq!(out, b"ref007");
        Ok(())
    }

    #[test]
    fn completed_turn_can_supply_a_missing_answer() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        let turn = json!({"id":"t","status":"completed","items":[
            {"type":"userMessage","id":"u","text":"PRIVATE"},
            {"type":"agentMessage","id":"a","text":"ref007"}
        ]});
        reply.finish(&mut out, &turn, false)?;
        assert_eq!(out, b"ref007\n");
        Ok(())
    }

    #[test]
    fn inconsistent_completion_cannot_be_reported_as_success() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        reply.show(&mut out, &json!("a"), &json!("ref7"), false)?;
        assert!(
            reply
                .show(&mut out, &json!("a"), &json!("ref007"), true)
                .is_err()
        );
        assert_eq!(out, b"ref7");
        Ok(())
    }

    #[test]
    fn history_cannot_mix_turns_or_repeat_partial_output() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        let mut saved = json!({"id":"t","status":"completed","items":[
            {"type":"agentMessage","id":"a","text":"Answer"}
        ]});
        assert!(!reply.restore(&mut out, "other", &saved)?);
        saved["status"] = json!("inProgress");
        assert!(!reply.restore(&mut out, "t", &saved)?);
        reply.show(&mut out, &json!("a"), &json!("Ans"), false)?;
        saved["status"] = json!("completed");
        assert!(!reply.restore(&mut out, "t", &saved)?);
        assert_eq!(out, b"Ans");
        assert!(
            reply
                .finish(&mut out, &json!({"status":"interrupted"}), true)
                .is_err()
        );
        Ok(())
    }
}

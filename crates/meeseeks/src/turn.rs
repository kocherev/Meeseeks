use std::borrow::Cow;
use std::collections::HashSet;
use std::io::Write;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tokio::time::{Instant, sleep_until, timeout};

use crate::codex::{Codex, Input, Mode, timing};

const CHECK_AFTER: Duration = Duration::from_secs(8);
const SILENCE: Duration = Duration::from_secs(45);
const RETRY_WAIT: Duration = Duration::from_secs(90);
const STOP_WAIT: Duration = Duration::from_secs(10);

mod activity;
mod usage;

pub enum Progress<'a> {
    Accepted(&'a str),
    Activity(meeseeks_device::Activity),
}

pub enum Outcome {
    Done(String),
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

async fn cancelled(cancel: &mut Option<tokio::sync::watch::Receiver<bool>>) {
    match cancel {
        Some(rx) => {
            let _ = rx.wait_for(|stop| *stop).await;
        }
        None => std::future::pending().await,
    }
}

pub async fn reply(
    codex: &mut Codex,
    thread: &str,
    mode: Mode,
    input: Input<'_>,
    mut out: impl Write,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
    mut report: impl FnMut(Progress<'_>),
) -> Result<Outcome> {
    if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Ok(Outcome::Interrupted);
    }
    let mut usage = usage::Usage::new(codex.previous_usage.take());
    let turn = tokio::select! {
        biased;
        result = codex.start_turn(thread, input) => result?,
        // A temporary process can be discarded before it reports a turn ID.
        // A saved chat needs that ID to interrupt the exact conversation.
        _ = cancelled(&mut cancel), if mode.ephemeral() => return Ok(Outcome::Interrupted),
        _ = tokio::signal::ctrl_c() => bail!("Stopped while waiting for Codex to accept the message."),
    };
    report(Progress::Accepted(&turn));
    let accepted = Instant::now();
    let mut wait = Wait::new(accepted);
    let mut probe = None;
    let mut stopping = None;
    let mut stalled = false;
    let mut reply = Reply::default();
    let mut items = activity::Items::default();
    loop {
        let msg = tokio::select! {
            biased;
            _ = tokio::signal::ctrl_c() => {
                ensure!(stopping.is_none(), "Stopped before Codex confirmed the interruption.");
                None
            }
            _ = cancelled(&mut cancel), if stopping.is_none()=>None,
            _ = sleep_until(wait.stop) => {
                ensure!(stopping.is_none(), "Codex did not confirm the interruption. Turn outcome unknown.");
                eprintln!("\nNo reply progress. Stopping this turn…");
                stalled = true;
                None
            }
            _ = sleep_until(wait.check), if stopping.is_none() => {
                wait.check = Instant::now() + Duration::from_secs(20);
                eprintln!("\nWaiting for {}. Ctrl+C stops this turn.", if wait.retrying { "Codex to retry" } else { "reply text" });
                if probe.is_none() && !reply.has_answer() {
                    probe = Some(timeout(Duration::from_secs(2), codex.latest_turn(thread))
                        .await.context("Codex did not accept a status check.")??);
                }
                continue;
            }
            result = codex.event() => Some(result?),
        };
        let Some(msg) = msg else {
            // Close access before waiting for the interrupt acknowledgement.
            drop(cancel.take());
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
                    usage.report_recovered(saved);
                    return reply.answer();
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
            let result = reply.finish(&mut out, &params["turn"], stalled);
            codex.previous_usage = usage.report(&params["turn"]);
            return result;
        }
        if params["turnId"] != turn {
            continue;
        }
        usage.update(&msg);
        if msg["method"] == "error" && params["willRetry"] == true && stopping.is_none() {
            wait.retry(Instant::now());
            timing("accepted to retry notice", accepted);
            eprintln!("Codex is retrying…");
            continue;
        }
        if stopping.is_none()
            && let Some(activity) = items.update(&msg)
        {
            report(Progress::Activity(activity));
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
    // Deltas carry only an item ID. Either boundary can identify a progress message.
    progress: HashSet<String>,
}

impl Reply {
    fn has_answer(&self) -> bool {
        self.item
            .as_ref()
            .is_some_and(|id| !self.progress.contains(id))
    }

    fn answer(self) -> Result<Outcome> {
        ensure!(self.has_answer(), "Codex returned no reply.");
        Ok(Outcome::Done(self.shown))
    }

    fn finish(mut self, out: &mut impl Write, turn: &Value, stalled: bool) -> Result<Outcome> {
        if turn["status"] == "completed" {
            self.final_answer(out, turn)?;
        }
        writeln!(out)?;
        match turn["status"].as_str() {
            Some("completed") => self.answer(),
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
            Some("item/started" | "item/completed") if params["item"]["type"] == "agentMessage" => {
                let item = &params["item"];
                self.record_phase(item);
                if msg["method"] == "item/started" {
                    return Ok(false);
                }
                self.show(out, &item["id"], &item["text"], true)?
            }
            _ => return Ok(false),
        };
        Ok(advanced)
    }

    fn restore(&mut self, out: &mut impl Write, turn: &str, saved: &Value) -> Result<bool> {
        if self.has_answer() || saved["id"] != turn || saved["status"] != "completed" {
            return Ok(false);
        }
        self.final_answer(out, saved)
    }

    fn record_phase(&mut self, item: &Value) {
        let Some(id) = item["id"].as_str() else {
            return;
        };
        match item["phase"].as_str() {
            Some("commentary" | "partial_answer") => {
                self.progress.insert(id.to_owned());
            }
            Some("final_answer") => {
                self.progress.remove(id);
            }
            _ => (),
        }
    }

    fn final_answer(&mut self, out: &mut impl Write, saved: &Value) -> Result<bool> {
        let Some(items) = saved["items"].as_array() else {
            return Ok(false);
        };
        let mut answer = None;
        for item in items.iter().rev().filter(|i| i["type"] == "agentMessage") {
            self.record_phase(item);
            if item["phase"] == "final_answer" {
                answer = Some(item);
                break;
            }
            if item["phase"].is_null()
                && !item["id"]
                    .as_str()
                    .is_some_and(|id| self.progress.contains(id))
            {
                answer.get_or_insert(item);
            }
        }
        let Some(item) = answer else { return Ok(false) };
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
        // Compare and save exactly what a terminal can safely display, even if a
        // control character arrived in its own delta.
        let visible = |c: char| !c.is_control() || matches!(c, '\n' | '\t');
        let clean = if text.chars().all(visible) {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(text.chars().filter(|&c| visible(c)).collect::<String>())
        };
        let text = clean.as_ref();
        // A completion can repeat the stream or supply a missing suffix.
        let text = if complete && self.item.as_deref() == Some(id) {
            text.strip_prefix(&self.shown)
                .context("The completed reply differs from the text already displayed.")?
        } else {
            text
        };
        if text.is_empty() {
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
        out.write_all(text.as_bytes())?;
        out.flush()?;
        Ok(true)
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
        let reply = Reply::default();
        let mut out = Vec::new();
        let turn = json!({"id":"t","status":"completed","items":[
            {"type":"userMessage","id":"u","text":"PRIVATE"},
            {"type":"agentMessage","id":"a","text":"ref007"}
        ]});
        let outcome = reply.finish(&mut out, &turn, false)?;
        assert!(matches!(outcome, Outcome::Done(text) if text == "ref007"));
        assert_eq!(out, b"ref007\n");
        Ok(())
    }

    #[test]
    fn progress_messages_are_never_a_completed_answer() -> Result<()> {
        for (phase, only_in_turn) in [("commentary", false), ("partial_answer", true)] {
            let mut reply = Reply::default();
            let mut out = Vec::new();
            let item =
                json!({"type":"agentMessage","id":"progress","phase":phase,"text":"Checking"});
            let delta = json!({"method":"item/agentMessage/delta","params":{
                "itemId":"progress","delta":"Checking"
            }});
            assert!(reply.update(&mut out, &delta)?);
            let turn = if only_in_turn {
                json!({"status":"completed","items":[item]})
            } else {
                assert!(!reply.update(
                    &mut out,
                    &json!({"method":"item/completed","params":{"item":item}})
                )?);
                json!({"status":"completed","items":[]})
            };
            assert!(reply.finish(&mut out, &turn, false).is_err(), "{phase}");
            assert_eq!(out, b"Checking\n");
        }
        Ok(())
    }

    #[test]
    fn history_prefers_a_final_answer_over_progress() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        let saved = json!({"id":"t","status":"completed","items":[
            {"type":"agentMessage","id":"a","text":"Answer","phase":"final_answer"},
            {"type":"agentMessage","id":"p","text":"Draft","phase":"partial_answer"},
            {"type":"agentMessage","id":"c","text":"Checking","phase":"commentary"}
        ]});
        assert!(reply.restore(&mut out, "t", &saved)?);
        assert_eq!(out, b"Answer");
        Ok(())
    }

    #[test]
    fn missing_completion_after_commentary_can_recover_the_answer() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        let start = json!({"method":"item/started","params":{"item":{
            "type":"agentMessage","id":"progress","phase":"commentary"
        }}});
        let delta = json!({"method":"item/agentMessage/delta","params":{
            "itemId":"progress","delta":"Checking"
        }});
        assert!(!reply.update(&mut out, &start)?);
        assert!(reply.update(&mut out, &delta)?);
        let saved = json!({"id":"t","status":"completed","items":[
            {"type":"agentMessage","id":"progress","text":"Checking"},
            {"type":"agentMessage","id":"a","text":"Answer","phase":"final_answer"}
        ]});
        assert!(reply.restore(&mut out, "t", &saved)?);
        assert_eq!(out, b"Checking\nAnswer");
        assert!(matches!(reply.answer()?, Outcome::Done(text) if text == "Answer"));
        Ok(())
    }

    #[test]
    fn terminal_streams_progress_but_chat_receives_only_the_clean_answer() -> Result<()> {
        let mut reply = Reply::default();
        let mut out = Vec::new();
        let progress =
            json!({"type":"agentMessage","id":"c","phase":"commentary","text":"Checking"});
        let answer = json!({"type":"agentMessage","id":"a","phase":"final_answer","text":"O\u{1b}K\t🌊\nDone\u{7}"});
        for msg in [
            json!({"method":"item/completed","params":{"item":progress}}),
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"O"}}),
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"\u{1b}"}}),
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"K"}}),
            json!({"method":"item/completed","params":{"item":answer}}),
        ] {
            reply.update(&mut out, &msg)?;
        }
        let turn = json!({"status":"completed","items":[progress,answer]});
        let Outcome::Done(text) = reply.finish(&mut out, &turn, false)? else {
            panic!("missing reply");
        };
        assert_eq!(text, "OK\t🌊\nDone");
        assert_eq!(out, "Checking\nOK\t🌊\nDone\n".as_bytes());
        Ok(())
    }

    #[test]
    fn an_empty_terminal_event_keeps_the_last_legacy_or_delta_only_answer() -> Result<()> {
        for msg in [
            json!({"method":"item/completed","params":{"item":{"type":"agentMessage","id":"a","text":"Answer"}}}),
            json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"Answer"}}),
        ] {
            let mut reply = Reply::default();
            let mut out = Vec::new();
            reply.update(&mut out, &msg)?;
            let outcome = reply.finish(&mut out, &json!({"status":"completed"}), false)?;
            assert!(matches!(outcome, Outcome::Done(text) if text == "Answer"));
        }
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

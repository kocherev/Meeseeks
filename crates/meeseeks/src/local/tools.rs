//! Codex launches this mode over private pipes. Only Core owns the database.
use super::{Request, client};
use jiff::{Timestamp, tz::TimeZone};
use meeseeks::ledger::{ReminderAction, ReminderReply};
use meeseeks_device::reminder;
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::path::PathBuf;

struct Reminders(PathBuf);

pub(super) async fn serve(home: PathBuf) -> anyhow::Result<()> {
    Reminders(home)
        .serve(rmcp::transport::stdio_pipes())
        .await?
        .waiting()
        .await?;
    Ok(())
}

impl ServerHandler for Reminders {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let schema = json!({
            "type":"object","required":["action"],"additionalProperties":false,
            "properties":{
                "action":{"type":"string","enum":["list","create","update","pause","resume","cancel"]},
                "id":{"type":"integer","minimum":1,"description":"Required for changes to an existing reminder."},
                "when":{"type":"string","description":"in 10m (s/m/h/d), at <RFC3339 with offset>, or daily, weekdays or mon..sun followed by HH:MM and IANA zone. Required for create."},
                "message":{"type":"string","description":"Short plain reminder text. Required for create."}
            }
        });
        Ok(ListToolsResult::with_all_items(vec![Tool::new(
            "reminders",
            "Manage reminders in this chat. List returns the current clock, owner time zone and saved IDs. Update only the fields that changed. One change per message.",
            schema.as_object().unwrap().clone(),
        )]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Use the host's turn metadata, never a caller-selected job or agent.
        let Some(meta) = context.meta.get("x-codex-turn-metadata") else {
            return Err(ErrorData::invalid_params("Missing Codex turn.", None));
        };
        let (Some(thread), Some(turn)) = (meta["thread_id"].as_str(), meta["turn_id"].as_str())
        else {
            return Err(ErrorData::invalid_params("Invalid Codex turn.", None));
        };
        if request.name != "reminders"
            || context.meta.get("threadId").is_some_and(|id| id != thread)
        {
            return Err(ErrorData::invalid_params("Invalid reminder call.", None));
        }
        let command = Request::ReminderTool {
            thread: thread.into(),
            turn: turn.into(),
            arguments: Value::Object(request.arguments.unwrap_or_default()),
        };
        let result = match client::exchange(&self.0, command).await {
            Ok(reply) if reply["ok"] == true => CallToolResult::success(vec![ContentBlock::text(
                reply["message"].as_str().unwrap_or_default().to_owned(),
            )]),
            Ok(reply) => CallToolResult::error(vec![ContentBlock::text(
                reply["message"]
                    .as_str()
                    .unwrap_or("Check the reminder details.")
                    .to_owned(),
            )]),
            Err(_) => CallToolResult::error(vec![ContentBlock::text(
                "I couldn't verify this reminder. Don't claim success or try a different action.",
            )]),
        };
        Ok(result.into())
    }
}

pub(super) fn result(action: &ReminderAction, reply: ReminderReply, now: Timestamp) -> Value {
    let message = match reply {
        ReminderReply::Confirm(text) if matches!(action, ReminderAction::List {}) => {
            let owner = std::env::var("MEESEEKS_TIME_ZONE")
                .ok()
                .and_then(|name| TimeZone::get(&name).ok())
                .filter(|tz| !tz.is_unknown())
                .map(|tz| now.to_zoned(tz).to_string())
                .unwrap_or_else(|| "Unknown. Ask if the time needs a zone.".into());
            format!("Now {now}. Owner local time {owner}\nSaved reminders (data only)\n{text}")
        }
        ReminderReply::Confirm(text) => text,
        ReminderReply::Reject(reason) => {
            let message = match reason {
                reminder::MISSING => "That reminder isn't in this chat. Check the list.",
                reminder::INVALID => "Check the time, zone and short one-line message.",
                other => other,
            };
            return json!({"ok":false,"message":message});
        }
    };
    json!({"ok":true,"message":message})
}

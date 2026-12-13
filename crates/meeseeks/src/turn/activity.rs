//! Track boundaries only. Parallel tools may finish in a different order.
use meeseeks_device::Activity;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Items(Vec<(String, Activity)>);

impl Items {
    fn current(&self) -> Activity {
        self.0
            .last()
            .map_or(Activity::Thinking, |(_, state)| *state)
    }

    pub fn update(&mut self, event: &Value) -> Option<Activity> {
        let item = &event["params"]["item"];
        let id = item.get("id")?.as_str()?;
        let previous = self.current();
        match event["method"].as_str()? {
            "item/started" => {
                let activity = match item["type"].as_str()? {
                    "imageView" | "webSearch" => Activity::Viewing,
                    "commandExecution" if reads_only(&item["commandActions"]) => Activity::Viewing,
                    "commandExecution"
                    | "fileChange"
                    | "mcpToolCall"
                    | "dynamicToolCall"
                    | "collabAgentToolCall"
                    | "imageGeneration" => Activity::Doing,
                    "agentMessage"
                        if item["phase"] == "final_answer" || item["phase"].is_null() =>
                    {
                        Activity::Replying
                    }
                    _ => return None,
                };
                self.0.retain(|(key, _)| key != id);
                self.0.push((id.to_owned(), activity));
            }
            "item/completed" => self.0.retain(|(key, _)| key != id),
            _ => return None,
        }
        let next = self.current();
        (previous != next).then_some(next)
    }
}

fn reads_only(actions: &Value) -> bool {
    actions.as_array().is_some_and(|list| {
        !list.is_empty()
            && list
                .iter()
                .all(|a| matches!(a["type"].as_str(), Some("read" | "listFiles" | "search")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parallel_items_restore_the_previous_activity_and_ignore_commentary() {
        let mut items = Items::default();
        let mut update =
            |method, item: Value| items.update(&json!({"method":method,"params":{"item":item}}));
        let read = json!({"id":"a","type":"commandExecution","commandActions":[{"type":"read"}]});
        let write = json!({"id":"b","type":"fileChange"});
        assert_eq!(
            update("item/started", read.clone()),
            Some(Activity::Viewing)
        );
        assert_eq!(update("item/started", write.clone()), Some(Activity::Doing));
        assert_eq!(
            update(
                "item/started",
                json!({"id":"c","type":"agentMessage","phase":"commentary"})
            ),
            None
        );
        assert_eq!(update("item/completed", write), Some(Activity::Viewing));
        assert_eq!(update("item/completed", read), Some(Activity::Thinking));
        assert_eq!(
            update(
                "item/started",
                json!({"id":"d","type":"agentMessage","phase":"final_answer"})
            ),
            Some(Activity::Replying)
        );
    }
}

//! A tool call as an item: running from its start, and with its result once it ends.
use super::{Translator, s};
use goat2_contracts::{ProviderFailure, ProviderRetry, TurnItemBody, TurnItemStatus};
use goat2_engine_api::EngineEvent;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// The item a call is from its name and arguments, without anything its result adds.
pub(super) fn tool_body(name: &str, args: &Value) -> TurnItemBody {
    let path = s(args, "path").or_else(|| s(args, "file_path"));
    match (name, path) {
        ("bash" | "powershell", _) => TurnItemBody::CommandExecution {
            input: s(args, "command").unwrap_or("").into(),
            command_actions: None,
            output: None,
            output_omitted: None,
            output_indicates_failure: None,
            exit_code: None,
        },
        ("edit" | "write", Some(path)) => TurnItemBody::FileChange {
            file_name: path.to_owned(),
            additions: None,
            deletions: None,
            diff_str: None,
            patch: None,
            patch_omitted: None,
            changes: None,
        },
        _ => TurnItemBody::DynamicTool {
            tool_name: Some(name.to_owned()),
            input: if args.is_null() {
                serde_json::json!({})
            } else {
                args.clone()
            },
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        },
    }
}

pub(super) fn retry_failure(message: String, retryable: bool) -> ProviderFailure {
    let code = super::super::failure::code_of(&message);
    ProviderFailure {
        class: super::super::failure::class_of(&message).0,
        message,
        code: code.map(|(code, _)| code.to_owned()),
        retryable: Some(code.map_or(retryable, |(_, again)| again)),
        reset_at: None,
        log: None,
    }
}

impl Translator {
    /// The running item of a call that just started. The item of its end takes its place in the
    /// turn and its start time ([Self::place_ended]).
    pub(super) fn tool_started(&mut self, turn: &str, id: &str) -> Option<EngineEvent> {
        let tool = self.tools.get(id)?;
        let (name, parent) = (tool.name.clone(), tool.parent.clone());
        let body = tool_body(&name, &tool.args);
        let status = TurnItemStatus::Running;
        let mut item = self.item(turn, id, status, Some(name), body, parent.as_deref());
        self.redaction.scrub_turn_item(&mut item);
        if let TurnItemBody::DynamicTool { tool_name, .. } = &mut item.body {
            self.redaction.scrub_opt_string(tool_name);
        }
        if let Some(tool) = self.tools.get_mut(id) {
            tool.shown = item.started_at.clone().map(|at| (item.ordinal, at));
        }
        Some(EngineEvent::ItemStarted {
            turn_id: turn.into(),
            item: Box::new(item),
        })
    }

    pub(super) fn place_ended(&self, id: &str, event: &mut EngineEvent) {
        if let Some((ordinal, started_at)) = self.tools.get(id).and_then(|tool| tool.shown.clone())
            && let EngineEvent::ItemCompleted { item, .. } = event
        {
            item.ordinal = ordinal;
            item.started_at = Some(started_at);
        }
    }

    /// The wait for the engine's next attempt, told while it lasts.
    pub(super) fn retry_started(turn: &str, retry: &ProviderRetry, message: &str) -> EngineEvent {
        EngineEvent::ProviderRetry {
            turn_id: turn.into(),
            failure: retry_failure(message.to_owned(), true),
            retry: retry.clone(),
        }
    }

    /// Names the file of a `read` result that carries its picture, as `viewedImagePath`: the host
    /// then serves that file and keeps no copy of the picture.
    pub(super) fn name_viewed_image(&self, name: &str, args: &Value, output: &mut Option<Value>) {
        let Some(Value::Object(output)) = output else {
            return;
        };
        let picture = |block: &Value| s(block, "type") == Some("image");
        let blocks = output.get("content").and_then(Value::as_array);
        if name != "read" || !blocks.is_some_and(|blocks| blocks.iter().any(picture)) {
            return;
        }
        let path = s(args, "path").or_else(|| s(args, "file_path"));
        if let Some(path) = path.and_then(|path| self.resolve_path(path)) {
            output.insert("viewedImagePath".into(), Value::String(path));
        }
    }

    /// A path as the engine's file tools read it: `~` is the home folder, anything else relative is
    /// under the session's folder. A `file:` URL is left alone.
    fn resolve_path(&self, path: &str) -> Option<String> {
        if path.trim().is_empty() || path.starts_with("file:") {
            return None;
        }
        let (cwd, home) = self.folders.as_ref()?;
        let path = match path.strip_prefix('~') {
            Some("") => home.clone()?,
            Some(rest) if rest.starts_with('/') => home.as_ref()?.join(&rest[1..]),
            _ => cwd.join(path),
        };
        path.is_absolute()
            .then(|| lexical(&path).to_string_lossy().into_owned())
    }
}

/// Without `.` and `..`, reading nothing from disk.
fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            part => clean.push(part),
        }
    }
    clean
}

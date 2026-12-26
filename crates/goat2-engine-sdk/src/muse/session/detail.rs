//! Reads a person asks for later: an item's stored output (`item/readOutput`) and a subagent's result.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::limits::{
    SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_STEP_TEXT_MAX_UTF16, TOOL_OUTPUT_READ_MAX_BYTES,
    TOOL_OUTPUT_TRUNCATED_MARKER,
};
use goat2_contracts::{
    EngineItemLocator, SubagentActivity, SubagentStep, SubagentStepKind, TurnItem,
};
use goat2_engine_api::{EngineError, SubagentDetail};
use serde_json::{Map, Value, json};

use super::Inner;
use super::notify::string;
use super::state::State;
use crate::muse::items::project_item;
use crate::muse::wire::MspError;

const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Stored bytes asked for per page (Muse serves at most 6 MiB).
const PAGE_BYTES: usize = 2 * 1024 * 1024;
/// The host waits 5 s for a subagent's detail.
const RESULT_TIMEOUT: Duration = Duration::from_secs(3);

fn unavailable(reason: &str) -> EngineError {
    EngineError::Unavailable(reason.into())
}

fn read_error(error: &MspError) -> EngineError {
    match error.kind() {
        Some("methodNotFound") => EngineError::Unsupported("this Muse cannot read output".into()),
        Some("notFound" | "outputUnavailable" | "sessionNotFound") => {
            unavailable("Muse no longer has this output")
        }
        _ => EngineError::Transport("Muse could not read the output".into()),
    }
}

/// The latest known revision of a native item.
fn known_item<'a>(state: &'a State, id: &str) -> Option<&'a Value> {
    let running = state.outliving.get(id).map(|agent| &agent.native);
    let current = state.active.as_ref().and_then(|turn| turn.item(id));
    running.or(current).or_else(|| state.finished.get(id))
}

impl Inner {
    /// `item/readOutput`, page by page, whole or not at all: a secret cut in two would pass the redaction.
    async fn read_stored(&self, item_id: &str, stored: &Value) -> Result<String, EngineError> {
        let id = string(stored, "id").ok_or_else(|| unavailable("this output has no id"))?;
        let total = stored.get("byteLen").and_then(Value::as_u64).unwrap_or(0);
        if total > TOOL_OUTPUT_READ_MAX_BYTES as u64 {
            return Err(unavailable("this output is too large to read"));
        }
        let mut text = String::new();
        let mut offset = 0u64;
        loop {
            let params = json!({
                "sessionId": self.engine_ref,
                "itemId": item_id,
                "outputRef": id,
                "offsetBytes": offset,
                "lengthBytes": PAGE_BYTES,
            });
            let page = self
                .client
                .request("item/readOutput", Some(params), READ_TIMEOUT)
                .await
                .map_err(|error| read_error(&error))?;
            if string(&page, "encoding") == Some("base64") {
                return Err(unavailable("this output is not text"));
            }
            text.push_str(string(&page, "content").unwrap_or_default());
            if text.len() > TOOL_OUTPUT_READ_MAX_BYTES {
                return Err(unavailable("this output is too large to read"));
            }
            if page.get("eof").and_then(Value::as_bool) == Some(true) {
                return Ok(text);
            }
            let served = page.get("byteLen").and_then(Value::as_u64).unwrap_or(0);
            if served == 0 {
                return Err(EngineError::Transport("Muse stopped serving output".into()));
            }
            offset += served;
        }
    }

    /// An item this process never saw (it ended before a resume), from Muse's own history.
    async fn item_from_history(&self, id: &str) -> Result<Value, EngineError> {
        let params = json!({ "sessionId": self.engine_ref, "excludeItems": false });
        let mut answer = self
            .client
            .request("session/read", Some(params), READ_TIMEOUT)
            .await
            .map_err(|error| read_error(&error))?;
        for path in ["/history/items", "/history/snapshot/state/items"] {
            let items = answer.pointer_mut(path).and_then(Value::as_array_mut);
            let found = items
                .into_iter()
                .flatten()
                .find(|item| string(item, "itemId") == Some(id));
            if let Some(found) = found {
                return Ok(found.take());
            }
        }
        Err(unavailable("Muse no longer has this item"))
    }
}

pub(super) async fn read_item(
    inner: &Arc<Inner>,
    locator: &EngineItemLocator,
) -> Result<TurnItem, EngineError> {
    let known = known_item(&inner.lock(), &locator.item_id).cloned();
    let mut native = match known {
        Some(native) => native,
        None => inner.item_from_history(&locator.item_id).await?,
    };
    let stored = native
        .get("outputRef")
        .filter(|stored| string(stored, "availability") == Some("available"))
        .cloned();
    if let Some(stored) = stored {
        native["visibleOutput"] = json!(inner.read_stored(&locator.item_id, &stored).await?);
    }
    let row = format!("{}:{}", locator.turn_id, locator.item_id);
    let instance = &inner.config.model_instance_id;
    let item = project_item(&native, &locator.turn_id, &row, &Inner::now(), instance)
        .ok_or_else(|| unavailable("this item has no content"))?;
    // Muse stores a patch in a format of its own that MSP does not describe.
    if item.get("patchOmitted").is_some() {
        return Err(unavailable("Muse keeps no unified patch for this change"));
    }
    let item = inner
        .scrubber
        .scrub_event(json!({ "type": "item_completed", "item": item }));
    inner
        .relay
        .read_item(&item["item"])
        .ok_or_else(|| EngineError::Transport("Muse answered an unreadable item".into()))
}

fn has_result(native: &Value) -> bool {
    native.get("result").is_some_and(|result| !result.is_null())
}

fn result_text(native: &Value) -> Option<&str> {
    let result = native.get("result")?;
    ["text", "summary"]
        .iter()
        .filter_map(|key| string(result, key))
        .find(|text| !text.trim().is_empty())
}

/// `text` within one step's limit, the marker included, and whether it was cut.
fn cut_step(text: &str) -> (String, bool) {
    if text.encode_utf16().count() <= SUBAGENT_STEP_TEXT_MAX_UTF16 {
        return (text.to_string(), false);
    }
    let marker = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let mut left = SUBAGENT_STEP_TEXT_MAX_UTF16 - marker;
    let kept: String = text
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    (kept + TOOL_OUTPUT_TRUNCATED_MARKER, true)
}

/// The result is on the subagent's item. `subagent/readResult` takes a ready result out of the parent agent's
/// inbox, so it is called only when the child is ready and its item came without one.
pub(super) async fn read_subagent_detail(
    inner: &Arc<Inner>,
    item_id: &str,
) -> Result<Option<SubagentDetail>, EngineError> {
    let Some((_, id)) = item_id.split_once(':') else {
        return Ok(None);
    };
    let find = || {
        known_item(&inner.lock(), id)
            .filter(|native| string(native, "kind") == Some("subagent"))
            .cloned()
    };
    let Some(mut native) = find() else {
        return Ok(None);
    };
    if !has_result(&native) {
        let ready = string(&native, "controlStatus") == Some("resultReady");
        let Some(child) = string(&native, "subagentId").filter(|_| ready) else {
            return Ok(None);
        };
        let mut params = Map::new();
        params.insert("subagentId".into(), json!(child));
        let arrived = async {
            inner
                .command("subagent/readResult", params, None, None)
                .await
                .ok()?;
            loop {
                let changed = inner.item_changed.notified();
                tokio::pin!(changed);
                // Registered before the look, so no change between the two is missed.
                changed.as_mut().enable();
                if let Some(native) = find().filter(has_result) {
                    return Some(native);
                }
                changed.await;
            }
        };
        match tokio::time::timeout(RESULT_TIMEOUT, arrived).await {
            Ok(Some(updated)) => native = updated,
            _ => return Ok(None),
        }
    }
    let scrub = |text: &str| inner.relay.scrub_text(&inner.scrubber.scrub_text(text));
    let result = result_text(&native).map(scrub);
    let mut truncated = false;
    let mut step = |kind: SubagentStepKind, text: &str| {
        let (text, cut) = cut_step(text);
        truncated |= cut;
        SubagentStep {
            kind,
            at: None,
            model: None,
            text: Some(text),
            tools: None,
            error: None,
        }
    };
    let mut steps = Vec::new();
    if let Some(objective) = string(&native, "objective") {
        steps.push(step(SubagentStepKind::Input, &scrub(objective)));
    }
    if let Some(result) = &result {
        steps.push(step(SubagentStepKind::Model, result));
    }
    // Two steps always fit the whole reply.
    const _: () = assert!(SUBAGENT_STEP_TEXT_MAX_UTF16 * 6 * 2 < SUBAGENT_ACTIVITY_MAX_BYTES);
    Ok(Some(SubagentDetail {
        activity: SubagentActivity { steps, truncated },
        result,
        model: None,
        duration_ms: native.get("durationMs").and_then(Value::as_u64),
    }))
}

//! Forms of MCP arguments that are easier to write than what the host keeps: a partial capability
//! ceiling, model options as a map, and thread.status for several threads. Each decodes to the full
//! strict form, so nothing behind the decoder sees a partial value.

use goat2_contracts::{ProviderOptionSelection, ThreadId, bot::BotSessionCapabilities};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ThreadStartMcpOptions, ThreadStatusArgs};

/// The most threads one thread.status call reads.
pub const THREAD_STATUS_BATCH_MAX: usize = 50;

/// `capabilities` of thread.launch and task.create: a key the caller leaves out is false, so a
/// partial ceiling is never wider than what was written. Unknown keys and values that are not
/// booleans are refused; null is no ceiling, as before. The stored and wire type stays strict.
pub(super) fn read_capability_ceiling<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<BotSessionCapabilities>, D::Error> {
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase", default, deny_unknown_fields)]
    struct Partial {
        personal_memory: bool,
        history: bool,
        context_awareness: bool,
        personal_skills: bool,
        personal_vaults: bool,
        chats: bool,
    }
    // Read as an object first: serde would also take an array for a struct.
    let Some(written) = Option::<Map<String, Value>>::deserialize(d)? else {
        return Ok(None);
    };
    let partial: Partial = serde_json::from_value(Value::Object(written))
        .map_err(|e| de::Error::custom(format!("invalid capabilities: {e}")))?;
    Ok(Some(BotSessionCapabilities {
        personal_memory: partial.personal_memory,
        history: partial.history,
        context_awareness: partial.context_awareness,
        personal_skills: partial.personal_skills,
        personal_vaults: partial.personal_vaults,
        chats: partial.chats,
    }))
}

/// `modelSelection.options` of thread.launch: the list `[{id, value}]`, or the map `{id: value}` that
/// task.create takes too, read as the list it stands for (sorted by id; blank and repeated ids refused).
pub(super) fn read_launch_options<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ProviderOptionSelection>>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None => Ok(None),
        Some(map @ Value::Object(_)) => match serde_json::from_value(map) {
            Ok(ThreadStartMcpOptions::List(options)) => Ok(Some(options)),
            Ok(ThreadStartMcpOptions::Map(_)) | Err(_) => Err(de::Error::custom(
                "options as a map needs distinct non-empty ids with a non-empty text or a boolean each",
            )),
        },
        Some(list) => serde_json::from_value(list)
            .map(Some)
            .map_err(de::Error::custom),
    }
}

/// One thread of a thread.status batch, with the machine it is on when it names one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStatusItem {
    pub thread_id: ThreadId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl<'de> Deserialize<'de> for ThreadStatusItem {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Named {
            thread_id: ThreadId,
            #[serde(default)]
            host: Option<String>,
        }
        let item = match Value::deserialize(d)? {
            Value::String(id) => Self {
                thread_id: ThreadId::from(id),
                host: None,
            },
            named @ Value::Object(_) => {
                let named: Named = serde_json::from_value(named).map_err(de::Error::custom)?;
                Self {
                    thread_id: named.thread_id,
                    host: named.host,
                }
            }
            _ => {
                return Err(de::Error::custom(
                    "each of threadIds is a thread id or {threadId, host}",
                ));
            }
        };
        if item.thread_id.as_str().trim().is_empty() {
            return Err(de::Error::custom("threadIds has an empty thread id"));
        }
        Ok(item)
    }
}

/// `thread.status` as a caller writes it: one `threadId`, or 1 to [THREAD_STATUS_BATCH_MAX]
/// `threadIds`. `host` is where the one thread is, or where each item without its own host is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "ThreadStatusCallWire")]
pub struct ThreadStatusCallArgs {
    pub thread_id: Option<ThreadId>,
    pub thread_ids: Option<Vec<ThreadStatusItem>>,
    pub host: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThreadStatusCallWire {
    #[serde(default)]
    thread_id: Option<ThreadId>,
    #[serde(default)]
    thread_ids: Option<Vec<ThreadStatusItem>>,
    #[serde(default)]
    host: Option<String>,
}

impl TryFrom<ThreadStatusCallWire> for ThreadStatusCallArgs {
    type Error = String;

    fn try_from(wire: ThreadStatusCallWire) -> Result<Self, String> {
        match (&wire.thread_id, &wire.thread_ids) {
            (None, None) => return Err("thread.status needs threadId or threadIds".into()),
            (Some(_), Some(_)) => {
                return Err("thread.status takes threadId or threadIds, not both".into());
            }
            (None, Some(ids)) if ids.is_empty() || ids.len() > THREAD_STATUS_BATCH_MAX => {
                return Err(format!(
                    "threadIds takes 1 to {THREAD_STATUS_BATCH_MAX} threads"
                ));
            }
            _ => {}
        }
        Ok(Self {
            thread_id: wire.thread_id,
            thread_ids: wire.thread_ids,
            host: wire.host,
        })
    }
}

/// What a [ThreadStatusCallArgs] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadStatusCall {
    One(ThreadStatusArgs),
    /// The distinct threads in the order they were named.
    Many(Vec<ThreadStatusArgs>),
}

impl ThreadStatusCallArgs {
    pub fn into_call(self) -> ThreadStatusCall {
        let Self {
            thread_id,
            thread_ids,
            host,
        } = self;
        if let Some(thread_id) = thread_id {
            return ThreadStatusCall::One(ThreadStatusArgs { thread_id, host });
        }
        let mut seen = std::collections::HashSet::new();
        let reads = thread_ids
            .unwrap_or_default()
            .into_iter()
            .map(|item| ThreadStatusItem {
                host: item.host.or_else(|| host.clone()),
                ..item
            })
            .filter(|item| seen.insert(item.clone()))
            .map(|item| ThreadStatusArgs {
                thread_id: item.thread_id,
                host: item.host,
            })
            .collect();
        ThreadStatusCall::Many(reads)
    }
}

#[cfg(test)]
#[path = "mcp_call_args_tests.rs"]
mod tests;

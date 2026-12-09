//! Remote queue and project paths with `host` (owner directive 2026-12-09: MCP is open between trusted
//! Pen 2 peers by default; a narrower peer role closes it). Pure parts shared by the calling machine
//! and the owning machine: the runtime-mode ceiling one remote write runs under, and the decoding of
//! a `PeerRpcBody::QueueRead`/`QueueWrite`/`ProjectRead` request's arguments. The handlers are host side.

use goat2_contracts::{RuntimeMode, ThreadId};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::QueuedRunStartArgs;
use crate::mcp::extra_dispatch::{
    QueueCancelArgs, QueueEditArgs, QueueListArgs, QueueReadArgs, QueueReorderArgs, QueueResumeArgs,
};
use crate::mcp::part5_ops::QueuePromoteToSteerArgs;

tokio::task_local! {
    static CALL_CEILING: RuntimeMode;
}

/// Runs `f` as a write of another machine's caller whose runtime mode is `ceiling`: every message
/// it sends a thread's actor carries the ceiling, and the actor refuses it when the thread's live
/// runtime mode is above it, in the same step as its effect (a mode change goes through that actor).
pub async fn with_call_ceiling<F: std::future::Future>(ceiling: RuntimeMode, f: F) -> F::Output {
    CALL_CEILING.scope(ceiling, f).await
}

/// The ceiling of the remote write this task runs ([with_call_ceiling]); none otherwise.
pub fn call_ceiling() -> Option<RuntimeMode> {
    CALL_CEILING.try_with(Clone::clone).ok()
}

/// One remote queue call as the owning machine decodes it (`threadId` required, no `host`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteQueueCall {
    List(QueueListArgs),
    Read(QueueReadArgs),
    Edit(QueueEditArgs),
    Cancel(QueueCancelArgs),
    Reorder(QueueReorderArgs),
    Resume(QueueResumeArgs),
    PromoteToSteer(QueuePromoteToSteerArgs),
    Start(QueuedRunStartArgs),
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| e.to_string())
}

impl RemoteQueueCall {
    /// Whether `path` is a remote queue path, and a write (`Some(true)`) or a read.
    pub fn path_is_write(path: &str) -> Option<bool> {
        match path {
            "queue.list" | "queue.read" => Some(false),
            "queue.edit"
            | "queue.cancel"
            | "queue.reorder"
            | "queue.resume"
            | "queue.promote_to_steer"
            | "queued_run.start" => Some(true),
            _ => None,
        }
    }

    /// Decodes `args` of `path` with the path's own argument type. Refused: an unknown path, a
    /// `host` (a peer never forwards to a third machine), a missing `threadId`.
    pub fn decode(path: &str, args: Value) -> Result<Self, String> {
        let call = match path {
            "queue.list" => Self::List(decode(args)?),
            "queue.read" => Self::Read(decode(args)?),
            "queue.edit" => Self::Edit(decode(args)?),
            "queue.cancel" => Self::Cancel(decode(args)?),
            "queue.reorder" => Self::Reorder(decode(args)?),
            "queue.resume" => Self::Resume(decode(args)?),
            "queue.promote_to_steer" => Self::PromoteToSteer(decode(args)?),
            "queued_run.start" => Self::Start(decode(args)?),
            other => return Err(format!("{other} is not a remote queue path")),
        };
        let (thread, host) = match &call {
            Self::List(a) => (a.thread_id.as_ref(), &a.host),
            Self::Read(a) => (a.thread_id.as_ref(), &a.host),
            Self::Edit(a) => (a.thread_id.as_ref(), &a.host),
            Self::Cancel(a) => (a.thread_id.as_ref(), &a.host),
            Self::Reorder(a) => (a.thread_id.as_ref(), &a.host),
            Self::Resume(a) => (a.thread_id.as_ref(), &a.host),
            Self::PromoteToSteer(a) => (a.thread_id.as_ref(), &a.host),
            Self::Start(a) => (Some(&a.thread_id), &a.host),
        };
        if host.is_some() {
            return Err("a peer's queue call cannot target another host".into());
        }
        if thread.is_none() {
            return Err("threadId is required for a queue on another machine".into());
        }
        Ok(call)
    }

    /// The thread the call names ([Self::decode] made sure there is one).
    pub fn thread_id(&self) -> &ThreadId {
        let thread = match self {
            Self::List(a) => a.thread_id.as_ref(),
            Self::Read(a) => a.thread_id.as_ref(),
            Self::Edit(a) => a.thread_id.as_ref(),
            Self::Cancel(a) => a.thread_id.as_ref(),
            Self::Reorder(a) => a.thread_id.as_ref(),
            Self::Resume(a) => a.thread_id.as_ref(),
            Self::PromoteToSteer(a) => a.thread_id.as_ref(),
            Self::Start(a) => Some(&a.thread_id),
        };
        thread.expect("decode requires threadId")
    }

    pub fn is_write(&self) -> bool {
        !matches!(self, Self::List(_) | Self::Read(_))
    }
}

/// The command key a remote queue write runs under on the owning machine: the Pen-proved peer, the
/// calling thread there, the path and the caller's key, so two callers never share one.
pub fn remote_command_key(peer: &str, caller: &ThreadId, path: &str, key: &str) -> String {
    format!("remote:{peer}:{caller}:{path}:{key}")
}

/// `args` as they leave for the owning machine: the MCP arguments without `host`.
pub fn without_host(mut args: Value) -> Value {
    if let Some(obj) = args.as_object_mut() {
        obj.remove("host");
    }
    args
}

/// The fields of a project another machine reads (`project.list`/`project.read` with `host`): its
/// id, title, folder, model label and dates, and how many scripts it has. Script commands and the other
/// project settings stay on the machine that owns the project: they can hold credentials no secret
/// store knows, so redaction alone cannot keep them there.
pub fn remote_project_summary(project: &goat2_contracts::Project) -> Value {
    serde_json::json!({
        "id": project.id,
        "title": project.title,
        "workspaceRoot": project.workspace_root,
        "scriptCount": project.scripts.len(),
        // A label only: free-text model options stay on that machine with the script commands.
        "defaultModel": project.default_model_selection.as_ref().map(|m| {
            let label = if m.instance_id.as_str().is_empty() {
                m.model.clone()
            } else {
                format!("{}/{}", m.instance_id, m.model)
            };
            goat2_contracts::text::clamp_chars(&label, 120)
        }),
        "updatedAt": project.updated_at,
        "pinnedAt": project.pinned_at,
        "archivedAt": project.archived_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_queue_calls_need_a_thread_refuse_a_host_and_keep_their_types() {
        let read =
            RemoteQueueCall::decode("queue.read", json!({"threadId":"t1","queuedRunId":"i1"}))
                .unwrap();
        assert!(!read.is_write());
        assert_eq!(read.thread_id().as_str(), "t1");
        let start = RemoteQueueCall::decode(
            "queued_run.start",
            json!({"threadId":"t1","queuedRunId":"i1","clientRequestId":"k"}),
        )
        .unwrap();
        assert!(start.is_write());
        for (path, args) in [
            ("queue.list", json!({})),
            (
                "queue.cancel",
                json!({"threadId":"t1","queuedRunId":"i1","host":"m-c"}),
            ),
            (
                "queue.edit",
                json!({"threadId":"t1","queuedRunId":"i1","text":"x","extra":1}),
            ),
            ("thread.stop", json!({"threadId":"t1"})),
        ] {
            assert!(RemoteQueueCall::decode(path, args).is_err(), "{path}");
        }
        assert_eq!(RemoteQueueCall::path_is_write("queue.resume"), Some(true));
        assert_eq!(RemoteQueueCall::path_is_write("queue.list"), Some(false));
        assert_eq!(RemoteQueueCall::path_is_write("project.list"), None);
        assert_eq!(
            without_host(json!({"threadId":"t1","host":"m-b"})),
            json!({"threadId":"t1"})
        );
    }

    #[tokio::test]
    async fn the_call_ceiling_is_set_only_inside_its_scope() {
        assert_eq!(call_ceiling(), None);
        let inside =
            with_call_ceiling(RuntimeMode::AutoAcceptEdits, async { call_ceiling() }).await;
        assert_eq!(inside, Some(RuntimeMode::AutoAcceptEdits));
        assert_eq!(call_ceiling(), None);
    }
}

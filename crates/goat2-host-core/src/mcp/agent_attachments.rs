//! Wire the attachment policy to host storage and deliver admitted inputs through the actor.
#![allow(clippy::large_enum_variant)] // reason: DeliverError carries that SurfaceResult once per call

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ChatAttachment, ThreadId};
use goat2_host_ports::mcp::agent_attachments::{self as staging, AttachmentHost};
pub use staging::KeyGuard;
pub use staging::admit_in_thread;
pub use staging::reply_reaches_home;
pub(crate) use staging::{hold_roots, thread_root_candidates};

use crate::api::{Caller, SurfaceResult};
use crate::assets::agent_files::AdmittedFile;
use crate::assets::uploads::AttachmentUploads;
use crate::core::Host;

impl AttachmentHost for Host {
    fn attachment_data_dir(&self) -> &Path {
        &self.inner.opts.data_dir
    }

    fn attachment_home(&self) -> Option<PathBuf> {
        self.inner.opts.skills_home_dir.clone()
    }

    fn attachment_uploads(&self) -> &Arc<AttachmentUploads> {
        self.inner.files.uploads()
    }

    fn run_runtime_mode(&self, caller: &Caller) -> Option<goat2_contracts::RuntimeMode> {
        let (run, mode) = self.runtime_of(&caller.thread_id)?.run_mode?;
        (run == caller.run_id).then_some(mode)
    }

    fn thread_scratch_dir(
        workspace: Option<&goat2_contracts::ThreadWorkspace>,
        cwd: &str,
        home: Option<&Path>,
        data_dir: &Path,
    ) -> Option<PathBuf> {
        crate::core::actor::resolve_thread_scratch_dir(workspace, cwd, home, data_dir)
    }
}

// Preserve the concrete Host signatures for callers such as McpSurface that dereference to Host.
pub async fn admit_for_caller(
    host: &Host,
    caller: &Caller,
    paths: Option<&[String]>,
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    staging::admit_for_caller(host, caller, paths).await
}

pub async fn admit_for_reply(
    host: &Host,
    caller: &Caller,
    paths: &[String],
    reaches_home: bool,
) -> Result<Vec<AdmittedFile>, SurfaceResult> {
    staging::admit_for_reply(host, caller, paths, reaches_home).await
}

#[allow(clippy::result_large_err)] // reason: the existing unboxed MCP refusal type
pub fn guard(host: &Host, key: &str) -> Result<KeyGuard, SurfaceResult> {
    staging::guard(host, key)
}

pub async fn upload_into(
    host: &Host,
    target: Option<&ThreadId>,
    files: Vec<AdmittedFile>,
    scope: &str,
) -> Result<Vec<ChatAttachment>, SurfaceResult> {
    staging::upload_into(host, target, files, scope).await
}

/// How the input reaches its thread (each path keeps its own admission).
pub enum Delivery {
    Input,
    InputWithCeiling(goat2_contracts::RuntimeMode),
    /// A report waking its origin (`Msg::Wake`, lane AT PR 3).
    Wake,
}

/// Why an input with attachments was not delivered.
pub enum DeliverError {
    /// The thread refused the input (the caller maps it as it maps a refusal without files).
    Refused(crate::core::actor::Refusal),
    /// The attachments did not resolve: nothing was marked or sent.
    Surface(SurfaceResult),
}

/// `input` delivered to `thread` with `attachments` (uploads of that thread from [upload_into]):
/// resolved and marked under the input's clientRequestId, released again on a passing refusal
/// (`commands::send_with_agent_attachments`). Without attachments it is the plain delivery.
pub async fn deliver(
    host: &Host,
    thread: &ThreadId,
    input: crate::core::actor::NewInput,
    attachments: Vec<ChatAttachment>,
    how: Delivery,
) -> Result<crate::core::actor::InputAck, DeliverError> {
    use crate::core::actor::Msg;
    use crate::core::commands::{AgentSendError, ask, send_with_agent_attachments};
    let key = input.client_request_id.clone();
    let send = |attachments: Vec<ChatAttachment>| {
        let mut input = input;
        input.attachments = attachments;
        async move {
            match how {
                Delivery::Input => ask(host, thread, |tx| Msg::Input(input, tx)).await,
                Delivery::InputWithCeiling(ceiling) => {
                    ask(host, thread, |tx| Msg::InputWithCeiling(input, ceiling, tx)).await
                }
                Delivery::Wake => ask(host, thread, |tx| Msg::Wake(input, tx)).await,
            }
        }
    };
    if attachments.is_empty() {
        return send(Vec::new()).await.map_err(DeliverError::Refused);
    }
    send_with_agent_attachments(host, thread, attachments, &key, send)
        .await
        .map_err(|error| match error {
            AgentSendError::Refused(refusal) => DeliverError::Refused(refusal),
            AgentSendError::Resolve(error) => DeliverError::Surface(
                crate::api::SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into(),
            ),
        })
}

//! Pure DTO conversions bridging `PipelineThreadMeta` to Workspace, Priority Inbox, and Shell Cards.

use goat2_client_core::pipeline::PipelineThreadMeta;

use crate::cache_shell_ffi::FfiShellCard;
use crate::thread_session_ffi::{
    FfiActivityItemInput, FfiActivityItemKey, FfiActivityItemKind, FfiActivityTab, FfiClientSurface,
};
use crate::workspace_ffi::{FfiThreadSessionKey, FfiThreadStatus, FfiThreadSummary};

pub(crate) fn meta_to_thread_summary(meta: &PipelineThreadMeta) -> FfiThreadSummary {
    let ts = i64::try_from(meta.last_activity_ms).unwrap_or(i64::MAX);
    let status = if meta.needs_you {
        FfiThreadStatus::Approval
    } else if meta.is_running {
        FfiThreadStatus::Working
    } else {
        FfiThreadStatus::Ready
    };
    FfiThreadSummary {
        environment_id: meta.environment_id.clone(),
        thread_id: meta.thread_id.clone(),
        project_id: "default".into(),
        machine_id: None,
        folder_key: None,
        title: meta.title.clone(),
        status,
        pinned: false,
        pinned_at_ms: None,
        pin_order_key: None,
        archived: false,
        archived_at_ms: None,
        snoozed_until_ms: None,
        settled: false,
        unread: true,
        has_pending_approvals: meta.needs_you,
        has_pending_user_input: false,
        pending_approval_count: u32::from(meta.needs_you),
        pending_ask_count: 0,
        is_owned_agent: true,
        owner_agent_id: None,
        owner_account_id: None,
        parent_thread_id: None,
        created_at_ms: ts,
        updated_at_ms: ts,
        last_prompt_at_ms: Some(ts),
    }
}

pub(crate) fn meta_to_activity_input(meta: &PipelineThreadMeta) -> FfiActivityItemInput {
    FfiActivityItemInput {
        key: FfiActivityItemKey {
            environment_id: meta.environment_id.clone(),
            item_id: meta.thread_id.clone(),
        },
        kind: FfiActivityItemKind::Thread,
        tab: FfiActivityTab::Threads,
        title: meta.title.clone(),
        owned_by_current_user: true,
        has_pending_approvals: meta.needs_you,
        has_pending_user_input: false,
        pending_user_input_at_ms: None,
        has_pending_subagent_request: false,
        pending_guest_message_count: 0,
        has_actionable_proposed_plan: false,
        is_running: meta.is_running,
        is_failed: false,
        failed_at_ms: None,
        has_runtime_error: false,
        is_settled: false,
        is_archived: false,
        is_pinned: false,
        snoozed_at_ms: None,
        snoozed_until_ms: None,
        last_activity_at_ms: meta.last_activity_ms,
        last_read_at_ms: None,
    }
}

pub(crate) fn meta_to_shell_card(meta: &PipelineThreadMeta) -> FfiShellCard {
    let ts = i64::try_from(meta.last_activity_ms).unwrap_or(i64::MAX);
    let status = if meta.needs_you {
        "needs_you"
    } else if meta.is_running {
        "running"
    } else {
        "ready"
    };
    FfiShellCard {
        environment_id: meta.environment_id.clone(),
        thread_id: meta.thread_id.clone(),
        kind: "thread".into(),
        title: meta.title.clone(),
        subtitle: meta.preview.clone(),
        project_id: "default".into(),
        status: status.into(),
        owned: true,
        unread_count: 1,
        sort_ts_ms: ts,
        json_blob: serde_json::json!({
            "threadId": meta.thread_id,
            "status": status,
            "isRunning": meta.is_running,
            "needsYou": meta.needs_you,
            "totalUtf16Len": meta.total_utf16_len,
        })
        .to_string(),
    }
}

pub(crate) fn surface_to_thread_key_ffi(surface: &FfiClientSurface) -> Option<FfiThreadSessionKey> {
    match surface {
        FfiClientSurface::Thread {
            environment_id,
            thread_id,
        }
        | FfiClientSurface::Review {
            environment_id,
            thread_id,
        }
        | FfiClientSurface::Terminal {
            environment_id,
            thread_id,
            ..
        } => Some(FfiThreadSessionKey {
            environment_id: environment_id.clone(),
            thread_id: thread_id.clone(),
        }),
        FfiClientSurface::Bot {
            environment_id,
            bot_id,
        } => Some(FfiThreadSessionKey {
            environment_id: environment_id.clone(),
            thread_id: bot_id.clone(),
        }),
        FfiClientSurface::Workspace | FfiClientSurface::Background => None,
    }
}

pub(crate) fn surface_to_thread_key_core(
    surface: &goat2_client_core::ClientSurface,
) -> Option<(String, String)> {
    match surface {
        goat2_client_core::ClientSurface::Thread {
            environment_id,
            thread_id,
        }
        | goat2_client_core::ClientSurface::Review {
            environment_id,
            thread_id,
        }
        | goat2_client_core::ClientSurface::Terminal {
            environment_id,
            thread_id,
            ..
        } => Some((environment_id.clone(), thread_id.clone())),
        goat2_client_core::ClientSurface::Bot {
            environment_id,
            bot_id,
        } => Some((environment_id.clone(), bot_id.clone())),
        goat2_client_core::ClientSurface::Workspace
        | goat2_client_core::ClientSurface::Background => None,
    }
}

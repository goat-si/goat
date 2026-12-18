//! Lossless bidirectional conversions for thread sessions, streaming deltas, cards, and change batches.

use crate::workspace_ffi::records::*;
use goat2_client_core::workspace::*;

impl From<FfiThreadSessionKey> for ThreadSessionKey {
    fn from(v: FfiThreadSessionKey) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
        }
    }
}

impl From<ThreadSessionKey> for FfiThreadSessionKey {
    fn from(v: ThreadSessionKey) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
        }
    }
}

impl From<FfiTurnLifecycleStatus> for TurnLifecycleStatus {
    fn from(v: FfiTurnLifecycleStatus) -> Self {
        match v {
            FfiTurnLifecycleStatus::Idle => Self::Idle,
            FfiTurnLifecycleStatus::Running => Self::Running,
            FfiTurnLifecycleStatus::Waiting => Self::Waiting,
            FfiTurnLifecycleStatus::NeedsInput => Self::NeedsInput,
            FfiTurnLifecycleStatus::Completed => Self::Completed,
            FfiTurnLifecycleStatus::Failed => Self::Failed,
        }
    }
}

impl From<TurnLifecycleStatus> for FfiTurnLifecycleStatus {
    fn from(v: TurnLifecycleStatus) -> Self {
        match v {
            TurnLifecycleStatus::Idle => Self::Idle,
            TurnLifecycleStatus::Running => Self::Running,
            TurnLifecycleStatus::Waiting => Self::Waiting,
            TurnLifecycleStatus::NeedsInput => Self::NeedsInput,
            TurnLifecycleStatus::Completed => Self::Completed,
            TurnLifecycleStatus::Failed => Self::Failed,
        }
    }
}

impl From<FfiConversationItemKind> for ConversationItemKind {
    fn from(v: FfiConversationItemKind) -> Self {
        match v {
            FfiConversationItemKind::UserMessage => Self::UserMessage,
            FfiConversationItemKind::AssistantMessage => Self::AssistantMessage,
            FfiConversationItemKind::Reasoning => Self::Reasoning,
            FfiConversationItemKind::ToolCall => Self::ToolCall,
            FfiConversationItemKind::ToolResult => Self::ToolResult,
            FfiConversationItemKind::ApprovalCard => Self::ApprovalCard,
            FfiConversationItemKind::AskCard => Self::AskCard,
            FfiConversationItemKind::SystemNotice => Self::SystemNotice,
        }
    }
}

impl From<ConversationItemKind> for FfiConversationItemKind {
    fn from(v: ConversationItemKind) -> Self {
        match v {
            ConversationItemKind::UserMessage => Self::UserMessage,
            ConversationItemKind::AssistantMessage => Self::AssistantMessage,
            ConversationItemKind::Reasoning => Self::Reasoning,
            ConversationItemKind::ToolCall => Self::ToolCall,
            ConversationItemKind::ToolResult => Self::ToolResult,
            ConversationItemKind::ApprovalCard => Self::ApprovalCard,
            ConversationItemKind::AskCard => Self::AskCard,
            ConversationItemKind::SystemNotice => Self::SystemNotice,
        }
    }
}

impl From<FfiConversationItem> for ConversationItem {
    fn from(v: FfiConversationItem) -> Self {
        Self {
            item_id: v.item_id,
            turn_id: v.turn_id,
            kind: v.kind.into(),
            text: v.text,
            text_utf16_len: v.text_utf16_len,
            streaming: v.streaming,
            tool_name: v.tool_name,
            tool_status: v.tool_status,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<ConversationItem> for FfiConversationItem {
    fn from(v: ConversationItem) -> Self {
        Self {
            item_id: v.item_id,
            turn_id: v.turn_id,
            kind: v.kind.into(),
            text: v.text,
            text_utf16_len: v.text_utf16_len,
            streaming: v.streaming,
            tool_name: v.tool_name,
            tool_status: v.tool_status,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<FfiStreamingDelta> for StreamingDelta {
    fn from(v: FfiStreamingDelta) -> Self {
        Self {
            item_id: v.item_id,
            base: v.base,
            seq: v.seq,
            offset_utf16: v.offset_utf16,
            text: v.text,
            is_final: v.is_final,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<StreamApplyStatus> for FfiStreamApplyStatus {
    fn from(v: StreamApplyStatus) -> Self {
        match v {
            StreamApplyStatus::Applied => Self::Applied,
            StreamApplyStatus::Duplicate => Self::Duplicate,
            StreamApplyStatus::SessionNotOpen => Self::SessionNotOpen,
            StreamApplyStatus::ItemNotFound => Self::ItemNotFound,
            StreamApplyStatus::StaleBase {
                expected_base,
                got_base,
            } => Self::StaleBase {
                expected_base,
                got_base,
            },
            StreamApplyStatus::FutureBase {
                expected_base,
                got_base,
            } => Self::FutureBase {
                expected_base,
                got_base,
            },
            StreamApplyStatus::OutOfOrderSeq { last_seq, got_seq } => {
                Self::OutOfOrderSeq { last_seq, got_seq }
            }
            StreamApplyStatus::OffsetGap {
                expected_offset,
                got_offset,
            } => Self::OffsetGap {
                expected_offset,
                got_offset,
            },
            StreamApplyStatus::OffsetMismatch {
                expected_offset,
                got_offset,
            } => Self::OffsetMismatch {
                expected_offset,
                got_offset,
            },
        }
    }
}

impl From<StreamApplyOutcome> for FfiStreamApplyOutcome {
    fn from(v: StreamApplyOutcome) -> Self {
        Self {
            status: v.status.into(),
            revision: v.revision,
            current_text_utf16_len: v.current_text_utf16_len,
            needs_resync: v.needs_resync,
        }
    }
}

impl From<FfiApprovalResponseCapability> for ApprovalResponseCapability {
    fn from(v: FfiApprovalResponseCapability) -> Self {
        match v {
            FfiApprovalResponseCapability::Live => Self::Live,
            FfiApprovalResponseCapability::NotResumable => Self::NotResumable,
        }
    }
}

impl From<ApprovalResponseCapability> for FfiApprovalResponseCapability {
    fn from(v: ApprovalResponseCapability) -> Self {
        match v {
            ApprovalResponseCapability::Live => Self::Live,
            ApprovalResponseCapability::NotResumable => Self::NotResumable,
        }
    }
}

impl From<FfiPendingApprovalCard> for PendingApprovalCard {
    fn from(v: FfiPendingApprovalCard) -> Self {
        Self {
            request_id: v.request_id,
            item_id: v.item_id,
            request_kind: v.request_kind,
            title: v.title,
            detail: v.detail,
            reason: v.reason,
            app_name: v.app_name,
            options: v.options,
            response_capability: v.response_capability.into(),
            supports_feedback: v.supports_feedback,
            created_at_ms: v.created_at_ms,
        }
    }
}

impl From<PendingApprovalCard> for FfiPendingApprovalCard {
    fn from(v: PendingApprovalCard) -> Self {
        Self {
            request_id: v.request_id,
            item_id: v.item_id,
            request_kind: v.request_kind,
            title: v.title,
            detail: v.detail,
            reason: v.reason,
            app_name: v.app_name,
            options: v.options,
            response_capability: v.response_capability.into(),
            supports_feedback: v.supports_feedback,
            created_at_ms: v.created_at_ms,
        }
    }
}

impl From<FfiAskOption> for AskOption {
    fn from(v: FfiAskOption) -> Self {
        Self {
            option_id: v.option_id,
            label: v.label,
            description: v.description,
        }
    }
}

impl From<AskOption> for FfiAskOption {
    fn from(v: AskOption) -> Self {
        Self {
            option_id: v.option_id,
            label: v.label,
            description: v.description,
        }
    }
}

impl From<FfiAskQuestion> for AskQuestion {
    fn from(v: FfiAskQuestion) -> Self {
        Self {
            question_id: v.question_id,
            prompt: v.prompt,
            options: v.options.into_iter().map(Into::into).collect(),
            multi_select: v.multi_select,
            allow_free_text: v.allow_free_text,
        }
    }
}

impl From<AskQuestion> for FfiAskQuestion {
    fn from(v: AskQuestion) -> Self {
        Self {
            question_id: v.question_id,
            prompt: v.prompt,
            options: v.options.into_iter().map(Into::into).collect(),
            multi_select: v.multi_select,
            allow_free_text: v.allow_free_text,
        }
    }
}

impl From<FfiPendingAskCard> for PendingAskCard {
    fn from(v: FfiPendingAskCard) -> Self {
        Self {
            request_id: v.request_id,
            item_id: v.item_id,
            title: v.title,
            questions: v.questions.into_iter().map(Into::into).collect(),
            dismissible: v.dismissible,
            created_at_ms: v.created_at_ms,
        }
    }
}

impl From<PendingAskCard> for FfiPendingAskCard {
    fn from(v: PendingAskCard) -> Self {
        Self {
            request_id: v.request_id,
            item_id: v.item_id,
            title: v.title,
            questions: v.questions.into_iter().map(Into::into).collect(),
            dismissible: v.dismissible,
            created_at_ms: v.created_at_ms,
        }
    }
}

impl From<FfiThreadSessionSnapshot> for ThreadSessionSnapshot {
    fn from(v: FfiThreadSessionSnapshot) -> Self {
        Self {
            key: v.key.into(),
            base_revision: v.base_revision,
            turn_id: v.turn_id,
            turn_status: v.turn_status.into(),
            error_message: v.error_message,
            items: v.items.into_iter().map(Into::into).collect(),
            pending_approvals: v.pending_approvals.into_iter().map(Into::into).collect(),
            pending_asks: v.pending_asks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ThreadSessionSnapshot> for FfiThreadSessionSnapshot {
    fn from(v: ThreadSessionSnapshot) -> Self {
        Self {
            key: v.key.into(),
            base_revision: v.base_revision,
            turn_id: v.turn_id,
            turn_status: v.turn_status.into(),
            error_message: v.error_message,
            items: v.items.into_iter().map(Into::into).collect(),
            pending_approvals: v.pending_approvals.into_iter().map(Into::into).collect(),
            pending_asks: v.pending_asks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<WorkspaceChange> for FfiWorkspaceChange {
    fn from(v: WorkspaceChange) -> Self {
        match v {
            WorkspaceChange::FullResyncRequired { revision } => {
                Self::FullResyncRequired { revision }
            }
            WorkspaceChange::WorkspaceReset {
                revision,
                project_count,
                thread_count,
            } => Self::WorkspaceReset {
                revision,
                project_count,
                thread_count,
            },
            WorkspaceChange::ListInvalidated { revision } => Self::ListInvalidated { revision },
            WorkspaceChange::ProjectUpserted { revision, project } => Self::ProjectUpserted {
                revision,
                project: project.into(),
            },
            WorkspaceChange::ProjectRemoved { revision, key } => Self::ProjectRemoved {
                revision,
                key: key.into(),
            },
            WorkspaceChange::ThreadUpserted { revision, thread } => Self::ThreadUpserted {
                revision,
                thread: thread.into(),
            },
            WorkspaceChange::ThreadRemoved { revision, key } => Self::ThreadRemoved {
                revision,
                key: key.into(),
            },
            WorkspaceChange::SessionReset {
                revision,
                key,
                base_revision,
            } => Self::SessionReset {
                revision,
                key: key.into(),
                base_revision,
            },
            WorkspaceChange::SessionInvalidated {
                revision,
                key,
                base_revision,
            } => Self::SessionInvalidated {
                revision,
                key: key.into(),
                base_revision,
            },
            WorkspaceChange::SessionRemoved { revision, key } => Self::SessionRemoved {
                revision,
                key: key.into(),
            },
            WorkspaceChange::SessionItemUpserted {
                revision,
                key,
                item,
            } => Self::SessionItemUpserted {
                revision,
                key: key.into(),
                item: item.into(),
            },
            WorkspaceChange::SessionItemRemoved {
                revision,
                key,
                item_id,
            } => Self::SessionItemRemoved {
                revision,
                key: key.into(),
                item_id,
            },
            WorkspaceChange::SessionTextDelta {
                revision,
                key,
                item_id,
                base,
                offset_utf16,
                text,
                is_final,
            } => Self::SessionTextDelta {
                revision,
                key: key.into(),
                item_id,
                base,
                offset_utf16,
                text,
                is_final,
            },
            WorkspaceChange::SessionTurnUpdated {
                revision,
                key,
                turn_id,
                status,
                error_message,
            } => Self::SessionTurnUpdated {
                revision,
                key: key.into(),
                turn_id,
                status: status.into(),
                error_message,
            },
            WorkspaceChange::SessionApprovalUpserted {
                revision,
                key,
                approval,
            } => Self::SessionApprovalUpserted {
                revision,
                key: key.into(),
                approval: approval.into(),
            },
            WorkspaceChange::SessionApprovalResolved {
                revision,
                key,
                request_id,
            } => Self::SessionApprovalResolved {
                revision,
                key: key.into(),
                request_id,
            },
            WorkspaceChange::SessionAskUpserted { revision, key, ask } => {
                Self::SessionAskUpserted {
                    revision,
                    key: key.into(),
                    ask: ask.into(),
                }
            }
            WorkspaceChange::SessionAskResolved {
                revision,
                key,
                request_id,
            } => Self::SessionAskResolved {
                revision,
                key: key.into(),
                request_id,
            },
        }
    }
}

impl From<WorkspaceChangeBatch> for FfiWorkspaceChangeBatch {
    fn from(v: WorkspaceChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
            estimated_bytes: v.estimated_bytes,
        }
    }
}

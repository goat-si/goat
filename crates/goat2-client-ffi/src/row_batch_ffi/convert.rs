//! Macro-deduplicated `From` bridges between `goat2_client_core::projection` types and UniFFI
//! `Ffi*` types.

use crate::error::ClientCoreError;
use goat2_client_core::projection::{
    ApprovalDecision, EntryRow, FeedAppliedBatch, FeedApplyOutcome, FeedEntry, FeedRow,
    FeedRowKind, FeedViewCommands, FollowTitle, LiveBinding, MediaItem, MediaItemKind,
    MessageAction, OpCounts, PlanItem, PlanItemState, ProjectionError, ProjectorOptions,
    ProjectorStats, RowBatch, RowBatchDiff, RowBatchInput, RowBatchRejection, RowBody, RowOp,
    RowOpInput, RowPosition, StatusTone, TextLane, TextLaneDelta, TextLaneName, TextLaneUpdate,
    WorkStatus,
};

use super::types::*;

#[inline]
fn map_vec<A, B: From<A>>(v: Vec<A>) -> Vec<B> {
    v.into_iter().map(Into::into).collect()
}

macro_rules! impl_unit_enum_from {
    ($src:ty => $dst:ty { $($variant:ident),+ $(,)? }) => {
        impl From<$src> for $dst {
            fn from(v: $src) -> Self {
                match v {
                    $(<$src>::$variant => Self::$variant,)+
                }
            }
        }
    };
}

macro_rules! impl_unit_enum_bijective {
    ($a:ident <=> $b:ident { $($variant:ident),+ $(,)? }) => {
        impl_unit_enum_from!($a => $b { $($variant),+ });
        impl_unit_enum_from!($b => $a { $($variant),+ });
    };
}

macro_rules! convert_field {
    ($field:ident, plain) => {
        $field
    };
    ($field:ident, into) => {
        $field.into()
    };
    ($field:ident, opt_into) => {
        $field.map(Into::into)
    };
    ($field:ident, vec_into) => {
        map_vec($field)
    };
    ($field:ident, opt_vec_into) => {
        $field.map(map_vec)
    };
}

macro_rules! impl_struct_from {
    ($src:ident => $dst:ident { $($field:ident : $mode:ident),+ $(,)? }) => {
        impl From<$src> for $dst {
            fn from(v: $src) -> Self {
                let $src { $($field),+ } = v;
                Self {
                    $($field: convert_field!($field, $mode),)+
                }
            }
        }
    };
}

macro_rules! impl_struct_bijective {
    ($a:ident <=> $b:ident { $($field:ident : $mode:ident),+ $(,)? }) => {
        impl_struct_from!($a => $b { $($field : $mode),+ });
        impl_struct_from!($b => $a { $($field : $mode),+ });
    };
}

macro_rules! impl_row_body_from {
    ($src:ident => $dst:ident) => {
        impl From<$src> for $dst {
            fn from(body: $src) -> Self {
                match body {
                    $src::User {
                        pending,
                        timestamp,
                        meta,
                        actions,
                    } => Self::User {
                        pending,
                        timestamp,
                        meta,
                        actions: actions.map(map_vec),
                    },
                    $src::Assistant {
                        streaming,
                        model,
                        meta,
                        actions,
                    } => Self::Assistant {
                        streaming,
                        model,
                        meta,
                        actions: actions.map(map_vec),
                    },
                    $src::Reasoning { collapsed, label } => Self::Reasoning { collapsed, label },
                    $src::Tool {
                        title,
                        status,
                        summary,
                        collapsed,
                        finished,
                    } => Self::Tool {
                        title,
                        status: status.into(),
                        summary,
                        collapsed,
                        finished,
                    },
                    $src::Diff {
                        path,
                        additions,
                        deletions,
                        turn_id,
                    } => Self::Diff {
                        path,
                        additions,
                        deletions,
                        turn_id,
                    },
                    $src::Plan { title, items } => Self::Plan {
                        title,
                        items: map_vec(items),
                    },
                    $src::Approval {
                        request_id,
                        title,
                        detail,
                        command,
                        decisions,
                        labels,
                        resolved,
                    } => Self::Approval {
                        request_id,
                        title,
                        detail,
                        command,
                        decisions: map_vec(decisions),
                        labels,
                        resolved,
                    },
                    $src::Subagent {
                        thread_id,
                        title,
                        status,
                        detail,
                        can_steer,
                        steer_label,
                    } => Self::Subagent {
                        thread_id,
                        title,
                        status: status.into(),
                        detail,
                        can_steer,
                        steer_label,
                    },
                    $src::Artifact {
                        artifact_id,
                        title,
                        subtitle,
                        template_id,
                        template_label,
                    } => Self::Artifact {
                        artifact_id,
                        title,
                        subtitle,
                        template_id,
                        template_label,
                    },
                    $src::Media { items } => Self::Media {
                        items: map_vec(items),
                    },
                    $src::Status { tone } => Self::Status { tone: tone.into() },
                    $src::Separator { label } => Self::Separator { label },
                    $src::BotActivity {
                        thread_id,
                        title,
                        status,
                        machine,
                        detail,
                    } => Self::BotActivity {
                        thread_id,
                        title,
                        status: status.into(),
                        machine,
                        detail,
                    },
                    $src::HtmlRender {
                        uri,
                        title,
                        height,
                        preload_script,
                        theme_script,
                        restore_label,
                    } => Self::HtmlRender {
                        uri,
                        title,
                        height,
                        preload_script,
                        theme_script,
                        restore_label,
                    },
                    $src::McpApp {
                        title,
                        app_uri,
                        document,
                        frame_domains,
                        height,
                        restore_label,
                    } => Self::McpApp {
                        title,
                        app_uri,
                        document,
                        frame_domains,
                        height,
                        restore_label,
                    },
                }
            }
        }
    };
}

macro_rules! impl_row_op_from {
    ($src:ident => $dst:ident) => {
        impl From<$src> for $dst {
            fn from(op: $src) -> Self {
                match op {
                    $src::Insert { after_id, rows } => Self::Insert {
                        after_id,
                        rows: map_vec(rows),
                    },
                    $src::AppendText {
                        id,
                        lane,
                        offset,
                        text,
                        base,
                    } => Self::AppendText {
                        id,
                        lane: lane.into(),
                        offset,
                        text,
                        base,
                    },
                    $src::ReplaceText {
                        id,
                        lane,
                        base,
                        text,
                    } => Self::ReplaceText {
                        id,
                        lane: lane.into(),
                        base,
                        text,
                    },
                    $src::UpdateItem { row } => Self::UpdateItem { row: row.into() },
                    $src::Remove { ids } => Self::Remove { ids },
                    $src::ResetWindow { rows } => Self::ResetWindow {
                        rows: map_vec(rows),
                    },
                }
            }
        }
    };
}

impl From<ProjectionError> for RowProjectorError {
    fn from(err: ProjectionError) -> Self {
        match err {
            ProjectionError::InvalidRow { id, reason } => Self::InvalidRow {
                id,
                reason: reason.as_str().to_owned(),
            },
            ProjectionError::DuplicateRow { id } => Self::DuplicateRow { id },
            ProjectionError::DuplicateSection { key } => Self::DuplicateSection { key },
            ProjectionError::ChangeGap { expected, got } => Self::ChangeGap { expected, got },
            ProjectionError::TextMismatch { item_id } => Self::TextMismatch { item_id },
            ProjectionError::PendingChanges { pending } => Self::PendingChanges { pending },
            ProjectionError::ScopeRemoved => Self::ScopeRemoved,
        }
    }
}

impl From<ClientCoreError> for RowProjectorError {
    fn from(err: ClientCoreError) -> Self {
        match err {
            ClientCoreError::Poisoned => Self::Poisoned,
            other => Self::BatchTooLarge {
                reason: other.to_string(),
            },
        }
    }
}

impl_unit_enum_from!(FeedRowKind => FfiFeedRowKind {
    User, Assistant, Reasoning, Tool, Diff, Plan, Approval, Subagent,
    Artifact, Media, Status, Separator, BotActivity, HtmlRender, McpApp
});
impl_unit_enum_from!(RowBatchRejection => FfiRowBatchRejection {
    RevisionGap, OffsetMismatch, UnknownId, DuplicateId, Invalid
});
impl_unit_enum_bijective!(TextLaneName <=> FfiTextLaneName { Text, Output });
impl_unit_enum_bijective!(WorkStatus <=> FfiWorkStatus { Running, Waiting, Done, Failed });
impl_unit_enum_bijective!(StatusTone <=> FfiStatusTone { Info, Warning, Danger });
impl_unit_enum_bijective!(PlanItemState <=> FfiPlanItemState { Pending, Active, Done });
impl_unit_enum_bijective!(ApprovalDecision <=> FfiApprovalDecision {
    Accept, AcceptForSession, Decline, Cancel
});
impl_unit_enum_bijective!(MediaItemKind <=> FfiMediaItemKind { Image, Video, File });

impl_struct_bijective!(TextLane <=> FfiTextLane { base: plain, value: plain });
impl_struct_bijective!(MessageAction <=> FfiMessageAction {
    id: plain, label: plain, symbol: plain
});
impl_struct_bijective!(PlanItem <=> FfiPlanItem { text: plain, state: into });
impl_struct_bijective!(MediaItem <=> FfiMediaItem { id: plain, kind: into, label: plain });
impl_struct_bijective!(FeedRow <=> FfiFeedRow {
    id: plain, body: into, text: opt_into, output: opt_into
});
impl_struct_bijective!(RowBatch <=> FfiRowBatch {
    from_revision: plain, revision: plain, ops: vec_into, has_more: plain
});

impl_row_body_from!(RowBody => FfiRowBody);
impl_row_body_from!(FfiRowBody => RowBody);
impl_row_op_from!(RowOp => FfiRowOp);
impl_row_op_from!(FfiRowOp => RowOp);

impl_struct_from!(FfiRowBatchInput => RowBatchInput {
    header_valid: plain, from_revision: plain, revision: plain, ops: vec_into, has_more: plain
});
impl_struct_from!(RowBatchDiff => FfiRowBatchDiff {
    reset: plain, inserted: plain, removed: plain, reloaded: plain, updated: plain, text: plain
});
impl_struct_from!(RowPosition => FfiRowPosition { id: plain, position: plain });
impl_struct_from!(TextLaneUpdate => FfiTextLaneUpdate {
    id: plain, lane: into, position: plain
});
impl_struct_from!(FeedViewCommands => FfiFeedViewCommands {
    reset: plain,
    structural: plain,
    reset_forgotten_ids: plain,
    reset_kind_changed_ids: plain,
    reset_kept_same_kind_count: plain,
    reset_removed_positions_desc: plain,
    reset_inserted_positions_asc: vec_into,
    reset_rebound_positions_asc: plain,
    removed_positions_desc: plain,
    inserted_positions_asc: vec_into,
    updated_positions: vec_into,
    text_updates: vec_into,
    prepended: plain,
    changes_content_size: plain
});
impl_struct_from!(FeedAppliedBatch => FfiFeedAppliedBatch {
    from_revision: plain,
    revision: plain,
    diff: into,
    commands: into,
    reset_rows: vec_into,
    ordered_ids: plain,
    changed_rows: vec_into,
    text_deltas: vec_into
});
impl_struct_from!(FfiProjectorOptions => ProjectorOptions {
    markdown: plain, show_unlisted_replies: plain
});
impl_struct_from!(FfiLiveBinding => LiveBinding {
    source_thread: plain, item_id: plain, run_id: plain
});
impl_struct_from!(FfiEntryRow => EntryRow {
    key: plain, body: into, text: opt_into, output: opt_into, live: opt_into, hide_while_blank: plain
});
impl_struct_from!(FfiFollowTitle => FollowTitle {
    environment_id: plain, thread_id: plain, title: plain
});
impl_struct_from!(OpCounts => FfiOpCounts {
    insert: plain,
    append_text: plain,
    replace_text: plain,
    update_item: plain,
    remove: plain,
    reset_window: plain
});
impl_struct_from!(ProjectorStats => FfiProjectorStats {
    rows: plain,
    streams: plain,
    queued_ops: plain,
    revision: plain,
    ops: into,
    order_diffs: plain
});

impl From<FfiRowOpInput> for RowOpInput {
    fn from(op: FfiRowOpInput) -> Self {
        match op {
            FfiRowOpInput::Valid { op } => Self::Valid(op.into()),
            FfiRowOpInput::Invalid => Self::Invalid,
        }
    }
}

impl From<TextLaneDelta> for FfiTextLaneDelta {
    fn from(d: TextLaneDelta) -> Self {
        match d {
            TextLaneDelta::Append {
                id,
                lane,
                position,
                text,
                base,
            } => Self::Append {
                id,
                lane: lane.into(),
                position,
                text,
                base,
            },
            TextLaneDelta::Replace {
                id,
                lane,
                position,
                base,
                value,
            } => Self::Replace {
                id,
                lane: lane.into(),
                position,
                base,
                value,
            },
        }
    }
}

impl From<FeedApplyOutcome> for FfiFeedApplyOutcome {
    fn from(o: FeedApplyOutcome) -> Self {
        match o {
            FeedApplyOutcome::Applied { batch } => Self::Applied {
                batch: batch.into(),
            },
            FeedApplyOutcome::Rejected {
                reason,
                op_index,
                revision,
            } => Self::Rejected {
                reason: reason.into(),
                op_index,
                revision,
            },
        }
    }
}

impl From<FfiFeedEntry> for FeedEntry {
    fn from(e: FfiFeedEntry) -> Self {
        match e {
            FfiFeedEntry::Row { row } => Self::Row(row.into()),
            FfiFeedEntry::ChildCards {
                parent_thread_id,
                steer_label,
            } => Self::ChildCards {
                parent_thread_id,
                steer_label,
            },
            FfiFeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            } => Self::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            },
            FfiFeedEntry::FollowedThreads {
                bot_id,
                titles,
                fallback_title,
            } => Self::FollowedThreads {
                bot_id,
                titles: map_vec(titles),
                fallback_title,
            },
        }
    }
}

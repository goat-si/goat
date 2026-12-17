//! Wire-to-core board snapshot and update conversion for [super::BoardProjectorHandle].

use goat2_client_core::projection::board::{
    BoardAuthor, BoardChannelRecord, BoardDeliveryState, BoardEventKind, BoardEventRecord,
    BoardGoalRecord, BoardMemberRecord, BoardMemberStatus, BoardMembershipOrigin,
    BoardOutcomeRecord, BoardPlanRecord, BoardReceiptRecord, BoardScopeKey, BoardSnapshot,
    BoardSummaryRecord, BoardSystemNote, BoardTrustPartition, BoardUpdateInput,
};
use goat2_contracts::board as wire;
use serde::Deserialize;

use super::FfiBoardRejection;

/// What `reset_snapshot_json` takes: one board read plus what the client fetched with it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BoardSnapshotJson {
    #[serde(default)]
    channels: Vec<wire::BoardChannel>,
    read: wire::BoardReadResult,
    #[serde(default)]
    members: Option<wire::BoardMembersResult>,
    #[serde(default)]
    plan: Option<wire::BoardPlanReadResult>,
    #[serde(default)]
    summary: Option<wire::BoardSummary>,
    #[serde(default)]
    receipts: Vec<wire::BoardDeliveryReceipt>,
    #[serde(default)]
    viewer_member_id: Option<String>,
    #[serde(default)]
    last_read_seq: u64,
}

fn kind_from_wire(kind: wire::BoardEventKind) -> BoardEventKind {
    match kind {
        wire::BoardEventKind::Instruction => BoardEventKind::Instruction,
        wire::BoardEventKind::Ask => BoardEventKind::Ask,
        wire::BoardEventKind::Answer => BoardEventKind::Answer,
        wire::BoardEventKind::Progress => BoardEventKind::Progress,
        wire::BoardEventKind::Done => BoardEventKind::Done,
        wire::BoardEventKind::Blocked => BoardEventKind::Blocked,
        wire::BoardEventKind::Emergency => BoardEventKind::Emergency,
        wire::BoardEventKind::DecisionRef => BoardEventKind::DecisionRef,
        wire::BoardEventKind::System => BoardEventKind::System,
        wire::BoardEventKind::Unknown(name) => BoardEventKind::Other(name),
    }
}

fn member_from_wire(member: wire::BoardMembership) -> BoardMemberRecord {
    BoardMemberRecord {
        member_id: member.member_id.0,
        alias: member.alias,
        host_name: member.host_name,
        channels: member.channels,
        muted: member.muted,
        last_post_seq: member.last_post_seq,
        status: member.status.map(|s| match s {
            wire::BoardMemberStatus::Working => BoardMemberStatus::Working,
            wire::BoardMemberStatus::Waiting => BoardMemberStatus::Waiting,
            wire::BoardMemberStatus::Done => BoardMemberStatus::Done,
            wire::BoardMemberStatus::Muted => BoardMemberStatus::Muted,
        }),
        thread_key: member.thread_key.as_str().to_owned(),
        origin: match member.origin {
            wire::BoardMembershipOrigin::Owner => BoardMembershipOrigin::Owner,
            wire::BoardMembershipOrigin::ImplicitChild => BoardMembershipOrigin::ImplicitChild,
            wire::BoardMembershipOrigin::ExplicitJoin => BoardMembershipOrigin::ExplicitJoin,
        },
        membership_generation: member.membership_generation,
        joined_at_seq: member.joined_at_seq,
        active: member.active,
        last_read_seq: member.last_read_seq,
        trust_partition: match member.trust_partition {
            wire::BoardTrustPartition::Personal => BoardTrustPartition::Personal,
            wire::BoardTrustPartition::External => BoardTrustPartition::External,
        },
    }
}

fn event_from_wire(event: wire::BoardEvent) -> BoardEventRecord {
    BoardEventRecord {
        board_id: event.board_id.0,
        channel: event.channel,
        outcome_id: event.outcome_id,
        epoch: event.epoch.0,
        seq: event.seq,
        event_id: event.event_id.0,
        author: match event.author {
            wire::BoardPrincipal::Person => BoardAuthor::Person,
            wire::BoardPrincipal::Member { member_id } => BoardAuthor::Member {
                member_id: member_id.0,
            },
            wire::BoardPrincipal::System => BoardAuthor::System,
        },
        kind: kind_from_wire(event.kind),
        text: event.text,
        to: event.to.into_iter().map(|id| id.0).collect(),
        broadcast: event.broadcast,
        reply_to: event.reply_to.map(|id| id.0),
        root_event_id: event.root_event_id.0,
        hop: event.hop,
        membership_generation: event.membership_generation,
        urgent: event.urgent,
        attachment_ids: event.attachment_ids.into_iter().map(|id| id.0).collect(),
        untrusted_source: match event.provenance {
            wire::BoardProvenance::Trusted => None,
            wire::BoardProvenance::UntrustedData { source } => Some(source),
        },
        created_at: event.created_at,
        system: event.system.map(|change| match change {
            wire::BoardSystemChange::MemberJoined { membership } => BoardSystemNote::MemberJoined {
                member: member_from_wire(membership),
            },
            wire::BoardSystemChange::MemberLeft {
                member_id,
                membership_generation,
            } => BoardSystemNote::MemberLeft {
                member_id: member_id.0,
                membership_generation,
            },
            wire::BoardSystemChange::Tombstoned => BoardSystemNote::Tombstoned,
        }),
    }
}

fn plan_from_wire(plan: wire::BoardPlan) -> BoardPlanRecord {
    BoardPlanRecord {
        board_id: plan.board_id.0,
        revision: plan.revision,
        goal: plan.goal.map(|goal| BoardGoalRecord {
            title: goal.title,
            line: goal.line,
        }),
        outcomes: plan
            .outcomes
            .into_iter()
            .map(|outcome| BoardOutcomeRecord {
                channel: outcome.channel,
                members: outcome.members,
                id: outcome.id,
                text: outcome.text,
            })
            .collect(),
        updated_at: plan.updated_at,
    }
}

fn summary_from_wire(summary: wire::BoardSummary) -> BoardSummaryRecord {
    BoardSummaryRecord {
        board_id: summary.board_id.0,
        channels_revision: summary.channels_revision,
        owner_thread_id: summary.owner_thread_id.as_str().to_owned(),
        epoch: summary.epoch.0,
        high_water: summary.high_water,
        retained_from_seq: summary.retained_from_seq,
        active_member_count: summary.active_member_count,
        plan_revision: summary.plan_revision,
        last_event_at: summary.last_event_at,
        tombstoned: summary.tombstoned,
        read_only: summary.read_only,
    }
}

fn receipt_from_wire(receipt: wire::BoardDeliveryReceipt) -> BoardReceiptRecord {
    BoardReceiptRecord {
        event_id: receipt.event_id.0,
        member_id: receipt.member_id.0,
        state: match receipt.state {
            wire::BoardDeliveryState::Posted => BoardDeliveryState::Posted,
            wire::BoardDeliveryState::Queued => BoardDeliveryState::Queued,
            wire::BoardDeliveryState::Accepted => BoardDeliveryState::Accepted,
            wire::BoardDeliveryState::Read => BoardDeliveryState::Read,
            wire::BoardDeliveryState::Resolved => BoardDeliveryState::Resolved,
        },
        updated_at: receipt.updated_at,
    }
}

fn channel_from_wire(c: wire::BoardChannel) -> BoardChannelRecord {
    BoardChannelRecord {
        name: c.name,
        topic: c.topic,
        archived: c.archived,
        subscribers: c.subscribers.into_iter().map(|id| id.0).collect(),
        created_at: c.created_at,
        ..Default::default()
    }
}

pub(super) fn update_from_wire(
    scope: &BoardScopeKey,
    update: wire::BoardUpdate,
) -> Result<BoardUpdateInput, FfiBoardRejection> {
    Ok(match update {
        wire::BoardUpdate::Channels {
            board_id,
            revision,
            channels,
        } => BoardUpdateInput::Channels {
            board_id: board_id.0,
            revision,
            channels: channels.into_iter().map(channel_from_wire).collect(),
        },
        wire::BoardUpdate::Event { event } => {
            BoardUpdateInput::Event(Box::new(event_from_wire(*event)))
        }
        wire::BoardUpdate::Member { membership } => {
            BoardUpdateInput::Member(member_from_wire(membership))
        }
        wire::BoardUpdate::Receipt { board_id, receipt } => BoardUpdateInput::Receipt {
            board_id: board_id.0,
            receipt: receipt_from_wire(receipt),
        },
        wire::BoardUpdate::Plan { plan } => BoardUpdateInput::Plan(plan_from_wire(plan)),
        wire::BoardUpdate::Summary { summary } => {
            BoardUpdateInput::Summary(summary_from_wire(summary))
        }
        wire::BoardUpdate::Resync { board_id, error } => {
            if board_id.as_str() != scope.board_id {
                return Err(FfiBoardRejection::BoardMismatch {
                    expected: scope.board_id.clone(),
                    got: board_id.0,
                });
            }
            let code = serde_json::to_value(error.code)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "resync".to_owned());
            return Err(FfiBoardRejection::ResyncRequired {
                code,
                retained_from_seq: error.retained_from_seq,
                current_epoch: error.current_epoch.map(|epoch| epoch.0),
            });
        }
    })
}

pub(super) fn snapshot_from_wire(
    scope: &BoardScopeKey,
    snapshot: BoardSnapshotJson,
) -> Result<BoardSnapshot, FfiBoardRejection> {
    if let Some(members) = &snapshot.members
        && members.board_id.as_str() != scope.board_id
    {
        return Err(FfiBoardRejection::BoardMismatch {
            expected: scope.board_id.clone(),
            got: members.board_id.0.clone(),
        });
    }
    let read = snapshot.read;
    let channels = if snapshot.channels.is_empty() {
        snapshot
            .members
            .as_ref()
            .map(|m| m.channels.clone())
            .unwrap_or_default()
    } else {
        snapshot.channels
    };
    Ok(BoardSnapshot {
        channels: channels.into_iter().map(channel_from_wire).collect(),
        board_id: read.board_id.0,
        epoch: read.epoch.0,
        high_water: read.high_water,
        retained_from_seq: read.retained_from_seq,
        next_after_seq: read.next_after_seq,
        more: read.more,
        events: read.events.into_iter().map(event_from_wire).collect(),
        members: snapshot
            .members
            .map(|members| members.members.into_iter().map(member_from_wire).collect()),
        plan: snapshot.plan.map(|plan| plan_from_wire(plan.plan)),
        summary: snapshot.summary.map(summary_from_wire),
        receipts: snapshot
            .receipts
            .into_iter()
            .map(receipt_from_wire)
            .collect(),
        viewer_member_id: snapshot.viewer_member_id,
        last_read_seq: snapshot.last_read_seq,
    })
}

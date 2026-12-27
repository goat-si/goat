//! Exhaustive compile-time router over ALL 87 `goat2_contracts::subscribe::HostFrame` variants.
//!
//! Structural invariant: `route_host_frame` matches every variant of
//! [`goat2_contracts::subscribe::HostFrame`] with **zero** wildcard catch-alls (`_ =>`). Adding a
//! new `HostFrame` variant to `goat2-contracts` without routing it here is a hard compile error,
//! eliminating silent frame drops on iOS and Android (Wave 19-R R-19C: 19 Android-dropped frames,
//! iOS-dropped `attention`, and 9 frames dropped by both).

use goat2_contracts::subscribe::HostFrame;

use super::types::{HostFrameParseError, HostFrameRouteKind, NormalizedHostFrame};

fn sat_u32(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// The contract reads a missing `tabsComplete` as false. This tells the two apart.
fn stated_tabs_complete(raw_json: &str) -> Option<bool> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Marker {
        tabs_complete: Option<bool>,
    }
    serde_json::from_str::<Marker>(raw_json).ok()?.tabs_complete
}

/// Decode a raw UTF-8 JSON frame into [`goat2_contracts::subscribe::HostFrame`] and route it
/// through the exhaustive 87-variant matcher.
pub fn parse_and_route_host_frame(
    raw_json: &str,
) -> Result<NormalizedHostFrame, HostFrameParseError> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Err(HostFrameParseError::EmptyInput);
    }
    match serde_json::from_str::<HostFrame>(trimmed) {
        Ok(frame) => Ok(route_host_frame(&frame, raw_json)),
        Err(decode_err) => match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(val) => {
                let wire_type = val
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                Err(HostFrameParseError::ContractDecodeFailed {
                    wire_type,
                    reason: decode_err.to_string(),
                })
            }
            Err(json_err) => Err(HostFrameParseError::InvalidJson(json_err.to_string())),
        },
    }
}

/// Exhaustively route a decoded [`HostFrame`] into a typed [`NormalizedHostFrame`].
///
/// Zero wildcard (`_ =>`) arms are permitted: any future `HostFrame` addition breaks compilation
/// here until explicitly routed.
pub fn route_host_frame(frame: &HostFrame, raw_json: &str) -> NormalizedHostFrame {
    match frame {
        HostFrame::Projects { sub_id, projects } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::Projects, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(projects.len()));
            out
        }
        HostFrame::ThreadGroups {
            sub_id,
            groups,
            has_more,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadGroups, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(groups.len()));
            out.ok = *has_more;
            out
        }
        HostFrame::ExternalJobs { sub_id, active, .. } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ExternalJobs, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(active.len()));
            out
        }
        HostFrame::Providers {
            sub_id,
            machine,
            providers,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::Providers, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.count = Some(sat_u32(providers.len()));
            out
        }
        HostFrame::Inbox { sub_id, items, .. } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::Inbox, raw_json).with_sub_id(sub_id);
            out.count = Some(sat_u32(items.len()));
            out
        }
        HostFrame::Attention {
            sub_id,
            events,
            gap,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::Attention, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(events.len()));
            out.requires_resync = gap.is_some();
            out
        }
        HostFrame::Settings {
            sub_id, machine, ..
        } => NormalizedHostFrame::base(HostFrameRouteKind::Settings, raw_json)
            .with_sub_id(sub_id)
            .with_machine(machine.as_ref()),
        HostFrame::CardsReset {
            sub_id,
            epoch,
            machine,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardsReset, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.epoch = Some(epoch.as_str().to_owned());
            out.requires_resync = true;
            out
        }
        HostFrame::CardChanged { sub_id, card } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardChanged, raw_json)
                .with_sub_id(sub_id)
                .with_machine(card.machine.as_ref());
            out.thread_id = Some(card.id.as_str().to_owned());
            out.bot_id = card.bot_id.as_ref().map(|b| b.as_str().to_owned());
            out.sequence = Some(card.card_seq);
            out.count = Some(1);
            out
        }
        HostFrame::CardPage {
            sub_id,
            pages,
            node_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardPage, raw_json)
                .with_sub_id(sub_id);
            out.machine_node_id = node_id.clone();
            out.count = Some(sat_u32(pages.len()));
            out
        }
        HostFrame::GroupRollups {
            sub_id,
            node_id,
            epoch,
            seq,
            rows,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::GroupRollups, raw_json)
                .with_sub_id(sub_id);
            out.machine_node_id = node_id.clone();
            out.epoch = Some(epoch.as_str().to_owned());
            out.sequence = Some(*seq);
            out.count = Some(sat_u32(rows.len()));
            out
        }
        HostFrame::CardsChanged { sub_id, cards } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardsChanged, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(cards.len()));
            if let [only] = cards.as_slice() {
                out.thread_id = Some(only.id.as_str().to_owned());
                out.bot_id = only.bot_id.as_ref().map(|b| b.as_str().to_owned());
                out.sequence = Some(only.card_seq);
            }
            if let Some(first_machine) = cards.first().and_then(|c| c.machine.as_ref())
                && cards.iter().all(|c| {
                    c.machine
                        .as_ref()
                        .is_some_and(|m| m.node_id == first_machine.node_id)
                })
            {
                out.machine_node_id = Some(first_machine.node_id.clone());
                out.machine_name = Some(first_machine.name.clone());
            }
            out
        }
        HostFrame::CardRemoved {
            machine,
            sub_id,
            thread_id,
            card_seq,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardRemoved, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.sequence = Some(*card_seq);
            out
        }
        HostFrame::CardsCaughtUp {
            sub_id,
            cursor,
            delta,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CardsCaughtUp, raw_json)
                .with_sub_id(sub_id);
            out.epoch = Some(cursor.epoch.as_str().to_owned());
            out.sequence = Some(cursor.card_seq);
            out.ok = Some(*delta);
            out
        }
        HostFrame::MeshHello { machine, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::MeshHello, raw_json)
                .with_machine(Some(machine))
        }
        HostFrame::PhoneHello {
            environment_id,
            label,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::PhoneHello, raw_json);
            out.machine_node_id = Some(environment_id.clone());
            out.machine_name = Some(label.clone());
            out
        }
        HostFrame::ThreadReset {
            machine,
            sub_id,
            thread_id,
            epoch,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadReset, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.epoch = Some(epoch.as_str().to_owned());
            out.requires_resync = true;
            out
        }
        HostFrame::ThreadEvent {
            machine,
            sub_id,
            thread_id,
            line,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadEvent, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.sequence = Some(line.seq);
            out.count = Some(1);
            out
        }
        HostFrame::ThreadEventBatch {
            machine,
            sub_id,
            thread_id,
            lines,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadEventBatch, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.sequence = lines.last().map(|l| l.seq);
            out.count = Some(sat_u32(lines.len()));
            out
        }
        HostFrame::ThreadUsage {
            machine,
            sub_id,
            thread_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadUsage, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::PromptSuggestion {
            machine,
            sub_id,
            thread_id,
            suggestion,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::PromptSuggestion, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.ok = Some(suggestion.is_some());
            out
        }
        HostFrame::ThreadLiveWork {
            machine,
            sub_id,
            thread_id,
            work,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadLiveWork, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.count = Some(work.total);
            out
        }
        HostFrame::ThreadCaughtUp {
            machine,
            sub_id,
            thread_id,
            cursor,
            replay_gap,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ThreadCaughtUp, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.epoch = Some(cursor.epoch.as_str().to_owned());
            out.sequence = Some(cursor.seq);
            out.has_replay_gap = replay_gap.is_some();
            out
        }
        HostFrame::BrowserTabOwner {
            machine,
            sub_id,
            thread_id,
            sequence,
            closed,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::BrowserTabOwner, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.sequence = Some(*sequence);
            out.ok = Some(!*closed);
            out
        }
        HostFrame::BrowserTabOwnersCaughtUp {
            sub_id,
            thread_id,
            owner_epoch,
            tabs_complete,
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::BrowserTabOwnersCaughtUp, raw_json)
                    .with_sub_id(sub_id);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.epoch = owner_epoch.clone();
            out.tabs_complete = if *tabs_complete {
                Some(true)
            } else {
                stated_tabs_complete(raw_json)
            };
            out
        }
        HostFrame::AgentCursor {
            machine,
            sub_id,
            thread_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::AgentCursor, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::ItemStarted {
            machine,
            sub_id,
            thread_id,
            item,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ItemStarted, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.item_id = Some(item.id.as_str().to_owned());
            out
        }
        HostFrame::TextAppend {
            machine,
            sub_id,
            thread_id,
            item_id,
            offset,
            replace,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TextAppend, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.item_id = Some(item_id.as_str().to_owned());
            out.sequence = Some(*offset);
            out.ok = Some(*replace);
            out
        }
        HostFrame::Page {
            machine,
            req_id,
            thread_id,
            lines,
            has_more,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::Page, raw_json)
                .with_req_id(req_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.count = Some(sat_u32(lines.len()));
            out.ok = Some(*has_more);
            out
        }
        HostFrame::ThreadFindMatches {
            machine,
            req_id,
            thread_id,
            total,
            scanned_through_seq,
            ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::ThreadFindMatches, raw_json)
                    .with_req_id(req_id)
                    .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.count = Some(*total);
            out.sequence = Some(*scanned_through_seq);
            out
        }
        HostFrame::HistoryBackfill {
            machine,
            req_id,
            thread_id,
            lines,
            has_more,
            next_before_seq,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::HistoryBackfill, raw_json)
                .with_req_id(req_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.count = Some(sat_u32(lines.len()));
            out.ok = Some(*has_more);
            out.sequence = *next_before_seq;
            out
        }
        HostFrame::ProjectClones { sub_id, clones } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ProjectClones, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(clones.len()));
            out
        }
        HostFrame::StorageCleanupReport { sub_id, report } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::StorageCleanupReport, raw_json)
                    .with_sub_id(sub_id);
            out.ok = Some(report.is_some());
            out
        }
        HostFrame::StorageCleanupRun { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::StorageCleanupRun, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::ArtifactUpdated {
            sub_id,
            artifact,
            deleted,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ArtifactUpdated, raw_json)
                .with_sub_id(sub_id);
            out.thread_id = artifact.thread_id.as_ref().map(|t| t.as_str().to_owned());
            out.ok = Some(!*deleted);
            out
        }
        HostFrame::Fleet { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::Fleet, raw_json).with_sub_id(sub_id)
        }
        HostFrame::FleetSummary {
            sub_id,
            seq,
            machines,
            home_node_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::FleetSummary, raw_json)
                .with_sub_id(sub_id);
            out.sequence = Some(*seq);
            out.count = Some(sat_u32(machines.len()));
            out.machine_node_id = home_node_id.clone();
            out
        }
        HostFrame::FleetDelta {
            sub_id,
            seq,
            updated,
            removed,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::FleetDelta, raw_json)
                .with_sub_id(sub_id);
            out.sequence = Some(*seq);
            out.count = Some(sat_u32(updated.len().saturating_add(removed.len())));
            out
        }
        HostFrame::FleetUsage {
            sub_id,
            seq,
            machines,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::FleetUsage, raw_json)
                .with_sub_id(sub_id);
            out.sequence = Some(*seq);
            out.count = Some(sat_u32(machines.len()));
            out
        }
        HostFrame::FleetUsageDelta {
            sub_id,
            seq,
            updated,
            removed,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::FleetUsageDelta, raw_json)
                .with_sub_id(sub_id);
            out.sequence = Some(*seq);
            out.count = Some(sat_u32(updated.len().saturating_add(removed.len())));
            out
        }
        HostFrame::MemoryStatus { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::MemoryStatus, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::Usage { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::Usage, raw_json).with_sub_id(sub_id)
        }
        HostFrame::HostStatus { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::HostStatus, raw_json).with_sub_id(sub_id)
        }
        HostFrame::Phones { sub_id, phones } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::Phones, raw_json).with_sub_id(sub_id);
            out.count = Some(sat_u32(phones.len()));
            out
        }
        HostFrame::PhonePairing { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::PhonePairing, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::PhonePairingEnded { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::PhonePairingEnded, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::PhoneInviteEnded { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::PhoneInviteEnded, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::MachineCheckCode { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::MachineCheckCode, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::MachineCheckEnded { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::MachineCheckEnded, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::NotificationDismissed {
            sequence,
            thread_id,
            badge_count,
            thread_open_asks,
            ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::NotificationDismissed, raw_json);
            out.sequence = Some(*sequence);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.count = Some(badge_count.unwrap_or(*thread_open_asks));
            out
        }
        HostFrame::TemporaryWebSessionAlert { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::TemporaryWebSessionAlert, raw_json)
        }
        HostFrame::PhoneAlert {
            thread_id, bot_id, ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::PhoneAlert, raw_json);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out.bot_id = bot_id.clone();
            out
        }
        HostFrame::PushSealKey { req_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::PushSealKey, raw_json).with_req_id(req_id)
        }
        HostFrame::VcsCommits {
            machine,
            req_id,
            thread_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::VcsCommits, raw_json)
                .with_req_id(req_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::VcsDiff {
            machine,
            req_id,
            thread_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::VcsDiff, raw_json)
                .with_req_id(req_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::VcsPatch {
            machine,
            req_id,
            thread_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::VcsPatch, raw_json)
                .with_req_id(req_id)
                .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::VcsDiffFileContents {
            machine,
            req_id,
            thread_id,
            ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::VcsDiffFileContents, raw_json)
                    .with_req_id(req_id)
                    .with_machine(machine.as_ref());
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::CheckpointRestore {
            req_id, thread_id, ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::CheckpointRestore, raw_json)
                    .with_req_id(req_id);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::CheckpointRedo {
            req_id, thread_id, ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CheckpointRedo, raw_json)
                .with_req_id(req_id);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::GitActionProgress {
            machine,
            req_id,
            cwd,
            ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::GitActionProgress, raw_json)
                    .with_req_id(req_id)
                    .with_machine(machine.as_ref());
            out.cwd = Some(cwd.clone());
            out
        }
        HostFrame::Error {
            sub_id,
            req_id,
            code,
            message,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::Error, raw_json);
            out.sub_id = sub_id.clone();
            out.req_id = req_id.clone();
            out.ok = Some(false);
            out.error_code = Some(code.clone());
            out.error_message = Some(message.clone());
            out
        }
        HostFrame::Ping { at: _ } => NormalizedHostFrame::base(HostFrameRouteKind::Ping, raw_json),
        HostFrame::ClientPong { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::ClientPong, raw_json)
        }
        HostFrame::CommandResult {
            req_id, ok, error, ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::CommandResult, raw_json)
                .with_req_id(req_id);
            out.ok = Some(*ok);
            if let Some(err) = error {
                out.error_code = serde_json::to_value(err.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                out.error_message = Some(err.message.clone());
            }
            out
        }
        HostFrame::BotChanged { sub_id, bot } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::BotChanged, raw_json)
                .with_sub_id(sub_id);
            out.bot_id = Some(bot.bot_id.as_str().to_owned());
            out
        }
        HostFrame::BotRemoved { sub_id, bot_id } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::BotRemoved, raw_json)
                .with_sub_id(sub_id);
            out.bot_id = Some(bot_id.as_str().to_owned());
            out
        }
        HostFrame::BotWorkChanged {
            sub_id,
            bot_id,
            rows,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::BotWorkChanged, raw_json)
                .with_sub_id(sub_id);
            out.bot_id = Some(bot_id.as_str().to_owned());
            out.count = Some(sat_u32(rows.len()));
            out
        }
        HostFrame::ProactiveChanged { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::ProactiveChanged, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::TerminalOutput {
            sub_id,
            terminal_id,
            cursor,
            gap,
            reset,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TerminalOutput, raw_json)
                .with_sub_id(sub_id);
            out.terminal_id = Some(terminal_id.clone());
            out.epoch = Some(cursor.epoch.to_string());
            out.sequence = Some(cursor.position);
            out.requires_resync = *gap == Some(true) || *reset == Some(true);
            out
        }
        HostFrame::TerminalExited {
            sub_id,
            terminal_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TerminalExited, raw_json)
                .with_sub_id(sub_id);
            out.terminal_id = Some(terminal_id.clone());
            out
        }
        HostFrame::TerminalResized {
            sub_id,
            terminal_id,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TerminalResized, raw_json)
                .with_sub_id(sub_id);
            out.terminal_id = Some(terminal_id.clone());
            out
        }
        HostFrame::TerminalStatus {
            sub_id,
            terminal_id,
            live,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TerminalStatus, raw_json)
                .with_sub_id(sub_id);
            out.terminal_id = Some(terminal_id.clone());
            out.ok = Some(*live);
            out
        }
        HostFrame::TerminalResume {
            sub_id,
            terminal_id,
            cursor,
            resumed,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::TerminalResume, raw_json)
                .with_sub_id(sub_id);
            out.terminal_id = Some(terminal_id.clone());
            out.epoch = Some(cursor.epoch.to_string());
            out.sequence = Some(cursor.position);
            out.ok = Some(*resumed);
            out
        }
        HostFrame::WorkspaceWatching {
            sub_id,
            directories,
            ..
        } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::WorkspaceWatching, raw_json)
                    .with_sub_id(sub_id);
            out.count = Some(sat_u32(directories.len()));
            out.cwd = directories.first().cloned();
            out
        }
        HostFrame::WorkspaceChanged {
            sub_id,
            directories,
            overflow,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::WorkspaceChanged, raw_json)
                .with_sub_id(sub_id);
            out.count = Some(sat_u32(directories.len()));
            out.cwd = directories.first().cloned();
            out.requires_resync = *overflow == Some(true);
            out
        }
        HostFrame::ScreenTabRequest { id, .. } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ScreenTabRequest, raw_json);
            out.req_id = Some(id.as_str().to_owned());
            out
        }
        HostFrame::ScreenBrowserPolicy { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::ScreenBrowserPolicy, raw_json)
        }
        HostFrame::ScreenTabCancel { id } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ScreenTabCancel, raw_json);
            out.req_id = Some(id.as_str().to_owned());
            out
        }
        HostFrame::ShowPermissionGuide { id, .. } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::ShowPermissionGuide, raw_json);
            out.req_id = Some(id.as_str().to_owned());
            out
        }
        HostFrame::ClosePermissionGuide { id } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::ClosePermissionGuide, raw_json);
            out.req_id = Some(id.as_str().to_owned());
            out
        }
        HostFrame::PullRequestChanged { sub_id, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::PullRequestChanged, raw_json)
                .with_sub_id(sub_id)
        }
        HostFrame::VcsStatusChanged {
            machine,
            sub_id,
            cwd,
            revision,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::VcsStatusChanged, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.cwd = Some(cwd.clone());
            out.sequence = Some(*revision);
            out
        }
        HostFrame::VcsBranchChanged {
            machine,
            sub_id,
            cwd,
            is_repo,
            ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::VcsBranchChanged, raw_json)
                .with_sub_id(sub_id)
                .with_machine(machine.as_ref());
            out.cwd = Some(cwd.clone());
            out.ok = Some(*is_repo);
            out
        }
        HostFrame::PullRequestRefreshes { sub_id, epoch } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::PullRequestRefreshes, raw_json)
                    .with_sub_id(sub_id);
            out.sequence = Some(*epoch);
            out.epoch = Some(epoch.to_string());
            out
        }
        HostFrame::ComputerUseState {
            emergency_stopped, ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::ComputerUseState, raw_json);
            out.ok = Some(!*emergency_stopped);
            out
        }
        HostFrame::AppearanceUpdated { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::AppearanceUpdated, raw_json)
        }
        HostFrame::KeybindingsUpdated { rules } => {
            let mut out =
                NormalizedHostFrame::base(HostFrameRouteKind::KeybindingsUpdated, raw_json);
            out.count = Some(sat_u32(rules.len()));
            out
        }
        HostFrame::SignInChanged { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::SignInChanged, raw_json)
        }
        HostFrame::PreviewFrame {
            sub_id, thread_id, ..
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::PreviewFrame, raw_json)
                .with_sub_id(sub_id);
            out.thread_id = Some(thread_id.as_str().to_owned());
            out
        }
        HostFrame::LiveViewControlChanged { machine, .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::LiveViewControlChanged, raw_json)
                .with_machine(machine.as_ref())
        }
        HostFrame::LiveViewRemoteChanged { .. } => {
            NormalizedHostFrame::base(HostFrameRouteKind::LiveViewRemoteChanged, raw_json)
        }
        HostFrame::BoardUpdate {
            board_id,
            update,
            machine,
        } => {
            let mut out = NormalizedHostFrame::base(HostFrameRouteKind::BoardUpdate, raw_json)
                .with_machine(machine.as_ref());
            out.board_id = Some(board_id.as_str().to_owned());
            if let goat2_contracts::BoardUpdate::Resync { error, .. } = update {
                out.requires_resync = true;
                out.error_code = serde_json::to_value(error.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                out.error_message = Some(error.message.clone());
            }
            out
        }
    }
}

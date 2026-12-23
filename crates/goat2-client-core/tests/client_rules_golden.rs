//! Replays the shared rule vectors (`tests/fixtures/client-rules.json`) through the Rust client core. The same file
//! runs through the TypeScript rules in `packages/goat2-client/src/clientRulesGolden.test.ts`; the pairs are listed in
//! `scripts/client-parity-pairs.json`. A case that fails here and passes there is a difference between the two cores.

use goat2_client_core::composer_subagent::{
    ComposerSurface, ComposerTriggerKind, detect_composer_trigger, serialize_composer_file_link,
};
use goat2_client_core::domains::artifacts::{
    ARTIFACT_MAX_PINNED_VERSIONS, ArtifactVersionRecord, pin_toggle,
};
use goat2_client_core::domains::bot_session::approvals::parse_approvals_from_page_json;
use goat2_client_core::domains::bot_session::projections::run_status_presentation;
use goat2_client_core::domains::conversation_find::find_text::find_utf16_highlight_spans;
use goat2_client_core::domains::conversation_find::wire::{
    HISTORY_CONTEXT_MESSAGES, HISTORY_HITS_PER_THREAD, HISTORY_PAGE_SIZE,
};
use goat2_client_core::domains::prs::{
    PrChecksFilter, PrDraftFilter, PrReviewFilter, parse_pull_request_query,
};
use goat2_client_core::domains::terminal::{TerminalBinaryCodecError, decode_terminal_output};
use goat2_client_core::feed_projection::pagination::{
    ProjectedReplayGap, advance_replay_gap, merge_replay_gap,
};
use goat2_client_core::feed_projection::project_usage_limit_recovery;
use goat2_client_core::indexes::{
    decode_remote_machine_thread_id, encode_remote_machine_thread_id,
};
use goat2_client_core::internal_delivery::remote_reports::parse_remote_reports;
use goat2_client_core::internal_delivery::wakes::{
    ChildWakeOutcome, parse_child_completion_wake_header, parse_pr_watch_wake,
};
use goat2_client_core::routing::WireMachineRef;
use goat2_client_core::rpc::remote_gates::{
    self as tables, remote_panels_outdated_error, remote_settings_outdated_error,
    remote_storage_outdated_error,
};
use goat2_client_core::supervisor::types::{
    RECONNECT_BASE_DELAY_MS, RECONNECT_HEALTHY_RESET_MS, RECONNECT_MAX_DELAY_MS,
};
use goat2_client_core::supervisor::{
    BackoffController, MachineInterestLevel, fold_machine_interest_levels,
};
use goat2_client_core::thread_control::{
    COMPACTION_SUGGESTION_MIN_TOKENS, FollowUpBehavior, FollowUpModeInput, resolve_follow_up_mode,
};
use goat2_client_core::usage_omitted::{FleetLedgerStatus, parse_scoped_fleet_usage_payload};
use goat2_client_core::{CardIndexes, ChildCard, FINISHED_OUTPUTS_KEPT, LaunchedBy};
use goat2_client_markdown::{
    CodexMarkdownSegment, LinkTarget, classify_link, mask_frontmatter,
    split_codex_artifact_template_markdown,
};
use serde_json::{Map, Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn flag(value: &Value, key: &str) -> bool {
    value[key]
        .as_bool()
        .unwrap_or_else(|| panic!("{key} is a boolean"))
}

fn constant(input: &Value) -> Value {
    match text(input, "constant") {
        "compactionSuggestionMinTokens" => json!(COMPACTION_SUGGESTION_MIN_TOKENS),
        "historyPageSize" => json!(HISTORY_PAGE_SIZE),
        "historyHitsPerThread" => json!(HISTORY_HITS_PER_THREAD),
        "historyContextMessages" => json!(HISTORY_CONTEXT_MESSAGES),
        "finishedOutputsKept" => json!(FINISHED_OUTPUTS_KEPT),
        "artifactMaxPinnedVersions" => json!(ARTIFACT_MAX_PINNED_VERSIONS),
        "reconnectBaseDelayMs" => json!(RECONNECT_BASE_DELAY_MS),
        "reconnectMaxDelayMs" => json!(RECONNECT_MAX_DELAY_MS),
        "reconnectHealthyResetMs" => json!(RECONNECT_HEALTHY_RESET_MS),
        other => panic!("unknown constant {other}"),
    }
}

fn follow_up_mode(input: &Value) -> Value {
    let decision = resolve_follow_up_mode(&FollowUpModeInput {
        card_follow_up_mode: input["cardMode"].as_str().map(str::to_owned),
        follow_up_behavior: input["behavior"].as_str().map(|behavior| match behavior {
            "steer" => FollowUpBehavior::Steer,
            "queue" => FollowUpBehavior::Queue,
            other => panic!("unknown behavior {other}"),
        }),
        running: flag(input, "running"),
        alternate_modifier: flag(input, "alternateModifier"),
        steer_blocked: false,
        redirects_approval: false,
    });
    json!(decision.mode.wire())
}

fn machine_interest(input: &Value) -> Value {
    let levels: Vec<MachineInterestLevel> =
        serde_json::from_value(input["levels"].clone()).expect("levels");
    json!(fold_machine_interest_levels(&levels, flag(input, "hidden")))
}

/// The kind an open approval request is shown as, read the way a thread page delivers it.
fn approval_kind(input: &Value) -> Value {
    let page = json!({ "lines": [{
        "v": 1, "seq": 1, "at": "2026-12-01T00:00:00Z", "type": "request.opened", "requestId": "req-1",
        "runId": null, "itemId": null, "kind": "approval", "summary": "s",
        "approval": { "kind": text(input, "kind") },
    }] });
    let cards = parse_approvals_from_page_json("thr", &page.to_string(), true).expect("page");
    let [card] = cards.as_slice() else {
        panic!("one approval card, got {}", cards.len());
    };
    json!(card.request_kind)
}

fn artifact_pin(input: &Value) -> Value {
    let versions: Vec<ArtifactVersionRecord> = input["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| ArtifactVersionRecord {
            artifact_id: "a".to_owned(),
            version: i32::try_from(version["version"].as_i64().expect("version")).expect("i32"),
            version_id: String::new(),
            content_sha256: String::new(),
            raw_bytes: 0,
            stored_bytes: 0,
            pinned: flag(version, "pinned"),
            change: String::new(),
            created_at_ms: 0,
        })
        .collect();
    let version = i32::try_from(input["version"].as_i64().expect("version")).expect("i32");
    json!(pin_toggle(&versions, version, flag(input, "connected")))
}

fn run_status(input: &Value) -> Value {
    let (_, label, tone) =
        run_status_presentation(text(input, "status"), flag(input, "dispatchFailed"));
    json!({ "label": label, "tone": tone })
}

fn thread_search(input: &Value) -> Value {
    find_utf16_highlight_spans(text(input, "text"), text(input, "query"))
        .iter()
        .map(|span| span.start_utf16)
        .collect()
}

fn composer_trigger(input: &Value) -> Value {
    let cursor = u32::try_from(input["cursor"].as_u64().expect("cursor")).expect("u32");
    let Some(found) = detect_composer_trigger(text(input, "text"), cursor, ComposerSurface::Thread)
    else {
        return Value::Null;
    };
    let kind = match found.kind {
        ComposerTriggerKind::Mention => "path",
        ComposerTriggerKind::Skill => "skill",
        ComposerTriggerKind::SlashCommand => "slash-command",
        ComposerTriggerKind::PullRequest => "pull-request",
    };
    json!({
        "kind": kind,
        "query": found.raw_query,
        "rangeStart": found.range_start_utf16,
        "rangeEnd": found.range_end_utf16,
    })
}

fn replay_gap(value: &Value) -> Option<ProjectedReplayGap> {
    (!value.is_null()).then(|| ProjectedReplayGap {
        from_seq: value["fromSeq"].as_u64().expect("fromSeq"),
        to_seq: value["toSeq"].as_u64().expect("toSeq"),
        omitted_count: value["omittedCount"].as_u64().expect("omittedCount"),
        cursor_epoch: text(&value["cursor"], "epoch").to_owned(),
        cursor_seq: value["cursor"]["seq"].as_u64().expect("cursor.seq"),
    })
}

fn replay_gap_json(gap: Option<ProjectedReplayGap>) -> Value {
    gap.map_or(Value::Null, |gap| {
        json!({
            "fromSeq": gap.from_seq,
            "toSeq": gap.to_seq,
            "omittedCount": gap.omitted_count,
            "cursor": { "epoch": gap.cursor_epoch, "seq": gap.cursor_seq },
        })
    })
}

fn replay_gap_merge(input: &Value) -> Value {
    let (held, next) = (replay_gap(&input["held"]), replay_gap(&input["next"]));
    replay_gap_json(merge_replay_gap(held.as_ref(), next.as_ref()))
}

fn replay_gap_advance(input: &Value) -> Value {
    let seqs: Vec<u64> = serde_json::from_value(input["lineSeqs"].clone()).expect("lineSeqs");
    replay_gap_json(advance_replay_gap(
        replay_gap(&input["gap"]).as_ref(),
        &seqs,
        flag(input, "hasMore"),
        input["nextBeforeSeq"].as_u64(),
    ))
}

fn remote_thread_id_decode(input: &Value) -> Value {
    decode_remote_machine_thread_id(text(input, "id")).map_or(
        Value::Null,
        |id| json!({ "nodeId": id.node_id, "threadId": id.thread_id }),
    )
}

fn child_card(id: &str, node_id: Option<&str>) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: node_id.map(str::to_owned),
        parent_thread_id: None,
        launched_by: None,
        title: String::new(),
        status: "idle".to_owned(),
        active_run_id: None,
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: String::new(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: String::new(),
        model: String::new(),
    }
}

/// The machine a launched child is listed under: the owner of its launcher, seen from the public child lists.
fn launcher_owner(input: &Value) -> Value {
    let launcher = &input["launcher"];
    let launcher_id = text(launcher, "threadId");
    let child_node = input["childNodeId"].as_str();
    let mut indexes = CardIndexes::new(input["hostNodeId"].as_str());
    indexes.set_environment_id(input["environmentId"].as_str());
    let mut cards: Vec<ChildCard> = input["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .map(|card| child_card(text(card, "id"), card["nodeId"].as_str()))
        .collect();
    let mut nodes: Vec<String> = cards
        .iter()
        .filter_map(|card| card.node_id.clone())
        .collect();
    nodes.extend(child_node.map(str::to_owned));
    nodes.sort();
    nodes.dedup();
    let mut child = child_card("thr_child", child_node);
    child.launched_by = Some(LaunchedBy {
        thread_id: launcher_id.to_owned(),
        environment_id: launcher["environmentId"].as_str().map(str::to_owned),
        via: Some("delegate_task".to_owned()),
        kind: Some("launch".to_owned()),
    });
    cards.push(child);
    indexes.record_cards(cards);
    let lists_child = |parent: &str| {
        indexes
            .child_cards(parent)
            .iter()
            .any(|held| held.card.id == "thr_child")
    };
    let mut owners: Vec<Value> = nodes
        .iter()
        .filter(|node| lists_child(&encode_remote_machine_thread_id(node, launcher_id)))
        .map(|node| json!({ "owner": "node", "nodeId": node }))
        .collect();
    if lists_child(launcher_id) {
        owners.push(json!({ "owner": "host" }));
    }
    assert!(owners.len() <= 1, "one owner at most: {owners:?}");
    owners
        .pop()
        .unwrap_or_else(|| json!({ "owner": "unknown" }))
}

fn child_wake(input: &Value) -> Value {
    let Some(header) = parse_child_completion_wake_header(text(input, "text")) else {
        return Value::Null;
    };
    json!({
        "childThreadId": header.child_thread_id,
        "title": header.title,
        "status": header.status,
        "outcome": match header.outcome() {
            ChildWakeOutcome::Completed => "completed",
            ChildWakeOutcome::Failed => "failed",
            ChildWakeOutcome::Stopped => "cancelled",
        },
        "summary": header.summary(),
    })
}

fn remote_reports(input: &Value) -> Value {
    let Some(message) = parse_remote_reports(text(input, "text")) else {
        return Value::Null;
    };
    let reports: Vec<Value> = message
        .reports
        .iter()
        .map(|report| {
            json!({
                "sequence": report.sequence,
                "threadId": report.thread_id,
                "machine": report.machine,
                "status": report.status,
                "statusText": report.status_text,
                "observedByGoat": report.observed_by_goat,
                "body": report.body,
            })
        })
        .collect();
    json!({ "reports": reports, "outside": message.outside })
}

fn pr_watch_wake(input: &Value) -> Value {
    let Some(wake) = parse_pr_watch_wake(text(input, "text")) else {
        return Value::Null;
    };
    wake.items
        .iter()
        .map(|item| {
            let events: Vec<Value> = item
                .events
                .iter()
                .map(|event| {
                    let details: Vec<Value> = event
                        .details
                        .iter()
                        .map(|detail| json!({ "text": detail.text, "url": detail.url }))
                        .collect();
                    json!({
                        "kind": event.kind,
                        "count": event.count,
                        "required": event.required,
                        "commit": event.commit,
                        "base": event.base,
                        "text": event.text,
                        "earlier": event.earlier,
                        "details": details,
                    })
                })
                .collect();
            json!({
                "number": item.number,
                "url": item.url,
                "status": item.status,
                "stoppedWatching": item.stopped_watching,
                "events": events,
            })
        })
        .collect()
}

fn usage_limit_recovery(input: &Value) -> Value {
    let lines: Vec<&Map<String, Value>> = input["lines"]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| line.as_object().expect("line"))
        .collect();
    project_usage_limit_recovery(&lines).map_or(Value::Null, |card| {
        json!({
            "requestId": card.request_id,
            "runId": card.run_id,
            "summary": card.summary,
            "resetAt": card.reset_at,
            "resetUnknown": card.reset_unknown,
        })
    })
}

/// The machines a fleet answer names. Rust reports why it has none; both sides then show nothing.
fn usage_ledger_scope(input: &Value) -> Value {
    let raw = input["value"].to_string();
    let parsed =
        parse_scoped_fleet_usage_payload("env", "Hub", &raw, "2026-12-01", "2026-12-23", 0)
            .expect("payload");
    if parsed.status != FleetLedgerStatus::Ready {
        return Value::Null;
    }
    let machines: Vec<&str> = parsed
        .machines
        .iter()
        .map(|machine| machine.id.as_str())
        .collect();
    json!({ "machines": machines, "omitted": parsed.omitted_machines })
}

fn pull_request_query(input: &Value) -> Value {
    let parsed = parse_pull_request_query(text(input, "query"));
    let filters = parsed.filters;
    json!({
        "text": parsed.text,
        "draft": filters.draft.map(|draft| match draft {
            PrDraftFilter::Only => "only",
            PrDraftFilter::Hide => "hide",
        }),
        "review": filters.review.map(|review| match review {
            PrReviewFilter::Approved => "approved",
            PrReviewFilter::ChangesRequested => "changes-requested",
            PrReviewFilter::ReviewRequired => "review-required",
            PrReviewFilter::NoReviews => "none",
        }),
        "checks": filters.checks.map(|checks| match checks {
            PrChecksFilter::Passing => "passing",
            PrChecksFilter::Failing => "failing",
        }),
        "labels": filters.labels,
        "excludedLabels": filters.excluded_labels,
        "author": filters.author,
    })
}

fn remote_command_types(input: &Value) -> Value {
    let table = match text(input, "table") {
        "panel" => tables::REMOTE_PANEL_COMMAND_TYPES,
        "settings" => tables::REMOTE_SETTINGS_COMMAND_TYPES,
        "providerSetup" => tables::REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
        "providerFlow" => tables::REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
        "bot" => tables::REMOTE_BOT_COMMAND_TYPES,
        "skillsMcp" => tables::REMOTE_SKILLS_MCP_COMMAND_TYPES,
        other => panic!("unknown table {other}"),
    };
    let mut sorted = table.to_vec();
    sorted.sort_unstable();
    json!(sorted)
}

fn remote_outdated_error(input: &Value) -> Value {
    let machine = WireMachineRef {
        node_id: text(&input["machine"], "nodeId").to_owned(),
        name: text(&input["machine"], "name").to_owned(),
    };
    let block = match text(input, "kind") {
        "panels" => remote_panels_outdated_error(&machine),
        "settings" => remote_settings_outdated_error(&machine),
        "storage" => remote_storage_outdated_error(&machine),
        other => panic!("unknown kind {other}"),
    };
    json!({
        "code": block.code,
        "reason": block.reason,
        "message": block.message,
        "retryable": block.retryable,
    })
}

fn markdown_file_link(input: &Value) -> Value {
    let LinkTarget::File {
        path,
        line,
        column,
        end_line,
        ..
    } = classify_link(text(input, "href"))
    else {
        return Value::Null;
    };
    let mut link = Map::new();
    link.insert("path".to_owned(), json!(path));
    for (key, value) in [("line", line), ("column", column), ("endLine", end_line)] {
        if let Some(value) = value {
            link.insert(key.to_owned(), json!(value));
        }
    }
    Value::Object(link)
}

fn codex_artifact_template(input: &Value) -> Value {
    let attributes: Vec<String> = input["attributes"]
        .as_object()
        .expect("attributes")
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    let markdown = format!("::artifact-template{{{}}}", attributes.join(" "));
    split_codex_artifact_template_markdown(&markdown)
        .into_iter()
        .find_map(|segment| match segment {
            CodexMarkdownSegment::ArtifactTemplate { template, .. } => Some(json!({
                "artifactKind": template.artifact_kind.as_str(),
                "displayName": template.display_name,
                "galleryKind": template.gallery_kind.map(|kind| kind.as_str()),
                "skillDirectory": template.skill_directory,
                "skillName": template.skill_name,
                "label": template.artifact_kind.presentation_label(),
            })),
            CodexMarkdownSegment::Markdown { .. } => None,
        })
        .unwrap_or(Value::Null)
}

fn terminal_frame(input: &Value) -> Value {
    let hex = text(input, "hex");
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
        .collect();
    match decode_terminal_output(&bytes) {
        Ok(frame) => json!(frame),
        Err(error) => json!({ "error": match error {
            TerminalBinaryCodecError::Truncated => "truncated",
            TerminalBinaryCodecError::TooLarge => "too_large",
            TerminalBinaryCodecError::InvalidMagic
            | TerminalBinaryCodecError::UnsupportedVersion
            | TerminalBinaryCodecError::ReservedFlags => "invalid_header",
            TerminalBinaryCodecError::EmptyId | TerminalBinaryCodecError::InvalidUtf8Id => "invalid_id",
            TerminalBinaryCodecError::LengthMismatch => "length_mismatch",
            TerminalBinaryCodecError::UnsafeCursor => "unsafe_cursor",
            TerminalBinaryCodecError::InvalidJson(reason) => panic!("not a binary error: {reason}"),
        } }),
    }
}

fn reconnect_backoff(input: &Value) -> Value {
    let number = |value: &Value| value.as_u64().expect("number");
    let mut backoff = BackoffController::new(
        number(&input["policy"]["baseMs"]),
        number(&input["policy"]["maxMs"]),
        number(&input["healthyResetMs"]),
    );
    let mut delays = Vec::new();
    for step in input["steps"].as_array().expect("steps") {
        match text(step, "op") {
            "next" => {
                delays.push(backoff.next_delay_ms(0, step["sample"].as_f64().expect("sample")))
            }
            "connected" => backoff.on_connected(number(&step["atMs"])),
            "disconnected" => backoff.on_disconnected(number(&step["atMs"])),
            "networkChange" => backoff.reset_on_network_change(),
            other => panic!("unknown step {other}"),
        }
    }
    json!({ "delays": delays, "attempt": backoff.attempt() })
}

/// The Rust answer for one case of each section.
const RULES: &[(&str, golden::Rule)] = &[
    ("approvalKind", approval_kind),
    ("artifactPin", artifact_pin),
    ("childWake", child_wake),
    ("codexArtifactTemplate", codex_artifact_template),
    ("composerFileLink", |input| {
        json!(serialize_composer_file_link(text(input, "path")))
    }),
    ("composerTrigger", composer_trigger),
    ("constants", constant),
    ("followUpMode", follow_up_mode),
    ("launcherOwner", launcher_owner),
    ("machineInterest", machine_interest),
    ("markdownFileLink", markdown_file_link),
    ("markdownFrontmatter", |input| {
        json!(mask_frontmatter(text(input, "markdown")))
    }),
    ("prWatchWake", pr_watch_wake),
    ("pullRequestQuery", pull_request_query),
    ("reconnectBackoff", reconnect_backoff),
    ("remoteCommandTypes", remote_command_types),
    ("remoteOutdatedError", remote_outdated_error),
    ("remoteReports", remote_reports),
    ("remoteThreadIdDecode", remote_thread_id_decode),
    ("remoteThreadIdEncode", |input| {
        json!(encode_remote_machine_thread_id(
            text(input, "nodeId"),
            text(input, "threadId")
        ))
    }),
    ("replayGapAdvance", replay_gap_advance),
    ("replayGapMerge", replay_gap_merge),
    ("runStatus", run_status),
    ("terminalFrame", terminal_frame),
    ("threadSearch", thread_search),
    ("usageLedgerScope", usage_ledger_scope),
    ("usageLimitRecovery", usage_limit_recovery),
];

#[test]
fn rust_rules_give_the_answers_of_the_typescript_rules() {
    golden::replay(include_str!("fixtures/client-rules.json"), RULES);
}

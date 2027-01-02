//! The parts of goat2-host `core/` that the shared MCP model and the routers name without the
//! host (PART_HOT Wave 2 W2-ports). goat2-host re-exports each at its old `crate::core::...` path.

/// A thread's move to another account of its provider: the marks a move leaves in the log.
pub mod account_move;
/// Host-free attachment upload command helpers (moved from goat2-host-core).
pub mod attachment_uploads;
/// Durable bot memory-reset fence preventing resumption of pre-wipe engine refs.
pub mod bot_reset_fence;
/// Pure in-thread conversation rewind & turn branching (`< 1/2 >`) logic.
pub mod branch;
/// Live cards forwarder from the store to `cards_tx` in cardSeq order (moved from goat2-host-core, host free).
pub mod card_forward;
pub mod channel_provenance;
pub mod chat_approval;
/// Subagent partial/prior output preservation and undeliverable child result notices.
pub mod child_delivery;
pub mod child_preparation;
pub mod codex_import;
/// The host command lock (moved from goat2-host-core, a pure type).
pub mod command_lock;
pub mod command_receipts;
pub mod commands;
pub mod connector_auto_review;
/// Pure cross-thread escalation, bot-capability, and owner-interactive remote-launch helpers.
pub mod cross_thread;
/// Command dedupe cache and rebuilt-input matching (moved from goat2-host-core, host free).
pub mod dedupe_cache;
/// Disk free-space reads of the pressure monitor (moved from goat2-host-core, host free).
pub mod disk_reader;
/// Sampling delays of the disk pressure monitor (moved from goat2-host-core, host free).
pub mod disk_schedule;
pub mod driver_names;
/// Resend holds, subagent limit and scratch folder of an engine start (moved from goat2-host-core, host free).
pub mod engine_start;
pub mod first_title;
pub mod fork;
/// Redacted, branch-isolated thread history renderer for PR text generation.
pub mod git_text_context;
/// Engine-agnostic goal control helpers (`USER_STOP` auto-pause).
pub mod goal_control;
/// The GOAT 1 thread history import command, host free (#5518).
pub mod goat1_import;
/// The Google Workspace AI-transfer policy, the scan of older threads, host free.
pub mod google_ai_transfer;
/// Context handoff preparation and delivery across provider instances (moved from goat2-host-core, host free).
pub mod handoff;
/// Which appended lines and card updates can change the inbox (moved from goat2-host-core, host free).
pub mod inbox_changes;
pub mod inbox_feed;
/// Session instruction rules and context types (moved from goat2-host-core, host free).
pub mod instructions;
/// Attribution of channel inputs and quoting of peer reports.
pub mod instructions_framing;
/// Live thread entries and their idle budget (moved from goat2-host-core, host free).
pub mod live_threads;
/// Stdio MCP servers that start on first use (moved from goat2-host-core, host free).
pub mod mcp_ops;
/// Pending and failed memory withdrawals of live sessions (moved from goat2-host-core, host free).
pub mod memory_withdrawals;
pub mod persistence;
pub mod phone_wait_request;
/// Which cards the pull request sync reads, its results and backoff (moved from goat2-host-core, host free).
pub mod pr_sync_cards;
/// Bounded PR discovery rechecks and fingerprint scheduling (moved from goat2-host-core, host free).
pub mod pr_sync_rechecks;
#[cfg(any(test, feature = "test-support"))]
pub mod pr_watch_write_faults;
/// 65% context fork pre-compaction & 9-section structured checkpoint summaries.
pub mod pre_compaction;
/// Adaptive sampling schedule of the pressure readers (moved from goat2-host-core, host free).
pub mod pressure_schedule;
/// Provider wait and retry state of a run (moved from goat2-host-core, host free).
pub mod provider_wait;
/// Queue selection and mutation policy (moved from goat2-host-core, host free).
/// The effect of one queue call (moved from goat2-host-core; the host is a [queue_ops::QueueHost]).
pub mod queue_ops;
pub mod queue_policy;
/// Durable monotonic `queueRevision` CAS store and queue snapshots.
pub mod queue_revision;
/// Redaction of approval items and tool outputs (moved from goat2-host-core, host free).
pub mod quoted_message;
pub mod redaction;
/// Pure repository-key cache and folder probes (moved from goat2-host-core, host free).
pub mod repository_keys;
/// Questions recovered after a restart: copy, supersede and answer text (moved from goat2-host-core, host free).
pub mod restart_recovery_helpers;
pub mod run_follow;
/// Who started a run, from a view of its thread's log (thread.send, the remote cross-thread check).
pub mod run_origin;
/// Run admission scheduler with priority queue (moved from goat2-host-core, host free).
pub mod sched;
/// Pure side-chat parent context rendering and numbering (extracted from goat2-host-core).
pub mod side_chat;
pub mod slack_origin;
mod stale_reasoning;
/// Stop causes, interrupt fence and TurnStarted gate of a starting run (moved from goat2-host-core, host free).
pub mod start_stop;
/// Live text of an unfinished item (moved from goat2-host-core, host free).
pub mod streaming_text;
/// Signed handles, error mapping and output capping of MCP `terminal.*` (moved from goat2-host-core, host free).
pub mod terminal_handles;
/// Pure rules of a thread's usage-limit request (moved from goat2-host-core, host free).
pub mod thread_links;
/// Pure thread-list and thread-read pagination/filtering helpers (moved from goat2-host-core, host free).
pub mod thread_list;
/// Persisting base64 tool result images as thread attachments (moved from goat2-host-core, host free).
pub mod tool_images;
/// Pure turn-item lookup, blob hydration, and transport detail bounds (moved from goat2-host-core, host free).
pub mod turn_item;
/// Pure turn input classification and plan-mode messaging helpers (moved from goat2-host-core, host free).
pub mod turn_prep;
pub mod usage_limit;
/// What a host's chats hold of Google Workspace data, and which of it may go where, host free.
pub mod workspace_data;
/// The Files tab's writes in a thread's workspace and Add project's New folder (moved from goat2-host-core).
pub mod workspace_files;
/// Leaves out of a tool result what its reader may not get of Google Workspace data, host free.
pub mod workspace_screen;
/// The refusal of a worktree launch from a folder that cannot hold a worktree (#4106, #5893).
pub mod worktree_folder;
/// Pure contract-row assembly for `list_worktrees` (moved from goat2-host-core, host free).
pub mod worktree_inventory;

/// Returns `true` when `id` names an option that controls Plan interaction mode.
pub fn is_plan_mode_option_id(id: &str) -> bool {
    let id = id.trim();
    id.eq_ignore_ascii_case("interactionMode")
        || id.eq_ignore_ascii_case("interaction_mode")
        || id.eq_ignore_ascii_case("permissionMode")
        || id.eq_ignore_ascii_case("permission_mode")
        || id.eq_ignore_ascii_case("mode")
        || id.eq_ignore_ascii_case("agent")
        || id.eq_ignore_ascii_case("planMode")
        || id.eq_ignore_ascii_case("plan_mode")
}

/// Returns `true` when a single provider option explicitly selects read-only Plan mode.
pub fn option_selects_plan_mode(opt: &goat2_contracts::ProviderOptionSelection) -> bool {
    let id = opt.id.trim();
    match &opt.value {
        goat2_contracts::ProviderOptionSelectionValue::Text(v) => {
            let val = v.trim();
            if id.eq_ignore_ascii_case("interactionMode")
                || id.eq_ignore_ascii_case("interaction_mode")
                || id.eq_ignore_ascii_case("permissionMode")
                || id.eq_ignore_ascii_case("permission_mode")
                || id.eq_ignore_ascii_case("mode")
                || id.eq_ignore_ascii_case("agent")
            {
                val.eq_ignore_ascii_case("plan")
            } else if id.eq_ignore_ascii_case("planMode") || id.eq_ignore_ascii_case("plan_mode") {
                val.eq_ignore_ascii_case("plan") || val.eq_ignore_ascii_case("true") || val == "1"
            } else {
                false
            }
        }
        goat2_contracts::ProviderOptionSelectionValue::Flag(true) => {
            id.eq_ignore_ascii_case("planMode") || id.eq_ignore_ascii_case("plan_mode")
        }
        goat2_contracts::ProviderOptionSelectionValue::Flag(false) => false,
    }
}

/// Returns `true` when `options` explicitly set a Plan-mode option key to a non-Plan value.
pub fn options_drop_plan_mode(options: &[goat2_contracts::ProviderOptionSelection]) -> bool {
    options
        .iter()
        .any(|opt| is_plan_mode_option_id(&opt.id) && !option_selects_plan_mode(opt))
}

/// Returns `true` when `(runtime_mode, model_selection)` puts a thread in read-only Plan mode.
pub fn is_plan_mode_selection(
    runtime_mode: &goat2_contracts::RuntimeMode,
    model_selection: &goat2_contracts::ModelSelection,
) -> bool {
    if let goat2_contracts::RuntimeMode::Unknown(raw) = runtime_mode
        && mcp_ops::is_plan_mode_key(raw)
    {
        return true;
    }
    model_selection
        .options
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .any(|opt| option_selects_plan_mode(opt) || (mcp_ops::is_plan_mode_option_id(&opt.id) && matches!(&opt.value, goat2_contracts::ProviderOptionSelectionValue::Text(value) if mcp_ops::is_plan_mode_key(value))))
}

/// Returns the Plan-mode option entries present on `card` (if any).
pub fn plan_mode_options_of(
    card: &goat2_contracts::ThreadCard,
) -> Vec<goat2_contracts::ProviderOptionSelection> {
    card.engine
        .model_selection
        .options
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|opt| option_selects_plan_mode(opt))
        .cloned()
        .collect()
}

/// Returns `true` when `card`'s engine configuration puts the thread in read-only Plan mode
/// (either via `RuntimeMode::Unknown("plan")` or a model-selection option such as
/// `interactionMode: "plan"`, `permissionMode: "plan"`, `agent: "plan"`, `mode: "plan"`, or
/// `planMode: true`).
pub fn is_plan_mode_card(card: &goat2_contracts::ThreadCard) -> bool {
    if let Some(mode) = &card.engine.interaction_mode {
        return !matches!(mode, goat2_contracts::ProviderInteractionMode::Default);
    }
    is_plan_mode_selection(&card.engine.runtime_mode, &card.engine.model_selection)
}

/// Hard-refusal error returned whenever a thread in read-only Plan mode attempts CUA or a write.
pub fn plan_mode_read_only_error(action: &str) -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::PermissionDenied,
        "plan_mode_read_only",
        format!("{action} is refused while this thread is in Plan mode (read-only)."),
        false,
    )
}

/// Hard-refusal error returned whenever a Plan-mode thread attempts to spawn or continue a
/// non-Plan child (GOAT v1 `HostToolAuthorization.ts` `interaction_mode_escalation_denied`).
pub fn interaction_mode_escalation_denied_error(action: &str) -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::PermissionDenied,
        "interaction_mode_escalation_denied",
        format!("{action} cannot escape Plan mode into a non-Plan thread."),
        false,
    )
}

/// What keeps a started thread from moving to another provider now (the store's
/// `provider.switched` rules, C5-24 / lane A), as the person reads it; None when it can move.
/// `runless`: also the open runless engine requests (checked after the old session ended, which
/// closes its own).
pub fn switch_blocker(fold: &goat2_contracts::Fold, runless: bool) -> Option<&'static str> {
    if fold.active_run_id.is_some()
        || !fold.pending_steers.is_empty()
        || !fold.starting_input_ids.is_empty()
    {
        return Some("The thread is running; switch providers once it is idle.");
    }
    if !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == goat2_contracts::RequestKind::Resend)
    {
        return Some("Resend or drop the unconfirmed message before switching providers.");
    }
    if runless
        && fold.open_requests.iter().any(|r| {
            r.run_id.is_none()
                && !matches!(
                    r.kind,
                    goat2_contracts::RequestKind::Resend | goat2_contracts::RequestKind::UsageLimit
                )
                && !matches!(r.origin, Some(goat2_contracts::RequestOrigin::Agent))
        })
    {
        return Some("Answer the open request before switching providers.");
    }
    None
}

//! Approval card presentation for ACP `session/request_permission` requests.
//!
//! Security invariants (`fix/acp-approval-whole-command`):
//! 1. Command approvals MUST show the full, untruncated command extracted from raw input in
//!    `ApprovalRequest.prompt` and `RequestOpened.summary`; human `title` / `description` go into
//!    `reason` and never replace the command.
//! 2. Unavailable, malformed, or truncated commands fail closed: `title` is never presented as
//!    the exact command, and `reason` explicitly states why the full command is unavailable or
//!    truncated. Conflicting command keys or cross-update command contradictions are refused.
//! 3. File `edit` / `delete` / `move` / `read` approvals display actual target paths clearly in
//!    `prompt` (and fail closed when target paths cannot be determined), putting misleading
//!    titles into `reason`.
//! 4. Secret redaction (`ToolRedaction::scrub_output_text`) runs FIRST on `prompt`, `summary`,
//!    `reason`, and `options[*].{label, warning}` before anything reaches logs, push/OS
//!    notifications, or remote peer/mesh forwarding.
//! 5. Screen tool (`goat_screen_run`, `goat_call -> screen.run`) and Code Mode (`goat_run`)
//!    masking stay untouched.

mod command;
mod paths;

use goat2_contracts::{ApprovalOption, ProviderRequestKind};
use serde_json::Value;

use crate::approval_identity::{RecordedApprovalSnapshot, ToolIdentity};
use crate::mcp_tool::fallback_program;
use crate::tool_redaction::ToolRedaction;
use crate::wire::text_field;

pub(crate) use command::{
    CommandDigest, CommandExtraction, command_digest, extract_command_from_input,
    has_any_command_key,
};
use command::{
    contains_truncation_marker, strip_session_and_always_options, with_canonical_omission_marker,
};
pub(crate) use paths::SINGLE_PATH_KEYS;
use paths::{ExtractedPaths, collect_all_paths};

fn is_generic_command_title(title: &str) -> bool {
    let key = title.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "" | "tool"
            | "tool call"
            | "terminal"
            | "bash"
            | "shell"
            | "run_command"
            | "run command"
            | "run command?"
            | "run shell"
            | "run run_command?"
    )
}

fn is_generic_file_title(title: &str) -> bool {
    let key = title.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "" | "tool" | "tool call" | "edit" | "delete" | "move" | "read" | "file"
    )
}

/// True when `title` is literally the same command as `command` (exact, backtick-wrapped, or
/// Antigravity's `"Run <cmd>?"` wrapper).
fn title_repeats_command(title: &str, command: &str) -> bool {
    let t = title.trim();
    let c = command.trim();
    if t == c {
        return true;
    }
    if let Some(inner) = t.strip_prefix('`').and_then(|s| s.strip_suffix('`'))
        && inner.trim() == c
    {
        return true;
    }
    if let Some(inner) = t
        .strip_prefix("Run ")
        .and_then(|s| s.strip_suffix('?'))
        .map(str::trim)
        && (inner == c
            || inner
                .strip_prefix('`')
                .and_then(|s| s.strip_suffix('`'))
                .is_some_and(|s| s.trim() == c))
    {
        return true;
    }
    false
}

fn extract_description(inputs: &[Option<&Value>]) -> Option<String> {
    for input in inputs.iter().flatten() {
        if let Some(desc) = text_field(input, "description") {
            return Some(desc);
        }
    }
    None
}

fn push_unique(parts: &mut Vec<String>, candidate: String) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return;
    }
    if !parts.iter().any(|existing| existing == trimmed) {
        parts.push(trimmed.to_owned());
    }
}

fn join_reason(parts: Vec<String>) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join(" — "))
}

fn push_redacted_target_paths(
    reason_parts: &mut Vec<String>,
    extra_paths: &ExtractedPaths,
    redaction: &ToolRedaction,
) {
    if !extra_paths.entries.is_empty() {
        let redacted_paths: Vec<String> = extra_paths
            .entries
            .iter()
            .map(|p| redaction.scrub_output_text(p))
            .collect();
        push_unique(
            reason_parts,
            format!("Target paths: {}", redacted_paths.join(", ")),
        );
    }
}

/// The files the call names. A doubtful GOAT call as the agent sent it.
fn shown_paths(input: &ApprovalInput<'_>) -> ExtractedPaths {
    let tracked = input.tracked_tool.filter(|_| !input.doubtful);
    collect_all_paths(input.tool_call, input.recorded, tracked, input.unread)
}

fn redact_options(options: Vec<ApprovalOption>, redaction: &ToolRedaction) -> Vec<ApprovalOption> {
    options
        .into_iter()
        .map(|mut opt| {
            opt.label = redaction.scrub_output_text(&opt.label);
            opt.warning = opt.warning.map(|w| redaction.scrub_output_text(&w));
            opt
        })
        .collect()
}

/// Inputs required to build a safe, redacted ACP approval card.
pub(crate) struct ApprovalInput<'a> {
    pub screen: bool,
    pub code_run: bool,
    pub cell_title: Option<&'a str>,
    pub identity: Option<&'a ToolIdentity>,
    /// `identity` names a GOAT tool without proof ([crate::mcp_report]): the card shows what runs.
    pub doubtful: bool,
    pub kind: Option<&'a str>,
    /// Raw `toolCall` object from `session/request_permission`.
    pub tool_call: &'a Value,
    /// Pre-normalization snapshot from `CallRecords` keyed by `(call_session, call_id)`.
    pub recorded: Option<&'a RecordedApprovalSnapshot>,
    /// Tracked projector tool state — MUST be `None` for `!root_session`.
    pub tracked_tool: Option<&'a crate::items::ToolState>,
    /// Whether `unread_tool_calls` flagged this call as having unreadable/dropped paths.
    pub unread: bool,
    pub options: Vec<ApprovalOption>,
    pub redaction: &'a ToolRedaction,
}

/// Built approval card ready to emit in `TurnItemBody::ApprovalRequest` and `RequestOpened`.
pub(crate) struct ApprovalPresentation {
    pub request_kind: ProviderRequestKind,
    pub prompt: String,
    pub summary: String,
    pub reason: Option<String>,
    pub options: Vec<ApprovalOption>,
    /// True when persistent/session-wide approval (`AcceptForSession` / `AcceptAlways`) must be
    /// suppressed (unavailable or truncated commands, Design P2-3).
    pub suppress_session: bool,
    /// True only for Category 2 command approvals so `shared_requests.rs` attaches
    /// `PendingCommand` TOCTOU tracking without false-positiving >64 KiB screen/code/MCP calls.
    pub track_command_toctou: bool,
    /// When `Some`, the approval showed a command whose digest must be re-verified against
    /// `CallRecords` on accept (TOCTOU guard).
    pub expected_command_digest: Option<CommandDigest>,
    pub was_dropped_for_size: bool,
    pub opened_mutation_seq: u64,
}

impl ApprovalPresentation {
    fn simple(
        request_kind: ProviderRequestKind,
        prompt: String,
        reason: Option<String>,
        options: Vec<ApprovalOption>,
    ) -> Self {
        Self {
            request_kind,
            summary: prompt.clone(),
            prompt,
            reason,
            options,
            suppress_session: false,
            track_command_toctou: false,
            expected_command_digest: None,
            was_dropped_for_size: false,
            opened_mutation_seq: 0,
        }
    }

    /// Say what an agent's own computer use does, and `beside_goat` that GOAT controls the desktop too. That
    /// warning belongs to every such call, so it cannot be approved for the session.
    pub(crate) fn name_computer_call(
        &mut self,
        call: &crate::computer_use::ComputerCall,
        beside_goat: bool,
        redaction: &ToolRedaction,
    ) {
        let title = redaction.scrub_output_text(&call.title());
        let mut reason = Vec::new();
        if beside_goat {
            reason.push(crate::computer_use::DESKTOP_SHARED_WARNING.to_owned());
            strip_session_and_always_options(&mut self.options);
            self.suppress_session = true;
        }
        if matches!(
            self.prompt.trim(),
            "Tool" | "computer" | "computer_use" | "Permission requested"
        ) {
            self.summary = title.clone();
            self.prompt = title;
        } else if self.prompt != title {
            push_unique(&mut reason, title);
        }
        reason.extend(self.reason.take());
        self.reason = join_reason(reason);
    }
}

pub(crate) enum ApprovalBuild {
    Ready(ApprovalPresentation),
    Refused(&'static str),
}

struct CommandApprovalCtx<'a> {
    input: &'a ApprovalInput<'a>,
    perm_cmd: CommandExtraction,
    recorded_cmd: CommandExtraction,
    tracked_cmd: CommandExtraction,
    identity_label: Option<String>,
    raw_agent_title: Option<&'a str>,
    raw_description: Option<&'a str>,
    options: Vec<ApprovalOption>,
    recorded_intra_conflict: bool,
    recorded_latest_malformed: bool,
    recorded_dropped_for_size: bool,
    recorded_latest_digest: Option<CommandDigest>,
    opened_mutation_seq: u64,
}

fn build_command_approval(ctx: CommandApprovalCtx<'_>) -> ApprovalBuild {
    let CommandApprovalCtx {
        input,
        perm_cmd,
        recorded_cmd,
        tracked_cmd,
        identity_label,
        raw_agent_title,
        raw_description,
        options,
        recorded_intra_conflict,
        recorded_latest_malformed,
        recorded_dropped_for_size,
        recorded_latest_digest,
        opened_mutation_seq,
    } = ctx;
    let redaction = input.redaction;

    // Pre-display contradiction checks (P1-2 + Design P2-2: allow pre-approval incremental
    // updates, but refuse intra-payload alias conflicts and any permission payload that
    // contradicts the latest recorded command or latest malformed command update).
    if recorded_intra_conflict
        || matches!(perm_cmd, CommandExtraction::Conflict(_))
        || matches!(recorded_cmd, CommandExtraction::Conflict(_))
    {
        return ApprovalBuild::Refused(
            "the tool call's updates or input name conflicting commands",
        );
    }
    if let CommandExtraction::Extracted(ref p_cmd) = perm_cmd {
        if recorded_latest_malformed {
            return ApprovalBuild::Refused(
                "the approval request and the tool call name different commands",
            );
        }
        let p_digest = command_digest(p_cmd);
        if let Some(latest_digest) = recorded_latest_digest
            && latest_digest != p_digest
        {
            return ApprovalBuild::Refused(
                "the approval request and the tool call name different commands",
            );
        }
        if let CommandExtraction::Extracted(ref r_cmd) = recorded_cmd
            && r_cmd != p_cmd
        {
            return ApprovalBuild::Refused(
                "the approval request and the tool call name different commands",
            );
        }
    }

    // Also collect any file paths present alongside a contradictory-kind command (P1-3).
    let extra_paths = shown_paths(input);

    // Resolve command source in priority order: permission -> CallRecords -> tracked_tool,
    // failing closed on malformed or missing commands (P1-2).
    let resolved: Result<(String, bool), &'static str> = match perm_cmd {
        CommandExtraction::Extracted(cmd) => Ok((cmd, false)),
        CommandExtraction::Malformed(why) => Err(why),
        CommandExtraction::Absent => match recorded_cmd {
            CommandExtraction::Extracted(cmd) => Ok((cmd, false)),
            CommandExtraction::Malformed(why) => Err(why),
            CommandExtraction::Absent | CommandExtraction::Conflict(_) => {
                if recorded_latest_malformed {
                    Err("command field in prior tool update was malformed")
                } else {
                    match tracked_cmd {
                        CommandExtraction::Extracted(cmd) => Ok((cmd, true)),
                        CommandExtraction::Malformed(why) => Err(why),
                        CommandExtraction::Absent | CommandExtraction::Conflict(_) => {
                            if recorded_dropped_for_size {
                                Err(
                                    "full command exceeded upstream input size limit and was unavailable",
                                )
                            } else {
                                Err("agent did not provide the full command")
                            }
                        }
                    }
                }
            }
        },
        CommandExtraction::Conflict(_) => unreachable!(),
    };

    let (raw_cmd, used_tracked_fallback) = match resolved {
        Ok(pair) => pair,
        Err(why) => {
            return build_unavailable_command(UnavailableCommandCtx {
                why,
                identity_label,
                raw_agent_title,
                raw_description,
                extra_paths: &extra_paths,
                options,
                redaction,
                expected_command_digest: recorded_latest_digest,
                was_dropped_for_size: recorded_dropped_for_size,
                opened_mutation_seq,
            });
        }
    };

    // P1-4 + P2 note 2: detect truncation markers OR `dropped_for_size` fallback.
    let truncated = contains_truncation_marker(&raw_cmd)
        || (used_tracked_fallback && recorded_dropped_for_size);

    // Digest for TOCTOU re-verification on accept (P2 note 1): prefer recorded digest when
    // already present so a truncated fallback doesn't falsely mismatch on accept.
    let expected_digest = recorded_latest_digest.or_else(|| Some(command_digest(&raw_cmd)));

    // Redact FIRST before populating prompt, summary, and reason.
    // Never truncate `prompt` at the ACP engine stage; if the command was already truncated
    // upstream, include the canonical log omission marker (`\n… [N bytes left out] …\n`)
    // bounded by non-whitespace sentinels so mobile `.trim()` preserves it (Design P1/P2-1).
    let mut redacted_cmd = redaction.scrub_output_text(&raw_cmd);
    let mut options = options;
    if truncated {
        redacted_cmd = with_canonical_omission_marker(
            redacted_cmd,
            &raw_cmd,
            recorded_latest_digest.map(|(len, _)| len),
        );
        // Design P2-3: disallow session/always grants when the full command is truncated.
        strip_session_and_always_options(&mut options);
    }
    let mut reason_parts: Vec<String> = Vec::new();
    if truncated {
        push_unique(
            &mut reason_parts,
            "Full command was truncated before approval; verify carefully before approving."
                .to_owned(),
        );
    }
    if let Some(id_label) = identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    if let Some(raw_title) = raw_agent_title
        && !is_generic_command_title(raw_title)
        && !title_repeats_command(raw_title, &raw_cmd)
    {
        push_unique(&mut reason_parts, redaction.scrub_output_text(raw_title));
    }
    if let Some(desc) = raw_description
        && !title_repeats_command(desc, &raw_cmd)
    {
        push_unique(&mut reason_parts, redaction.scrub_output_text(desc));
    }
    push_redacted_target_paths(&mut reason_parts, &extra_paths, redaction);

    ApprovalBuild::Ready(ApprovalPresentation {
        request_kind: ProviderRequestKind::Command,
        summary: redacted_cmd.clone(),
        prompt: redacted_cmd,
        reason: join_reason(reason_parts),
        options,
        suppress_session: truncated,
        track_command_toctou: true,
        expected_command_digest: expected_digest,
        was_dropped_for_size: recorded_dropped_for_size,
        opened_mutation_seq,
    })
}

fn build_file_approval(
    input: &ApprovalInput<'_>,
    request_kind: ProviderRequestKind,
    verb: &str,
    identity_label: Option<String>,
    raw_agent_title: Option<&str>,
    raw_description: Option<&str>,
    options: Vec<ApprovalOption>,
) -> ApprovalBuild {
    let redaction = input.redaction;
    let extracted = shown_paths(input);
    let fallback_title =
        raw_agent_title.or_else(|| input.tracked_tool.and_then(|t| t.title.as_deref()));

    if extracted.entries.is_empty() {
        let prompt = format!("{verb} target path unavailable (agent did not provide target paths)");
        let mut reason_parts: Vec<String> = Vec::new();
        if let Some(id_label) = identity_label {
            push_unique(&mut reason_parts, id_label);
        }
        let mut detail = "Target file path unavailable from agent input".to_owned();
        if let Some(t) = fallback_title.filter(|t| !is_generic_file_title(t)) {
            let scrubbed_t = redaction.scrub_output_text(t);
            detail.push_str(&format!(" (agent title: \"{scrubbed_t}\")"));
        }
        detail.push('.');
        push_unique(&mut reason_parts, detail);
        if let Some(desc) = raw_description
            && fallback_title.is_none_or(|t| t.trim() != desc.trim())
        {
            let scrubbed_d = redaction.scrub_output_text(desc);
            push_unique(&mut reason_parts, format!("Description: {scrubbed_d}"));
        }
        return ApprovalBuild::Ready(ApprovalPresentation::simple(
            request_kind,
            prompt,
            join_reason(reason_parts),
            options,
        ));
    }

    let redacted_paths: Vec<String> = extracted
        .entries
        .iter()
        .map(|p| redaction.scrub_output_text(p))
        .collect();
    let prompt = format!("{verb} {}", redacted_paths.join(", "));
    let mut reason_parts: Vec<String> = Vec::new();
    if let Some(id_label) = identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    if let Some(t) = fallback_title
        && !is_generic_file_title(t)
    {
        let scrubbed_t = redaction.scrub_output_text(t);
        if scrubbed_t != prompt {
            push_unique(&mut reason_parts, scrubbed_t);
        }
    }
    if let Some(desc) = raw_description {
        let scrubbed_d = redaction.scrub_output_text(desc);
        if scrubbed_d != prompt {
            push_unique(&mut reason_parts, scrubbed_d);
        }
    }
    if extracted.has_unknown {
        push_unique(
            &mut reason_parts,
            "Additional target paths could not be determined from agent input.".to_owned(),
        );
    }
    ApprovalBuild::Ready(ApprovalPresentation::simple(
        request_kind,
        prompt,
        join_reason(reason_parts),
        options,
    ))
}

pub(crate) fn build_approval_presentation(mut input: ApprovalInput<'_>) -> ApprovalBuild {
    let redaction = input.redaction;
    let options = redact_options(std::mem::take(&mut input.options), redaction);
    let identity_label = input
        .identity
        .map(|id| redaction.scrub_output_text(&id.label(input.doubtful)));
    // P1-2: recover prior recorded `kind` for subagent partial permission requests omitting `kind`.
    let effective_kind = input
        .kind
        .or_else(|| input.recorded.and_then(|r| r.kind.as_deref()));

    let raw_permission_input = input.tool_call.get("rawInput");
    let recorded_raw_input = input.recorded.and_then(|r| r.raw_input.as_ref());
    let tracked_raw_input = input.tracked_tool.and_then(|t| t.raw_input.as_ref());

    // Pre-normalization agent title: permission payload first, then CallRecords (P2-1),
    // never Grok's post-`resolve_title` mutated `tracked_tool.title` when we have raw sources.
    let raw_agent_title = text_field(input.tool_call, "title")
        .or_else(|| input.recorded.and_then(|r| r.title.clone()));
    let raw_description =
        extract_description(&[raw_permission_input, recorded_raw_input, tracked_raw_input]);

    let perm_cmd = raw_permission_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);
    let recorded_cmd = recorded_raw_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);
    let tracked_cmd = tracked_raw_input
        .map(extract_command_from_input)
        .unwrap_or(CommandExtraction::Absent);

    let recorded_intra_conflict = input.recorded.is_some_and(|r| r.intra_command_conflict);
    let recorded_latest_malformed = input.recorded.is_some_and(|r| r.latest_command_malformed);
    let recorded_dropped_for_size = input.recorded.is_some_and(|r| r.dropped_for_size);
    let recorded_latest_digest = input.recorded.and_then(|r| r.latest_command_digest);
    let opened_mutation_seq = input.recorded.map_or(0, |r| r.command_mutation_seq);

    // Check for shell command presence across all sources (P1-3: contradictory `kind` cannot
    // hide a shell command in Category 3 or 4).
    let any_command_signal = raw_permission_input.is_some_and(has_any_command_key)
        || recorded_raw_input.is_some_and(has_any_command_key)
        || tracked_raw_input.is_some_and(has_any_command_key)
        || recorded_intra_conflict
        || recorded_latest_malformed
        || recorded_latest_digest.is_some();

    // The programs of the bridge commands sent, when no other command was.
    let sent = [raw_permission_input, recorded_raw_input];
    let commands = sent
        .into_iter()
        .flatten()
        .filter(|sent| has_any_command_key(sent));
    let programs: Option<Vec<String>> = commands
        .map(|sent| match extract_command_from_input(sent) {
            CommandExtraction::Extracted(command) => fallback_program(&command).map(str::to_owned),
            _ => None,
        })
        .collect();
    let programs = programs.filter(|programs| programs.is_empty() != any_command_signal);

    // Category 0: Screen tool and Code Mode masking, for a confirmed tool or a bridge command.
    if input.screen && (!input.doubtful || programs.is_some()) {
        let mut reason: Vec<String> = identity_label.into_iter().collect();
        if input.doubtful {
            for program in programs.unwrap_or_default() {
                push_unique(
                    &mut reason,
                    redaction.scrub_output_text(&format!("Runs {program}")),
                );
            }
            if effective_kind == Some("execute") && !any_command_signal {
                push_unique(&mut reason, "Command unavailable".to_owned());
            }
            push_redacted_target_paths(&mut reason, &shown_paths(&input), redaction);
        }
        return ApprovalBuild::Ready(ApprovalPresentation::simple(
            request_kind_for(effective_kind),
            "Screen tool".to_owned(),
            join_reason(reason),
            options,
        ));
    }
    let sent_title = raw_permission_input.and_then(goat2_contracts::extract_safe_cell_title);
    let cell_title = input.cell_title.or(sent_title.as_deref());
    let cell_title = redaction.scrub_safe_cell_title(cell_title.filter(|_| input.code_run));
    if input.code_run && !input.doubtful {
        return ApprovalBuild::Ready(ApprovalPresentation::simple(
            request_kind_for(effective_kind),
            cell_title.unwrap_or_else(|| "Code mode".to_owned()),
            identity_label,
            options,
        ));
    }
    let raw_description = raw_description.or_else(|| cell_title.clone());

    let is_command_approval = any_command_signal
        || (effective_kind == Some("execute") && (input.identity.is_none() || input.doubtful));

    // Category 2: Command approval (runs before FileChange/MCP/Permission so contradictory kind
    // cannot hide an executable command).
    if is_command_approval {
        return build_command_approval(CommandApprovalCtx {
            input: &input,
            perm_cmd,
            recorded_cmd,
            tracked_cmd,
            identity_label,
            raw_agent_title: raw_agent_title.as_deref(),
            raw_description: raw_description.as_deref(),
            options,
            recorded_intra_conflict,
            recorded_latest_malformed,
            recorded_dropped_for_size,
            recorded_latest_digest,
            opened_mutation_seq,
        });
    }

    // Category 3: FileChange (`edit` | `delete` | `move`) and FileRead (`read`) — evaluated
    // BEFORE Category 1 so MCP file operations also display actual target paths (P1-5).
    if let Some((request_kind, verb)) = match effective_kind {
        Some("edit") => Some((ProviderRequestKind::FileChange, "Edit")),
        Some("delete") => Some((ProviderRequestKind::FileChange, "Delete")),
        Some("move") => Some((ProviderRequestKind::FileChange, "Move")),
        Some("read") => Some((ProviderRequestKind::FileRead, "Read")),
        _ => None,
    } {
        return build_file_approval(
            &input,
            request_kind,
            verb,
            identity_label,
            raw_agent_title.as_deref(),
            raw_description.as_deref(),
            options,
        );
    }

    // Category 1 (identified non-shell, non-file MCP tools) and Category 4 (generic permissions).
    let display_title = raw_agent_title
        .or_else(|| input.tracked_tool.and_then(|t| t.title.clone()))
        .unwrap_or_else(|| "Permission requested".to_owned());
    let prompt = cell_title.unwrap_or_else(|| redaction.scrub_output_text(&display_title));
    let mut reason_parts: Vec<String> = Vec::new();
    if let Some(id_label) = identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    if let Some(ref desc) = raw_description {
        let scrubbed_d = redaction.scrub_output_text(desc);
        if scrubbed_d != prompt {
            push_unique(&mut reason_parts, scrubbed_d);
        }
    }
    if input.doubtful {
        push_redacted_target_paths(&mut reason_parts, &shown_paths(&input), redaction);
    }

    ApprovalBuild::Ready(ApprovalPresentation::simple(
        request_kind_for(effective_kind),
        prompt,
        join_reason(reason_parts),
        options,
    ))
}

struct UnavailableCommandCtx<'a> {
    why: &'a str,
    identity_label: Option<String>,
    raw_agent_title: Option<&'a str>,
    raw_description: Option<&'a str>,
    extra_paths: &'a ExtractedPaths,
    options: Vec<ApprovalOption>,
    redaction: &'a ToolRedaction,
    expected_command_digest: Option<CommandDigest>,
    was_dropped_for_size: bool,
    opened_mutation_seq: u64,
}

fn build_unavailable_command(mut ctx: UnavailableCommandCtx<'_>) -> ApprovalBuild {
    // Design P2-3: disallow session/always grants when the command is unavailable; keep 1-time
    // Accept / Decline / Cancel so agents omitting raw commands are not permanently wedged.
    strip_session_and_always_options(&mut ctx.options);
    let prompt = format!("Command unavailable ({})", ctx.why);
    let mut reason_parts: Vec<String> = Vec::new();
    if let Some(id_label) = ctx.identity_label {
        push_unique(&mut reason_parts, id_label);
    }
    let mut detail = format!("Full command unavailable from agent input: {}", ctx.why);
    if let Some(t) = ctx.raw_agent_title.filter(|t| !is_generic_command_title(t)) {
        let scrubbed_t = ctx.redaction.scrub_output_text(t);
        detail.push_str(&format!(" (agent title: \"{scrubbed_t}\")"));
    }
    detail.push('.');
    push_unique(&mut reason_parts, detail);
    if let Some(desc) = ctx.raw_description
        && ctx.raw_agent_title.is_none_or(|t| t.trim() != desc.trim())
    {
        let scrubbed_d = ctx.redaction.scrub_output_text(desc);
        push_unique(&mut reason_parts, format!("Description: {scrubbed_d}"));
    }
    push_redacted_target_paths(&mut reason_parts, ctx.extra_paths, ctx.redaction);
    ApprovalBuild::Ready(ApprovalPresentation {
        request_kind: ProviderRequestKind::Command,
        summary: prompt.clone(),
        prompt,
        reason: join_reason(reason_parts),
        options: ctx.options,
        suppress_session: true,
        track_command_toctou: true,
        expected_command_digest: ctx.expected_command_digest,
        was_dropped_for_size: ctx.was_dropped_for_size,
        opened_mutation_seq: ctx.opened_mutation_seq,
    })
}

fn request_kind_for(kind: Option<&str>) -> ProviderRequestKind {
    match kind {
        Some("execute") => ProviderRequestKind::Command,
        Some("edit" | "delete" | "move") => ProviderRequestKind::FileChange,
        Some("read") => ProviderRequestKind::FileRead,
        _ => ProviderRequestKind::Permission,
    }
}

/// Extract a sanitized map subset of `tool_call` fields for `!root_session` normalization so a
/// subagent's permission never touches the root session's `TurnProjector`.
pub(crate) fn local_tool_state(
    projected_call: &Value,
    flavor: &dyn crate::flavor::AcpFlavor,
) -> crate::items::ToolState {
    let mut state = crate::items::ToolState {
        tool_call_id: text_field(projected_call, "toolCallId").unwrap_or_default(),
        ..Default::default()
    };
    state.merge(projected_call);
    flavor.normalize_tool_call(state)
}

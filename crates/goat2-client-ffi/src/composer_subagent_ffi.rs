//! UniFFI megazord facade for Wave 20-R R-20C + R-20D:
//! - R-20C: Canonical Subagent vs Launched-Subthread classifier, cycle-safe nested tree fold,
//!   mixed fold summary counts, and `TurnThreadCards` extraction / cross-machine placement.
//! - R-20D: Canonical UTF-16 safe Composer `$`, `@`, `/`, `#` trigger parser, typed `/slash`
//!   menu & send-intercept router, and `ComposerContextRecord` / `<goat_context version="1">`
//!   serializer, display extractor, and draft collapser.
//!
//! Strictly synchronous, 100% additive, panic-contained at every FFI boundary.

mod child_types;
mod composer_types;
mod skill_types;

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::composer_subagent as core;

pub use child_types::*;
pub use composer_types::*;
pub use skill_types::*;

// ============================================================================
// Sync-Only Panic-Contained UniFFI Exports (R-20C)
// ============================================================================

#[uniffi::export]
pub fn classify_thread_child(
    input: FfiThreadChildClassificationInput,
) -> FfiThreadChildClassification {
    catch_unwind(AssertUnwindSafe(|| {
        let core_in: core::ThreadChildClassificationInput = input.into();
        core::classify_thread_child(&core_in).into()
    }))
    .unwrap_or(FfiThreadChildClassification {
        kind: FfiThreadChildKind::Root,
        subagent_origin: None,
        is_remote_delegated: false,
        folds_under_launcher_row: false,
        hidden_from_top_level_list: false,
        target_parent_thread_id: None,
        target_parent_environment_id: None,
    })
}

#[uniffi::export]
pub fn fold_nested_thread_tree(
    nodes: Vec<FfiThreadFoldNodeInput>,
    options: FfiThreadFoldOptions,
) -> FfiThreadFoldResult {
    catch_unwind(AssertUnwindSafe(|| {
        let core_nodes: Vec<core::ThreadFoldNodeInput> =
            nodes.into_iter().map(Into::into).collect();
        core::fold_nested_thread_tree(&core_nodes, options.into()).into()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn summarize_mixed_fold(
    parent_scoped_id: String,
    children: Vec<FfiFoldedNestedChild>,
) -> FfiMixedFoldSummary {
    catch_unwind(AssertUnwindSafe(|| {
        let core_children: Vec<core::FoldedNestedChild> =
            children.into_iter().map(Into::into).collect();
        core::summarize_mixed_fold(&parent_scoped_id, &core_children).into()
    }))
    .unwrap_or_else(|_| FfiMixedFoldSummary {
        parent_scoped_id,
        subthread_count: 0,
        subagent_count: 0,
        total_count: 0,
        running: 0,
        needs_you: 0,
        unseen: 0,
        dots: Vec::new(),
        summary_text: "0 threads".to_owned(),
    })
}

#[uniffi::export]
pub fn summarize_mixed_fold_with_host_counts(
    base: FfiMixedFoldSummary,
    host_counts: FfiHostChildCounts,
) -> FfiMixedFoldSummary {
    let fallback = base.clone();
    catch_unwind(AssertUnwindSafe(|| {
        let core_base: core::MixedFoldSummary = base.into();
        core::summarize_mixed_fold_with_host_counts(&core_base, host_counts.into()).into()
    }))
    .unwrap_or(fallback)
}

/// The host roll-up for counts that also hold children with a row of their own.
#[uniffi::export]
pub fn summarize_mixed_fold_with_unfolded(
    base: FfiMixedFoldSummary,
    host_counts: FfiHostChildCounts,
    unfolded: FfiLaunchUnfoldedSummary,
) -> FfiMixedFoldSummary {
    let fallback = base.clone();
    catch_unwind(AssertUnwindSafe(|| {
        let core_base: core::MixedFoldSummary = base.into();
        core::summarize_mixed_fold_with_unfolded(&core_base, host_counts.into(), &unfolded.into())
            .into()
    }))
    .unwrap_or(fallback)
}

#[uniffi::export]
pub fn collect_turn_thread_targets(items: Vec<FfiTurnThreadItemInput>) -> Vec<FfiTurnThreadTarget> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_items: Vec<core::TurnThreadItemInput> =
            items.into_iter().map(Into::into).collect();
        core::collect_turn_thread_targets(&core_items)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn kept_turn_thread_result_place(
    thread_id: String,
    item: FfiTurnThreadItemInput,
) -> Option<FfiKeptThreadPlace> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_item: core::TurnThreadItemInput = item.into();
        core::kept_turn_thread_result_place(&thread_id, &core_item)
            .map(|(host, node_id)| FfiKeptThreadPlace { host, node_id })
    }))
    .ok()
    .flatten()
}

#[uniffi::export]
pub fn lookup_turn_thread_card_place(
    thread_id: String,
    host: Option<String>,
    node_id: Option<String>,
    local_node_id: Option<String>,
    known_machines: Vec<FfiKnownMachineEntry>,
    context_node_id: Option<String>,
) -> FfiTurnThreadCardLookup {
    catch_unwind(AssertUnwindSafe(|| {
        let core_known: Vec<core::KnownMachineEntry> =
            known_machines.into_iter().map(Into::into).collect();
        core::lookup_turn_thread_card_place(
            &thread_id,
            host.as_deref(),
            node_id.as_deref(),
            local_node_id.as_deref(),
            &core_known,
            context_node_id.as_deref(),
        )
        .into()
    }))
    .unwrap_or(FfiTurnThreadCardLookup {
        thread_id,
        machine_node_id: None,
        machine_name: None,
        ambiguous: false,
        unknown_host: None,
    })
}

// ============================================================================
// Sync-Only Panic-Contained UniFFI Exports (R-20D)
// ============================================================================

#[uniffi::export]
pub fn composer_detect_canonical_trigger(
    text: String,
    cursor_utf16: u32,
    surface: FfiComposerSurface,
) -> Option<FfiCanonicalTriggerMatch> {
    catch_unwind(AssertUnwindSafe(|| {
        core::detect_composer_trigger(&text, cursor_utf16, surface.into()).map(Into::into)
    }))
    .ok()
    .flatten()
}

#[uniffi::export]
pub fn composer_is_cursor_in_markdown_code(text: String, cursor_utf16: u32) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core::is_cursor_in_markdown_code_context(&text, cursor_utf16)
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn composer_is_currency_amount(query: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| core::is_currency_amount_query(&query))).unwrap_or(false)
}

#[uniffi::export]
pub fn composer_parse_mention_query(raw_query: String) -> FfiParsedMentionQuery {
    catch_unwind(AssertUnwindSafe(|| {
        core::parse_mention_query(&raw_query).into()
    }))
    .unwrap_or_else(|_| FfiParsedMentionQuery {
        prefix: None,
        query: raw_query.clone(),
        raw_query,
    })
}

#[uniffi::export]
pub fn composer_should_fetch_computer_use_targets(raw_query: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core::should_fetch_computer_use_targets(&raw_query)
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn composer_bare_at_categories(include_tab: bool) -> Vec<FfiMentionCategoryItem> {
    catch_unwind(AssertUnwindSafe(|| {
        core::bare_at_categories(include_tab)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_replace_canonical_trigger(
    text: String,
    range_start_utf16: u32,
    range_end_utf16: u32,
    insertion: String,
    append_space: bool,
    swallow_trailing_space: bool,
) -> FfiCanonicalTokenReplacement {
    catch_unwind(AssertUnwindSafe(|| {
        core::replace_trigger_range_cleanly(
            &text,
            range_start_utf16,
            range_end_utf16,
            &insertion,
            append_space,
            swallow_trailing_space,
        )
        .into()
    }))
    .unwrap_or_else(|_| FfiCanonicalTokenReplacement {
        cursor_utf16: text.encode_utf16().count() as u32,
        text,
    })
}

#[uniffi::export]
pub fn composer_serialize_file_link(path: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::serialize_composer_file_link(&path)
    }))
    .unwrap_or(path)
}

/// `[Title](goat-thread://v1/<id>)` for a picked thread, or `None` for an id no link can hold.
#[uniffi::export]
pub fn composer_serialize_thread_link(title: String, thread_id: String) -> Option<String> {
    catch_unwind(AssertUnwindSafe(|| {
        core::serialize_composer_thread_link(&title, &thread_id)
    }))
    .ok()
    .flatten()
}

/// `[Name](goat-context://v1/app/<app id>)` for a picked app, or `None` for an empty or unprintable id.
#[uniffi::export]
pub fn composer_serialize_app_link(name: String, app_id: String) -> Option<String> {
    catch_unwind(AssertUnwindSafe(|| {
        core::serialize_composer_app_link(&name, &app_id)
    }))
    .ok()
    .flatten()
}

#[uniffi::export]
pub fn composer_score_trigger_text(
    raw_query: String,
    primary: String,
    aliases: Vec<String>,
    description: Option<String>,
    description_weight: f64,
) -> Option<f64> {
    catch_unwind(AssertUnwindSafe(|| {
        core::score_composer_text(
            &raw_query,
            &primary,
            &aliases,
            description.as_deref(),
            description_weight,
        )
    }))
    .ok()
    .flatten()
}

/// [`composer_score_trigger_text`] with any number of weighted fields.
#[uniffi::export]
pub fn composer_score_trigger_fields(
    raw_query: String,
    primary: String,
    aliases: Vec<String>,
    secondary: Vec<FfiWeightedSearchField>,
) -> Option<f64> {
    catch_unwind(AssertUnwindSafe(|| {
        let fields: Vec<core::WeightedSearchField> =
            secondary.into_iter().map(Into::into).collect();
        core::score_composer_fields(&raw_query, &primary, &aliases, &fields)
    }))
    .ok()
    .flatten()
}

/// Ranks a trigger's rows in one call: `100 * match + prior`, best first, rows without a match left out.
#[uniffi::export]
pub fn composer_rank_trigger_candidates(
    raw_query: String,
    candidates: Vec<FfiComposerRankCandidate>,
) -> Vec<FfiComposerRankedCandidate> {
    catch_unwind(AssertUnwindSafe(|| {
        let rows: Vec<core::ComposerRankCandidate> =
            candidates.into_iter().map(Into::into).collect();
        core::rank_composer_candidates(&raw_query, &rows)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_rank_slash_menu(
    query: String,
    commands: Vec<FfiProviderSlashCommandInput>,
    skills: Vec<FfiSkillRankInput>,
    context: FfiSkillRankContext,
) -> FfiSlashMenuRanking {
    catch_unwind(AssertUnwindSafe(|| {
        let commands: Vec<core::ProviderSlashCommandInput> =
            commands.into_iter().map(Into::into).collect();
        let skills: Vec<core::SkillRankInput> = skills.into_iter().map(Into::into).collect();
        core::rank_slash_menu(&query, &commands, &skills, &context.into()).into()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_rank_skill_menu(
    query: String,
    skills: Vec<FfiSkillRankInput>,
    context: FfiSkillRankContext,
) -> Vec<FfiRankedSkill> {
    catch_unwind(AssertUnwindSafe(|| {
        let skills: Vec<core::SkillRankInput> = skills.into_iter().map(Into::into).collect();
        core::rank_skill_menu(&query, &skills, &context.into())
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_rank_recent_mentions(usage: Vec<FfiMentionUsage>, now_ms: i64) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let usage: Vec<core::MentionUsage> = usage.into_iter().map(Into::into).collect();
        core::rank_recent_mentions(&usage, now_ms)
    }))
    .unwrap_or_default()
}

/// The picks to keep after one more. A failure keeps them as they were.
#[uniffi::export]
pub fn composer_record_mention_pick(
    usage: Vec<FfiMentionUsage>,
    id: String,
    now_ms: i64,
) -> Vec<FfiMentionUsage> {
    catch_unwind(AssertUnwindSafe(|| {
        let usage: Vec<core::MentionUsage> = usage.iter().cloned().map(Into::into).collect();
        core::record_mention_pick(&usage, &id, now_ms)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or(usage)
}

#[uniffi::export]
pub fn composer_build_slash_menu(
    query: String,
    context: FfiComposerSlashContext,
) -> Vec<FfiComposerSlashMenuItem> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_ctx: core::ComposerSlashContext = context.into();
        core::build_slash_command_menu(&query, &core_ctx)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_route_slash_command(
    raw_text: String,
    context: FfiComposerSlashContext,
) -> FfiComposerSlashRoute {
    catch_unwind(AssertUnwindSafe(|| {
        let core_ctx: core::ComposerSlashContext = context.into();
        core::route_submitted_slash_command(&raw_text, &core_ctx).into()
    }))
    .unwrap_or(FfiComposerSlashRoute::PassThrough { text: raw_text })
}

#[uniffi::export]
pub fn composer_canonical_capability_uri(capability: FfiComposerCapabilityKind) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::canonical_capability_uri(capability.into()).to_owned()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn composer_expand_capability_chips(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::expand_capability_chips_for_send(&text)
    }))
    .unwrap_or(text)
}

#[uniffi::export]
pub fn composer_prepare_message_for_send(
    send_path: FfiComposerSendPath,
    text: String,
    records: Vec<FfiComposerContextRecordInput>,
    options: FfiComposerSendSerializeOptions,
) -> Result<FfiPreparedComposerMessage, FfiComposerContextError> {
    match catch_unwind(AssertUnwindSafe(|| {
        let core_records: Vec<core::ComposerContextRecordInput> =
            records.into_iter().map(Into::into).collect();
        core::prepare_composer_message_for_send(
            send_path.into(),
            &text,
            &core_records,
            options.into(),
        )
        .map(Into::into)
        .map_err(Into::into)
    })) {
        Ok(res) => res,
        Err(_) => Err(FfiComposerContextError::InternalError),
    }
}

#[uniffi::export]
pub fn composer_extract_goat_context_for_display(text: String) -> Option<FfiExtractedGoatContext> {
    catch_unwind(AssertUnwindSafe(|| {
        core::extract_goat_context_for_display(&text).map(Into::into)
    }))
    .ok()
    .flatten()
}

#[uniffi::export]
pub fn composer_collapse_goat_context_for_draft(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::collapse_goat_context_for_draft(&text)
    }))
    .unwrap_or(text)
}

#[uniffi::export]
pub fn composer_strip_goat_context_envelope(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::strip_goat_context_envelope(&text)
    }))
    .unwrap_or(text)
}

//! Canonical R-20C + R-20D mobile/desktop client logic in Rust:
//! - [`child_kind`] & [`nested_fold`]: Subagent vs Launched-Subthread classifier, cycle-safe nested
//!   tree fold, and mixed fold summary counts.
//! - [`turn_thread_cards`]: `TurnThreadCards` target extraction, lazy placement, and machine lookup.
//! - [`feed_thread_titles`]: titles of other threads read from the loaded feed.
//! - [`bot_address`]: the bot a typed `@name` means, Korean particles included.
//! - [`composer_triggers`] & [`slash_router`]: UTF-16 safe `$`, `@`, `/`, `#` trigger parser,
//!   CommonMark code detector, typed `/slash` catalog & send-intercept router.
//! - [`skill_ranking`] & [`mention_usage`]: the two zones of the skill menus, and what was picked before.
//! - [`secret_scan`] & [`secret_refs`]: keys in composer text, and the references a message carries instead of them.
//! - [`context_serializer`] & [`context_envelope`]: Canonical `ComposerContextRecord` wire
//!   validation/serialization (`context_links` reads and writes links, `context_codec` the text and JSON forms) and `<goat_context version="1">` expander, extractor, and collapser.

pub mod bot_address;
pub mod child_kind;
mod composer_file_links;
pub mod composer_scoring;
pub mod composer_triggers;
mod context_codec;
pub mod context_envelope;
mod context_links;
pub mod context_serializer;
pub mod feed_thread_titles;
pub mod mention_usage;
pub mod nested_fold;
pub mod secret_refs;
pub mod secret_request;
pub mod secret_scan;
pub mod skill_ranking;
pub mod slash_ranking;
pub mod slash_router;
pub mod turn_thread_cards;

#[cfg(test)]
mod gap_tests;
#[cfg(test)]
mod tests;

pub use bot_address::{
    AddressableBot, KoreanAddress, TypedBotAddress, bot_chat_context_record, bot_mention_aliases,
    bot_recipient_context_record, find_addressed_bot, format_bot_handle, korean_address,
    read_typed_bot_address,
};
pub use child_kind::{
    EscapedLaunchChild, FoldedNestedChild, HostChildCounts, LaunchChildState, LaunchLift,
    LaunchUnfoldedSummary, MixedFoldSummary, OrganizedParentMode, SubagentOrigin,
    ThreadChildClassification, ThreadChildClassificationInput, ThreadChildKind,
    ThreadFoldNodeInput, ThreadFoldOptions, ThreadFoldResult, classify_thread_child,
    summarize_mixed_fold, summarize_mixed_fold_with_host_counts,
    summarize_mixed_fold_with_unfolded,
};
pub use composer_file_links::serialize_composer_file_link;
pub use composer_scoring::{
    ComposerRankCandidate, ComposerRankedCandidate, WeightedSearchField, rank_composer_candidates,
    score_composer_fields, score_composer_text,
};
pub use composer_triggers::{
    ComposerSlashActionKind, ComposerSlashContext, ComposerSlashMenuItem, ComposerSlashRoute,
    ComposerSurface, ComposerTriggerKind, ComposerTriggerMatch, MentionCategoryItem,
    MentionPrefixKind, ParsedMentionQuery, ProviderSlashCommandInput, SlashSkillInput,
    TokenReplacement, bare_at_categories, detect_composer_trigger, is_currency_amount_query,
    is_cursor_in_markdown_code_context, parse_mention_query, replace_trigger_range_cleanly,
    should_fetch_computer_use_targets,
};
pub use context_codec::{
    ComposerContextLink, closed_code_ranges_utf16, context_draft_links, context_mention_id,
    context_plain_text, decode_context_records, encode_context_records, format_context_reference,
    link_plain_mentions, serialize_composer_tab_link, validate_context_records,
};
pub use context_envelope::{
    collapse_goat_context_for_draft, expand_capability_chips_for_send,
    extract_goat_context_for_display, strip_goat_context_envelope,
};
pub use context_links::{
    app_context_id, app_id_of_context_id, serialize_composer_app_link,
    serialize_composer_thread_link,
};
pub use context_serializer::{
    ComposerCapabilityKind, ComposerContextError, ComposerContextRecordInput,
    ComposerContextRecordKind, ComposerSendPath, ComposerSendSerializeOptions,
    ExtractedGoatContext, PreparedComposerMessage, canonical_capability_uri,
    prepare_composer_message_for_send, remote_machine_ref,
};
pub use feed_thread_titles::{
    CrossThreadFeedEntry, FeedThreadName, FeedThreadTitleIndex, collect_cross_thread_targets,
};
pub use mention_usage::{
    MentionUsage, mention_frecency, rank_recent_mentions, record_mention_pick,
};
pub use nested_fold::fold_nested_thread_tree;
pub use secret_refs::{
    SecretReference, SecretReferenceKind, is_one_password_reference, read_secret_references,
};
pub use secret_request::{
    ProjectedRequestSecret, ProjectedSecretItemKind, ProjectedVaultChoice, project_request_secret,
};
pub use secret_scan::{ComposerSecret, is_valid_secret_name, scan_composer_secrets};
pub use skill_ranking::{
    RankedSkill, SkillRankContext, SkillRankInput, SkillSourceKind, SkillZone, rank_skill_menu,
};
pub use slash_ranking::{SlashMenuRanking, rank_slash_menu};
pub use slash_router::{build_slash_command_menu, route_submitted_slash_command};
pub use turn_thread_cards::{
    GoatThreadCallKind, KnownMachineEntry, TurnThreadCardLookup, TurnThreadCardVia,
    TurnThreadItemInput, TurnThreadTarget, collect_turn_thread_targets,
    kept_turn_thread_result_place, lookup_turn_thread_card_place,
};

//! Three-source incremental watermarked activity harvesters:
//! 1. Recent Threads (`Store::cards_after` + epoch/reset recovery, zero transcript scans).
//! 2. GitHub Connector (`ForgeHost::harvest_repo_activity` conditional REST ETag + `allow_reserve: false`,
//!    plus `ForgeHost::pull_request_watch_fingerprints` for same-SHA CI check & review changes).
//! 3. Opted-in Passive Slack & Discord Context Sweep (strictly read-only, oldest-first pagination,
//!    `neutralize_channel_text`, zero writes to `<dataDir>/memory/`, zero auto-replies).

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::{BTreeMap, HashMap, HashSet};

use goat2_contracts::{
    CardCursor, LatestRunOutcome, ProactiveBotSettings, ProactiveBriefingItem, ProactiveDraft,
    ProactiveDraftPlatform, ProactiveDraftStatus, ProactiveSourceKind, ProactiveUrgencyTier,
    ProactiveWatchRule, PullRequestRef, ThreadCard, ThreadKind, ThreadStatus,
};
use goat2_host_channels::discord_passive::compare_snowflakes;
use goat2_host_channels::watch::PageMiss;
use goat2_host_core::core::Host;
use goat2_host_forge::host::{
    ForgeCredentialSweep, ForgeHostError, HarvestedRelease, HarvestedWorkflowRun,
    RepoActivityHarvestInput,
};
use goat2_host_forge::protocol::WatchFingerprintRead;
use goat2_host_ports::untrusted::neutralize_channel_text;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::path::PathBuf;

use super::channels::{self, can_draft, label};
use super::memory_sync::{
    StructuredCiState, StructuredPrState, StructuredProjectActivity, StructuredReviewState,
    StructuredThreadState, sanitize_slug,
};
use super::store::{ProactiveStore, SourceWatermark, sha256_hex};
use super::watches::{rules_for, signal};

const MAX_THREADS_PER_SWEEP: usize = 40;
const MAX_THREADS_PER_PROJECT: usize = 20;
const MAX_REPOS_PER_SWEEP: usize = 15;
const MAX_PRS_PER_REPO: usize = 20;
const MAX_ISSUES_PER_REPO: usize = 20;
const MAX_OPEN_PRS_TO_WATCH: usize = 15;
const MAX_MESSAGES_PER_CHANNEL: usize = 30;
const MAX_SLACK_BACKLOG_PAGES: usize = 5;
/// How far behind a channel's reading may fall while a backlog is worked off.
const MAX_BEHIND_MS: i64 = 3 * 24 * 60 * 60 * 1000;
/// How long a channel is left alone after the platform refused it.
const REFUSED_WAIT_MS: i64 = 60 * 60 * 1000;

mod github_signals;
use github_signals::{HostBreaker, push_failed_runs, push_releases};

/// Aggregated output from one incremental harvest sweep across all enabled sources.
#[derive(Debug, Default)]
pub struct HarvestBatch {
    pub items: Vec<ProactiveBriefingItem>,
    pub drafts: Vec<ProactiveDraft>,
    pub pending_watermarks: Vec<SourceWatermark>,
    pub project_memory_updates: BTreeMap<String, Vec<StructuredProjectActivity>>,
    pub sources_scanned: Vec<String>,
    pub incomplete_sources: Vec<String>,
    pub token_cost_est: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredOpenPrFingerprint {
    status_fp: String,
    remarks_fp: String,
    head_sha: String,
}

/// What one check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarvestScope {
    /// A change in a local thread: no network.
    ThreadsOnly,
    AllEnabled,
}

/// The first check of a source looks back one day and no further.
pub(super) const FIRST_RUN_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_FIRST_RUN_ITEMS_PER_REPO: usize = 5;
/// A forge host without a usable login is asked again after 15 minutes, doubling up to 4 hours.
const HOST_COOLDOWN_MS: i64 = 15 * 60 * 1000;
const MAX_HOST_COOLDOWN_MS: i64 = 4 * 60 * 60 * 1000;
const HOST_KIND: &str = "github_host";

pub(super) fn host_cooldown_ms(failures: u32) -> i64 {
    HOST_COOLDOWN_MS
        .saturating_mul(1 << failures.saturating_sub(1).min(8))
        .min(MAX_HOST_COOLDOWN_MS)
}

/// Marks the first run on this machine: the thread cursor goes to now, and only threads that need
/// the person and changed in the last day become items. Returns whether this was the first run.
pub(super) fn seed_first_run(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
) -> Result<bool, String> {
    if store.baseline_ms()?.is_some() {
        return Ok(false);
    }
    let first = store.get_watermark("threads", "global")?.is_none();
    let mut batch = HarvestBatch::default();
    if first {
        harvest_threads(host, store, settings, now_ms, &mut batch);
    }
    batch.pending_watermarks.push(SourceWatermark {
        source_kind: "baseline".into(),
        source_id: "global".into(),
        updated_at_ms: now_ms,
        ..Default::default()
    });
    store.commit_harvest_batch_atomic(
        &batch.items,
        &[],
        &batch.pending_watermarks,
        // Held for the morning briefing, so turning proactive on never interrupts by itself.
        super::store::DedupStatus::Deferred,
        now_ms,
    )?;
    Ok(first)
}

/// Runs the harvesters of `scope` respecting caps, watermarks, and muted lists. `manual` is the
/// person's own "Run now", which also tries a host that is waiting after a failure.
pub async fn harvest_sources(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    scope: HarvestScope,
    manual: bool,
    now_ms: i64,
) -> HarvestBatch {
    let mut batch = HarvestBatch::default();

    if settings.sources.threads_enabled {
        harvest_threads(host, store, settings, now_ms, &mut batch);
    }
    if scope == HarvestScope::ThreadsOnly {
        return batch;
    }
    if settings.sources.github_enabled {
        harvest_github(host, store, settings, manual, now_ms, &mut batch).await;
    }
    if settings.sources.slack_enabled && !settings.sources.slack_channel_ids.is_empty() {
        harvest_slack_passive(host, store, settings, now_ms, &mut batch).await;
    }
    if settings.sources.discord_enabled && !settings.sources.discord_channel_ids.is_empty() {
        harvest_discord_passive(host, store, settings, now_ms, &mut batch).await;
    }

    batch
}

// ---------------------------------------------------------------------------
// Source 1: Recent Threads (zero transcript scans, epoch + reset safe)
// ---------------------------------------------------------------------------

fn harvest_threads(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    batch.sources_scanned.push("threads".into());
    let wm = store
        .get_watermark("threads", "global")
        .ok()
        .flatten()
        .unwrap_or_else(|| SourceWatermark {
            source_kind: "threads".into(),
            source_id: "global".into(),
            ..Default::default()
        });

    let cursor = wm
        .epoch
        .as_deref()
        .zip(wm.cursor.as_deref().and_then(|c| c.parse::<u64>().ok()))
        .map(|(epoch, card_seq)| CardCursor {
            epoch: epoch.to_owned().into(),
            card_seq,
            remotes: Default::default(),
        });

    let read = host.store().cards_after(cursor.as_ref());
    let is_reset = read.reset.is_some();
    let mut cards = read.cards;
    let first_run = wm.cursor.is_none();
    let head = read.cursor.card_seq;
    if first_run {
        cards.retain(|card| {
            (card.needs_you.is_some() || card.status == ThreadStatus::Failed)
                && parse_rfc3339_ms(&card.updated_at).is_some_and(|at| at >= now_ms - FIRST_RUN_MS)
        });
    }
    let next_epoch = Some(read.cursor.epoch.as_str().to_owned());

    if is_reset {
        // Ascending `(updated_at, id)` order on reset so capped catch-up never skips items.
        cards.sort_by(|a, b| {
            a.updated_at
                .cmp(&b.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
    } else {
        // Ascending `card_seq` order so watermark advances strictly to last processed card.
        cards.sort_by_key(|c| c.card_seq);
    }

    let project_names: HashMap<String, String> = host
        .forge_state()
        .projects()
        .as_ref()
        .ok()
        .map(|p| {
            p.list(false)
                .into_iter()
                .map(|proj| (proj.id.as_str().to_owned(), proj.title.as_str().to_owned()))
                .collect()
        })
        .unwrap_or_default();

    let mut per_project_counts: HashMap<String, usize> = HashMap::new();
    let mut processed = 0usize;
    let mut last_processed_seq: Option<u64> = wm.cursor.as_deref().and_then(|c| c.parse().ok());
    let mut truncated = false;

    for card in &cards {
        if processed >= MAX_THREADS_PER_SWEEP {
            truncated = true;
            break;
        }
        // Never self-ingest bot root conversations or archived threads.
        if card.kind == ThreadKind::Bot || card.archived_at.is_some() {
            last_processed_seq = Some(card.card_seq);
            continue;
        }
        let project_id = card
            .project_id
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or("workspace");
        if settings.muted_projects.iter().any(|m| m == project_id) {
            last_processed_seq = Some(card.card_seq);
            continue;
        }
        // Before its title or question is read: neither an item nor project memory may name it.
        if host.keeps_workspace_data(&card.id) {
            last_processed_seq = Some(card.card_seq);
            continue;
        }
        let proj_count = per_project_counts.entry(project_id.to_owned()).or_insert(0);
        if *proj_count >= MAX_THREADS_PER_PROJECT {
            // Stop at the first unprocessed card so the global `card_seq` watermark never
            // advances past an unharvested card (resumes here on the next sweep).
            truncated = true;
            break;
        }

        if let Some((item, mem_state)) = classify_thread_card(card, project_id, &project_names) {
            *proj_count += 1;
            processed += 1;
            let slug = sanitize_slug(
                project_names
                    .get(project_id)
                    .map(String::as_str)
                    .unwrap_or(project_id),
            );
            let date = iso_date_prefix(&card.updated_at);
            batch.project_memory_updates.entry(slug).or_default().push(
                StructuredProjectActivity::Thread {
                    short_id: short_id(card.id.as_str()),
                    state: mem_state,
                    updated_date: date,
                },
            );
            batch.items.push(item);
        }
        last_processed_seq = Some(card.card_seq);
    }

    if truncated {
        batch.incomplete_sources.push("threads".into());
    }
    if first_run {
        // Everything before now is history, whatever the caps above left out.
        last_processed_seq = Some(head);
    }

    let updated_wm = SourceWatermark {
        source_kind: "threads".into(),
        source_id: "global".into(),
        epoch: next_epoch.or(wm.epoch),
        cursor: last_processed_seq.map(|s| s.to_string()),
        cursor_tie_ids: Vec::new(),
        etag: None,
        state_fingerprint: wm.state_fingerprint,
        open_pr_fps_json: None,
        consecutive_failures: 0,
        backoff_until_ms: None,
        updated_at_ms: now_ms,
    };
    batch.pending_watermarks.push(updated_wm);
}

fn classify_thread_card(
    card: &ThreadCard,
    project_id: &str,
    project_names: &HashMap<String, String>,
) -> Option<(ProactiveBriefingItem, StructuredThreadState)> {
    let project_label = project_names
        .get(project_id)
        .map(String::as_str)
        .unwrap_or(project_id);
    let updated_ms = parse_rfc3339_ms(&card.updated_at).unwrap_or(0);
    let title_clean = truncate_chars(card.title.trim(), 96);

    // A question whose words ask nothing ("NEEDS INPUT: none", "없음") is no reason to call the
    // person: it falls through to the thread's other states.
    let asks_nothing = card.needs_you.as_ref().is_some_and(|needs| {
        needs.kind == goat2_contracts::RequestKind::Question
            && goat2_host_ports::bot::empty_prompt::EmptyPromptFilter::asks_nothing(&needs.summary)
    });
    if let Some(needs) = card.needs_you.as_ref().filter(|_| !asks_nothing) {
        let state_hash =
            sha256_hex(format!("needs_you:{}:{}", card.updated_at, needs.summary).as_bytes());
        let item = ProactiveBriefingItem {
            cause_key: format!("thread_needs_you:{}:{}", card.id, &state_hash[..12]),
            source_kind: ProactiveSourceKind::Threads,
            urgency: ProactiveUrgencyTier::Interrupt,
            title: if title_clean.is_empty() {
                "Thread waiting for your input".into()
            } else {
                title_clean
            },
            summary: truncate_chars(needs.summary.trim(), 180),
            source_label: format!("{project_label} · Thread"),
            mute_source_id: project_id.to_owned(),
            updated_at_ms: updated_ms,
            thread_id: Some(card.id.as_str().to_owned()),
            external_url: None,
            repo: None,
            project_id: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
            draft_id: None,
            why_surfaced: "Thread is waiting for your decision or input".into(),
            watch: None,
        };
        return Some((item, StructuredThreadState::NeedsYou));
    }

    if card.status == ThreadStatus::Failed
        || matches!(card.latest_run_outcome, Some(LatestRunOutcome::Failed))
    {
        let ts = card
            .latest_run_completed_at
            .as_deref()
            .unwrap_or(&card.updated_at);
        let state_hash = sha256_hex(format!("failed:{ts}").as_bytes());
        let excerpt = if card.latest_answer_excerpt.trim().is_empty() {
            "Run ended with an error."
        } else {
            card.latest_answer_excerpt.as_str()
        };
        let item = ProactiveBriefingItem {
            cause_key: format!("thread_failed:{}:{}", card.id, &state_hash[..12]),
            source_kind: ProactiveSourceKind::Threads,
            urgency: ProactiveUrgencyTier::Interrupt,
            title: if title_clean.is_empty() {
                "Thread run failed".into()
            } else {
                title_clean
            },
            summary: truncate_chars(excerpt.trim(), 180),
            source_label: format!("{project_label} · Thread"),
            mute_source_id: project_id.to_owned(),
            updated_at_ms: updated_ms,
            thread_id: Some(card.id.as_str().to_owned()),
            external_url: None,
            repo: None,
            project_id: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
            draft_id: None,
            why_surfaced: "Recent thread run failed".into(),
            watch: None,
        };
        return Some((item, StructuredThreadState::Failed));
    }

    if matches!(card.latest_run_outcome, Some(LatestRunOutcome::Completed))
        && card.latest_run_completed_at.is_some()
    {
        let ts = card
            .latest_run_completed_at
            .as_deref()
            .unwrap_or(&card.updated_at);
        let state_hash = sha256_hex(format!("completed:{ts}").as_bytes());
        let excerpt = if card.latest_answer_excerpt.trim().is_empty() {
            "Completed recent work."
        } else {
            card.latest_answer_excerpt.as_str()
        };
        let item = ProactiveBriefingItem {
            cause_key: format!("thread_completed:{}:{}", card.id, &state_hash[..12]),
            source_kind: ProactiveSourceKind::Threads,
            urgency: ProactiveUrgencyTier::Digest,
            title: if title_clean.is_empty() {
                "Thread completed".into()
            } else {
                title_clean
            },
            summary: truncate_chars(excerpt.trim(), 180),
            source_label: format!("{project_label} · Thread"),
            mute_source_id: project_id.to_owned(),
            updated_at_ms: updated_ms,
            thread_id: Some(card.id.as_str().to_owned()),
            external_url: None,
            repo: None,
            project_id: card.project_id.as_ref().map(|p| p.as_str().to_owned()),
            draft_id: None,
            why_surfaced: "Thread finished work since last check".into(),
            watch: None,
        };
        return Some((item, StructuredThreadState::Completed));
    }

    None
}

mod github;
use github::harvest_github;

mod passive;
use passive::*;

/// Deterministic zero-token passive channel signal classifier (EN + KO).
/// Returns `Some((urgency, reason, needs_draft_reply))` or `None` for low-signal chatter.
pub fn classify_passive_channel_text(
    text: &str,
) -> Option<(ProactiveUrgencyTier, &'static str, bool)> {
    let lower = text.to_lowercase();
    let urgent_keywords = [
        "blocked",
        "blocker",
        "urgent",
        "broken",
        "outage",
        "incident",
        "hotfix",
        "can you review",
        "please review",
        "need your",
        "블로커",
        "긴급",
        "장애",
        "확인 부탁",
        "리뷰 부탁",
    ];
    if urgent_keywords.iter().any(|kw| lower.contains(kw)) {
        return Some((
            ProactiveUrgencyTier::Nudge,
            "High-signal blocker or action request in opted-in channel",
            true,
        ));
    }
    let has_question = text.contains('?');
    let action_keywords = [
        "review", "deploy", "release", "merge", "pr #", "decision", "approved", "배포", "머지",
        "결정", "리뷰", "질문",
    ];
    if has_question && action_keywords.iter().any(|kw| lower.contains(kw)) {
        return Some((
            ProactiveUrgencyTier::Nudge,
            "Question needing attention in opted-in channel",
            true,
        ));
    }
    if action_keywords.iter().any(|kw| lower.contains(kw)) && text.chars().count() >= 18 {
        return Some((
            ProactiveUrgencyTier::Digest,
            "Team decision or project highlight in opted-in channel",
            false,
        ));
    }
    None
}

fn suggest_private_draft(source_excerpt: &str) -> String {
    let snippet = truncate_chars(source_excerpt.trim(), 72);
    format!("Thanks for flagging this (\"{snippet}\") - checking now and will follow up shortly.")
}

fn advance_iso_cursor(
    cursor: &mut Option<String>,
    tie_ids: &mut Vec<String>,
    item_ts: &str,
    tie_id: &str,
) {
    match cursor.as_deref() {
        Some(prev) if prev == item_ts => {
            if !tie_ids.iter().any(|t| t == tie_id) {
                tie_ids.push(tie_id.to_owned());
            }
        }
        Some(prev) if prev > item_ts => {}
        _ => {
            *cursor = Some(item_ts.to_owned());
            tie_ids.clear();
            tie_ids.push(tie_id.to_owned());
        }
    }
}

fn rfc3339(at_ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn iso_date_prefix(raw: &str) -> String {
    if raw.len() >= 10 {
        raw[..10].to_owned()
    } else {
        "unknown".to_owned()
    }
}

fn short_id(raw: &str) -> String {
    raw.chars().take(12).collect()
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in raw.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

/// Optional fallback snapshot for manual `force_include_recent = true` runs when no new delta arrived.
pub fn snapshot_recent_open_threads(
    host: &Host,
    settings: &ProactiveBotSettings,
) -> Vec<ProactiveBriefingItem> {
    let project_names: HashMap<String, String> = host
        .forge_state()
        .projects()
        .as_ref()
        .ok()
        .map(|p| {
            p.list(false)
                .into_iter()
                .map(|proj| (proj.id.as_str().to_owned(), proj.title.as_str().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let cards = host.store().cards();
    let mut items = Vec::new();
    for card in cards
        .into_iter()
        .filter(|c| c.archived_at.is_none())
        .take(12)
    {
        if card.kind == ThreadKind::Bot {
            continue;
        }
        let pid = card
            .project_id
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or("workspace");
        if settings.muted_projects.iter().any(|m| m == pid) || host.keeps_workspace_data(&card.id) {
            continue;
        }
        if let Some((item, _)) = classify_thread_card(&card, pid, &project_names) {
            items.push(item);
        }
    }
    items
}

fn next_slack_drain_latest(
    oldest_seen_in_window: Option<&str>,
    current_drain_latest: Option<&str>,
) -> Option<String> {
    match (oldest_seen_in_window, current_drain_latest) {
        (Some(seen), Some(cur)) if seen < cur => Some(seen.to_owned()),
        (Some(seen), None) => Some(seen.to_owned()),
        (_, cur) => cur.map(ToOwned::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_bounded_window_drain_converges_over_200_message_backlog_without_drops() {
        // Simulate 200 Slack messages (ts "1700000001.000000" .. "1700000200.000000") fetched
        // newest-first with page size 30 and MAX_SLACK_BACKLOG_PAGES = 5 (150 per sweep).
        let all_ts: Vec<String> = (1..=200)
            .map(|i| format!("{:010}.000000", 1_700_000_000 + i))
            .collect();
        let mut cursor: Option<String> = None;
        let mut drain_latest: Option<String> = None;
        let mut processed_all: Vec<String> = Vec::new();

        for _sweep in 0..20 {
            // Filter strictly (oldest < ts) and (latest > ts) matching Slack conversations.history.
            let mut window: Vec<String> = all_ts
                .iter()
                .filter(|ts| cursor.as_deref().is_none_or(|o| ts.as_str() > o))
                .filter(|ts| drain_latest.as_deref().is_none_or(|l| ts.as_str() < l))
                .cloned()
                .collect();
            if window.is_empty() {
                break;
            }
            // Newest-first pagination capped at MAX_SLACK_BACKLOG_PAGES * 30 = 150.
            window.reverse();
            let page_cap = MAX_SLACK_BACKLOG_PAGES * 30;
            let reached_boundary = window.len() <= page_cap;
            let collected: Vec<String> = window.into_iter().take(page_cap).collect();
            let oldest_seen = collected.last().cloned();
            if !reached_boundary {
                drain_latest =
                    next_slack_drain_latest(oldest_seen.as_deref(), drain_latest.as_deref());
                continue;
            }
            let mut asc = collected;
            asc.reverse();
            let hit_cap = asc.len() > MAX_MESSAGES_PER_CHANNEL;
            for ts in asc.into_iter().take(MAX_MESSAGES_PER_CHANNEL) {
                processed_all.push(ts.clone());
                cursor = Some(ts);
            }
            if !hit_cap {
                drain_latest = None;
            }
        }

        assert_eq!(processed_all, all_ts);
        assert_eq!(drain_latest, None);
    }

    #[test]
    fn passive_channel_classifier_detects_blockers_and_drops_noise() {
        let urgent =
            classify_passive_channel_text("We are blocked on PR #42 deploy — can you check?");
        assert_eq!(
            urgent.map(|(u, _, d)| (u, d)),
            Some((ProactiveUrgencyTier::Nudge, true))
        );
        let ko = classify_passive_channel_text("긴급 배포 확인 부탁드립니다");
        assert_eq!(
            ko.map(|(u, _, d)| (u, d)),
            Some((ProactiveUrgencyTier::Nudge, true))
        );
        let digest = classify_passive_channel_text(
            "Decision: we will merge the release branch tomorrow morning.",
        );
        assert_eq!(
            digest.map(|(u, _, d)| (u, d)),
            Some((ProactiveUrgencyTier::Digest, false))
        );
        assert!(classify_passive_channel_text("lol nice!").is_none());
    }

    #[test]
    fn iso_cursor_tracks_ties_without_dropping_same_timestamp_items() {
        let mut cursor = None;
        let mut ties = Vec::new();
        advance_iso_cursor(&mut cursor, &mut ties, "2026-12-12T08:00:00Z", "pr:10");
        advance_iso_cursor(&mut cursor, &mut ties, "2026-12-12T08:00:00Z", "pr:11");
        assert_eq!(cursor.as_deref(), Some("2026-12-12T08:00:00Z"));
        assert_eq!(ties, vec!["pr:10", "pr:11"]);
        advance_iso_cursor(&mut cursor, &mut ties, "2026-12-12T08:01:00Z", "pr:12");
        assert_eq!(cursor.as_deref(), Some("2026-12-12T08:01:00Z"));
        assert_eq!(ties, vec!["pr:12"]);
    }
    fn needs_card(kind: &str, summary: &str) -> ThreadCard {
        serde_json::from_value(serde_json::json!({
            "appliedSeq": 1,
            "botId": null,
            "cardSeq": 1,
            "children": { "running": 0, "total": 0 },
            "engine": {
                "providerInstanceId": "fake",
                "modelSelection": { "instanceId": "fake", "model": "example" },
                "runtimeMode": "auto",
                "cwd": "example"
            },
            "engineRef": null,
            "epoch": "example",
            "followUpMode": "steer",
            "id": "thr_1",
            "kind": "user",
            "needsYou": { "kind": kind, "summary": summary },
            "parent": null,
            "projectId": null,
            "status": "needs_you",
            "title": "Fix the build",
            "updatedAt": "2026-12-12T10:00:00Z",
            "latestAnswerExcerpt": "",
            "archivedAt": null
        }))
        .expect("card")
    }

    /// A question that asks nothing ("NEEDS INPUT: none" and its translations) never surfaces as
    /// Needs You; a real question, and any approval, still does.
    #[test]
    fn an_empty_needs_input_question_is_not_needs_you() {
        let names = HashMap::new();
        for nothing in ["NEEDS INPUT: none", "없음", "**NEEDS INPUT:** なし", "n/a"] {
            let found = classify_thread_card(&needs_card("question", nothing), "p", &names);
            assert!(
                !matches!(found, Some((_, StructuredThreadState::NeedsYou))),
                "{nothing}"
            );
        }
        for (kind, summary) in [
            ("question", "NEEDS INPUT: which branch should I deploy?"),
            ("approval", "none"),
            ("question", ""),
        ] {
            let found = classify_thread_card(&needs_card(kind, summary), "p", &names);
            assert!(
                matches!(found, Some((_, StructuredThreadState::NeedsYou))),
                "{kind} {summary:?}"
            );
        }
    }

    #[test]
    fn a_backlog_older_than_three_days_is_given_up() {
        const DAY: i64 = 24 * 60 * 60 * 1000;
        let now = 1_800_000_000_000;
        let ts = |days: i64| format!("{}.000000", (now - days * DAY) / 1000);
        let left = |cursor: i64, bottom: Option<i64>, top: Option<i64>| {
            let mut wm = SourceWatermark {
                cursor: Some(ts(cursor)),
                state_fingerprint: bottom.map(ts),
                etag: top.map(ts),
                ..Default::default()
            };
            give_up_old_backlog(&mut wm, ProactiveSourceKind::Slack, now);
            (wm.cursor.unwrap(), wm.state_fingerprint, wm.etag)
        };
        // No backlog, or a young one: a long weekend is still told.
        assert_eq!(left(9, None, None), (ts(9), None, None));
        assert_eq!(left(3, Some(2), Some(0)), (ts(3), Some(ts(2)), Some(ts(0))));
        // An old one that Slack never cut short: the computer was off, and the next checks read it all.
        assert_eq!(left(5, Some(2), None), (ts(5), Some(ts(2)), None));
        // The gap is older than a day: on from what was handled, or from a day back.
        assert_eq!(left(5, Some(2), Some(0)), (ts(0), None, None));
        assert_eq!(left(5, Some(3), Some(2)), (ts(1), None, None));
        // Part of the gap is from the last day: only that part is left.
        assert_eq!(left(5, Some(0), Some(0)), (ts(1), Some(ts(0)), Some(ts(0))));
    }
}

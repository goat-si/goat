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

// ---------------------------------------------------------------------------
// Source 2: GitHub Connector (Conditional REST ETag + Same-SHA Fingerprints)
// ---------------------------------------------------------------------------

async fn harvest_github(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    manual: bool,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let Ok(projects_svc) = host.forge_state().projects().as_ref() else {
        return;
    };
    let mut seen_repos: HashSet<(String, String)> = HashSet::new();
    let mut repo_targets = Vec::new();
    for proj in projects_svc.list(false) {
        if proj.deleted_at.is_some()
            || settings
                .muted_projects
                .iter()
                .any(|m| m == proj.id.as_str())
        {
            continue;
        }
        let Some(ref ident) = proj.repository_identity else {
            continue;
        };
        let Some((host_name, repo)) = parse_github_remote_host_and_repo(
            ident
                .web_url
                .as_ref()
                .map(|u| u.as_str())
                .unwrap_or(ident.locator.remote_url.as_str()),
        ) else {
            continue;
        };
        if settings
            .muted_repos
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&repo))
        {
            continue;
        }
        let key = (host_name.clone(), repo.clone());
        if seen_repos.insert(key) {
            repo_targets.push((
                host_name,
                repo,
                PathBuf::from(proj.workspace_root.as_str()),
                proj.title.as_str().to_owned(),
                proj.id.as_str().to_owned(),
            ));
            if repo_targets.len() >= MAX_REPOS_PER_SWEEP {
                break;
            }
        }
    }
    if repo_targets.is_empty() {
        return;
    }
    batch.sources_scanned.push("github".into());
    let forge = host.forge();
    let mut hosts = HostBreaker::default();
    // One login read per host and account for this sweep.
    let logins = ForgeCredentialSweep::new();

    for (forge_host, repo, workspace_root, project_name, project_id) in repo_targets {
        if !hosts.may_ask(store, &forge_host, manual, now_ms) {
            continue;
        }
        let source_id = format!("{forge_host}/{repo}");
        let wm = store
            .get_watermark("github_repo", &source_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| SourceWatermark {
                source_kind: "github_repo".into(),
                source_id: source_id.clone(),
                ..Default::default()
            });
        if !manual && wm.backoff_until_ms.is_some_and(|until| now_ms < until) {
            continue;
        }
        let first_run = wm.cursor.is_none();
        let day_ago = rfc3339(now_ms - FIRST_RUN_MS);

        let input = RepoActivityHarvestInput {
            cwd: Some(workspace_root.clone()),
            host: forge_host.clone(),
            repository: repo.clone(),
            watermark_iso: wm.cursor.clone().or_else(|| Some(day_ago.clone())),
            pr_watermark_iso: None,
            issue_watermark_iso: None,
            limit: Some(30),
            include_releases_and_runs: true,
        };
        let mut harvest = match forge.harvest_repo_activity_with(input, &logins).await {
            Ok(h) => {
                hosts.answered(&forge_host);
                h
            }
            // The whole host is out for a while: the other repositories on it are not tried.
            Err(error) if hosts.stops(&forge_host, &error, now_ms, batch) => continue,
            Err(_) => {
                let failures = wm.consecutive_failures.saturating_add(1);
                let backoff_ms = (5_000i64 << failures.min(6)).min(300_000);
                let failed_wm = SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + backoff_ms),
                    updated_at_ms: now_ms,
                    ..wm
                };
                batch.pending_watermarks.push(failed_wm);
                continue;
            }
        };

        let viewer = harvest.viewer_login.as_deref();
        let slug = sanitize_slug(&project_name);
        if first_run {
            let prs = harvest.pull_requests.len();
            harvest
                .pull_requests
                .drain(..prs.saturating_sub(MAX_FIRST_RUN_ITEMS_PER_REPO));
            let room = MAX_FIRST_RUN_ITEMS_PER_REPO - harvest.pull_requests.len();
            let issues = harvest.issues.len();
            harvest.issues.drain(..issues.saturating_sub(room));
        }
        // Releases and runs carry their own ids, so the ledger drops repeats; only age is checked.
        let since = (now_ms - FIRST_RUN_MS).min(if first_run {
            i64::MAX
        } else {
            wm.updated_at_ms
        });
        push_releases(&harvest.releases, &repo, &project_id, since, batch);
        push_failed_runs(&harvest.workflow_runs, &repo, &project_id, since, batch);

        let mut last_cursor_iso = wm.cursor.clone().or(Some(day_ago));
        let mut tie_ids: Vec<String> = wm.cursor_tie_ids.clone();
        let mut open_pr_targets: Vec<(u64, String, String, String)> = Vec::new();
        let mut pr_count = 0usize;

        for pr in &harvest.pull_requests {
            let pr_tie = format!("pr:{}", pr.number);
            if wm.cursor.as_deref() == Some(pr.updated_at.as_str())
                && wm.cursor_tie_ids.iter().any(|t| t == &pr_tie)
            {
                continue;
            }
            if pr_count >= MAX_PRS_PER_REPO {
                batch.incomplete_sources.push(format!("github:{repo}"));
                break;
            }
            pr_count += 1;

            let is_owner = viewer.is_some_and(|v| v.eq_ignore_ascii_case(&pr.author_login));
            let review_requested = viewer.is_some_and(|v| {
                pr.requested_reviewers
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(v))
            });
            let pr_state = match pr.state.as_str() {
                "merged" => StructuredPrState::Merged,
                "closed" => StructuredPrState::Closed,
                _ => StructuredPrState::Open,
            };
            if pr_state == StructuredPrState::Open
                && (is_owner || review_requested)
                && open_pr_targets.len() < MAX_OPEN_PRS_TO_WATCH
            {
                open_pr_targets.push((
                    pr.number,
                    pr.head_sha.clone(),
                    pr.title.clone(),
                    pr.html_url.clone(),
                ));
            }

            let (urgency, why) = if review_requested && pr_state == StructuredPrState::Open {
                (
                    ProactiveUrgencyTier::Nudge,
                    "Your review was requested on this pull request",
                )
            } else if pr_state == StructuredPrState::Merged {
                (
                    ProactiveUrgencyTier::Digest,
                    "Pull request merged since last check",
                )
            } else {
                (
                    ProactiveUrgencyTier::Digest,
                    "Pull request updated since last check",
                )
            };

            let state_hash =
                sha256_hex(format!("{}:{}:{}", pr.state, pr.head_sha, pr.updated_at).as_bytes());
            let updated_ms = parse_rfc3339_ms(&pr.updated_at).unwrap_or(now_ms);
            batch.items.push(ProactiveBriefingItem {
                cause_key: format!("gh_pr:{repo}#{}:{}", pr.number, &state_hash[..12]),
                source_kind: ProactiveSourceKind::Github,
                urgency,
                title: format!("PR #{}: {}", pr.number, truncate_chars(&pr.title, 88)),
                summary: format!(
                    "State: {}{} · by @{}",
                    pr.state,
                    if pr.draft { " (draft)" } else { "" },
                    pr.author_login
                ),
                source_label: format!("{repo} #{}", pr.number),
                mute_source_id: repo.clone(),
                updated_at_ms: updated_ms,
                thread_id: None,
                external_url: Some(pr.html_url.clone()),
                repo: Some(repo.clone()),
                project_id: Some(project_id.clone()),
                draft_id: None,
                why_surfaced: why.into(),
                watch: None,
            });

            batch
                .project_memory_updates
                .entry(slug.clone())
                .or_default()
                .push(StructuredProjectActivity::GithubPr {
                    repo: repo.clone(),
                    number: pr.number,
                    state: pr_state,
                    ci: StructuredCiState::Unknown,
                    review: StructuredReviewState::Pending,
                    updated_date: iso_date_prefix(&pr.updated_at),
                });

            advance_iso_cursor(&mut last_cursor_iso, &mut tie_ids, &pr.updated_at, &pr_tie);
        }

        let mut issue_count = 0usize;
        for issue in &harvest.issues {
            let issue_tie = format!("issue:{}", issue.number);
            if wm.cursor.as_deref() == Some(issue.updated_at.as_str())
                && wm.cursor_tie_ids.iter().any(|t| t == &issue_tie)
            {
                continue;
            }
            if issue_count >= MAX_ISSUES_PER_REPO {
                batch.incomplete_sources.push(format!("github:{repo}"));
                break;
            }
            issue_count += 1;

            let assigned_owner = viewer.is_some_and(|v| {
                issue
                    .assignee_logins
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(v))
            });
            let state_hash = sha256_hex(format!("{}:{}", issue.state, issue.updated_at).as_bytes());
            let updated_ms = parse_rfc3339_ms(&issue.updated_at).unwrap_or(now_ms);
            batch.items.push(ProactiveBriefingItem {
                cause_key: format!("gh_issue:{repo}#{}:{}", issue.number, &state_hash[..12]),
                source_kind: ProactiveSourceKind::Github,
                urgency: if assigned_owner && issue.state == "open" {
                    ProactiveUrgencyTier::Nudge
                } else {
                    ProactiveUrgencyTier::Digest
                },
                title: format!(
                    "Issue #{}: {}",
                    issue.number,
                    truncate_chars(&issue.title, 84)
                ),
                summary: format!(
                    "State: {}{} · by @{}",
                    issue.state,
                    if assigned_owner {
                        " · assigned to you"
                    } else {
                        ""
                    },
                    issue.author_login
                ),
                source_label: format!("{repo} #{}", issue.number),
                mute_source_id: repo.clone(),
                updated_at_ms: updated_ms,
                thread_id: None,
                external_url: Some(issue.html_url.clone()),
                repo: Some(repo.clone()),
                project_id: Some(project_id.clone()),
                draft_id: None,
                why_surfaced: if assigned_owner {
                    "Issue assigned to you updated".into()
                } else {
                    "Repository issue updated".into()
                },
                watch: None,
            });

            batch
                .project_memory_updates
                .entry(slug.clone())
                .or_default()
                .push(StructuredProjectActivity::GithubIssue {
                    repo: repo.clone(),
                    number: issue.number,
                    open: issue.state == "open",
                    assigned_owner,
                    updated_date: iso_date_prefix(&issue.updated_at),
                });

            advance_iso_cursor(
                &mut last_cursor_iso,
                &mut tie_ids,
                &issue.updated_at,
                &issue_tie,
            );
        }

        // Same-SHA CI check & review watch fingerprints (P1-4): catches late CI/review changes
        // even when head_sha did not change!
        let mut prev_fps: HashMap<u64, StoredOpenPrFingerprint> = wm
            .open_pr_fps_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        if !open_pr_targets.is_empty() {
            let watch_targets: Vec<(PathBuf, PullRequestRef)> = open_pr_targets
                .iter()
                .filter_map(|(num, _, _, _)| {
                    let n = u32::try_from(*num).ok().and_then(NonZeroU32::new)?;
                    Some((
                        workspace_root.clone(),
                        PullRequestRef {
                            host: forge_host.clone(),
                            repository: repo.clone(),
                            number: n,
                        },
                    ))
                })
                .collect();
            if let Ok(reads) = forge
                .pull_request_watch_sweep_fingerprints_with(&watch_targets, &logins)
                .await
            {
                for ((_, pr_ref), read) in watch_targets.iter().zip(reads) {
                    let WatchFingerprintRead::Found(fp) = read else {
                        continue;
                    };
                    let pr_num = u64::from(pr_ref.number.get());
                    let prev = prev_fps.get(&pr_num);
                    let status_changed = prev.is_some_and(|p| p.status_fp != fp.status);
                    let remarks_changed = prev.is_some_and(|p| p.remarks_fp != fp.remarks);
                    let meta = open_pr_targets.iter().find(|(n, _, _, _)| *n == pr_num);
                    if (status_changed || remarks_changed)
                        && let Some((_, head_sha, pr_title, pr_url)) = meta
                    {
                        let kind = if status_changed { "ci" } else { "review" };
                        let hash = if status_changed {
                            &fp.status
                        } else {
                            &fp.remarks
                        };
                        let short_hash = &hash[..hash.len().min(12)];
                        batch.items.push(ProactiveBriefingItem {
                            cause_key: format!("gh_pr_{kind}:{repo}#{pr_num}:{short_hash}"),
                            source_kind: ProactiveSourceKind::Github,
                            urgency: ProactiveUrgencyTier::Nudge,
                            title: format!(
                                "PR #{pr_num} {kind} update: {}",
                                truncate_chars(pr_title, 72)
                            ),
                            summary: if status_changed {
                                format!(
                                    "CI / merge status changed on commit {}",
                                    &head_sha[..head_sha.len().min(7)]
                                )
                            } else {
                                "New review or comment activity on your open PR".into()
                            },
                            source_label: format!("{repo} #{pr_num}"),
                            mute_source_id: repo.clone(),
                            updated_at_ms: now_ms,
                            thread_id: None,
                            external_url: Some(pr_url.clone()),
                            repo: Some(repo.clone()),
                            project_id: Some(project_id.clone()),
                            draft_id: None,
                            why_surfaced: format!(
                                "Detected same-SHA {kind} state change on open PR"
                            ),
                            watch: None,
                        });
                    }
                    let head_sha = meta.map(|(_, s, _, _)| s.clone()).unwrap_or_default();
                    prev_fps.insert(
                        pr_num,
                        StoredOpenPrFingerprint {
                            status_fp: fp.status,
                            remarks_fp: fp.remarks,
                            head_sha,
                        },
                    );
                }
            }
        }

        if harvest.prs_truncated || harvest.issues_truncated {
            batch.incomplete_sources.push(format!("github:{repo}"));
        }

        let updated_wm = SourceWatermark {
            source_kind: "github_repo".into(),
            source_id,
            epoch: None,
            cursor: last_cursor_iso,
            cursor_tie_ids: tie_ids,
            etag: None,
            state_fingerprint: wm.state_fingerprint,
            open_pr_fps_json: serde_json::to_string(&prev_fps).ok(),
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
        };
        batch.pending_watermarks.push(updated_wm);
    }
    hosts.finish(now_ms, batch);
}

/// Where a channel without a reading position starts: one day back, as every other source does.
fn first_cursor(source: ProactiveSourceKind, now_ms: i64) -> String {
    const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
    let from = now_ms - FIRST_RUN_MS;
    match source {
        ProactiveSourceKind::Discord => ((from - DISCORD_EPOCH_MS).max(0) << 22).to_string(),
        _ => format!("{}.000000", from / 1000),
    }
}

/// A backlog that still is not worked off after [MAX_BEHIND_MS], in checks the platform cut short, is more
/// than it lets through. One that is only deep, after days offline, is read to its end.
/// Reading goes on a day back, so that briefings tell news. What was handled already is not read again.
fn give_up_old_backlog(wm: &mut SourceWatermark, source: ProactiveSourceKind, now_ms: i64) {
    let (Some(bottom), Some(_)) = (&wm.state_fingerprint, &wm.etag) else {
        return;
    };
    let limit = format!("{}.000000", (now_ms - MAX_BEHIND_MS) / 1000);
    if wm.cursor.as_ref().is_none_or(|cursor| *cursor >= limit) {
        return;
    }
    let from = first_cursor(source, now_ms);
    wm.cursor_tie_ids.clear();
    if *bottom > from {
        wm.cursor = Some(from);
    } else {
        // The gap is all older than that.
        wm.cursor = wm.etag.take().max(Some(from));
        wm.state_fingerprint = None;
    }
}

/// The reading positions of the channels to read now, the one whose last turn is longest ago first. A
/// platform that allows few reads a minute may not get to all of them in one check, and neither a busy
/// channel nor one that fails may keep the others waiting.
fn due_channels(
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    source: ProactiveSourceKind,
    now_ms: i64,
) -> Vec<SourceWatermark> {
    let kind = match source {
        ProactiveSourceKind::Discord => "discord_channel",
        _ => "slack_channel",
    };
    let mut due: Vec<SourceWatermark> = settings
        .sources
        .channel_ids(source)
        .iter()
        .filter(|id| settings.reads_channel(source, id))
        .map(|id| {
            let mut wm = store
                .get_watermark(kind, id)
                .ok()
                .flatten()
                .unwrap_or_else(|| SourceWatermark {
                    source_kind: kind.into(),
                    source_id: id.clone(),
                    ..Default::default()
                });
            if wm.cursor.is_none() {
                wm.cursor = Some(first_cursor(source, now_ms));
                wm.state_fingerprint = None;
                wm.etag = None;
            }
            give_up_old_backlog(&mut wm, source, now_ms);
            wm
        })
        .filter(|wm| wm.backoff_until_ms.is_none_or(|until| now_ms >= until))
        .collect();
    due.sort_by_key(|wm| wm.updated_at_ms);
    due
}

// ---------------------------------------------------------------------------
// Source 3A: Slack Passive Context Sweep (oldest-first pagination, read-only)
// ---------------------------------------------------------------------------

/// A Slack channel being read.
struct SlackChannel {
    id: String,
    /// `slack:<id>`, as mutes name it.
    key: String,
    shown: String,
    connection: String,
    draftable: bool,
    /// What the person asked to look out for here.
    rules: Vec<ProactiveWatchRule>,
}

/// Turns one message into an item when it matters. False for one that says nothing: a bot's, or empty.
fn take_slack_message(
    batch: &mut HarvestBatch,
    channel: &SlackChannel,
    ts: &str,
    msg: &serde_json::Value,
    now_ms: i64,
) -> bool {
    // Skip bots/apps.
    if msg.get("botId").is_some() || msg.get("isBot").and_then(|v| v.as_bool()).unwrap_or(false) {
        return false;
    }
    let raw_text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let safe_text = neutralize_channel_text(raw_text);
    if safe_text.trim().is_empty() {
        return false;
    }
    let Some(found) = signal(&safe_text, &channel.rules) else {
        return true;
    };
    let author = msg
        .get("user")
        .or_else(|| msg.get("author"))
        .and_then(|v| v.as_str())
        .unwrap_or("teammate");
    let (channel_id, shown) = (&channel.id, &channel.shown);
    let state_hash = sha256_hex(format!("slack:{channel_id}:{ts}").as_bytes());
    let cause_key = format!("slack_msg:{channel_id}:{ts}:{}", &state_hash[..8]);
    let draft_id = (found.needs_draft && channel.draftable).then(|| {
        let id = format!("drf_{}", uuid::Uuid::new_v4().simple());
        let thread_ts = msg.get("threadTs").and_then(|v| v.as_str()).unwrap_or(ts);
        batch.drafts.push(ProactiveDraft {
            id: id.clone(),
            briefing_id: String::new(),
            platform: ProactiveDraftPlatform::Slack,
            connection_id: channel.connection.clone(),
            channel_id: channel_id.clone(),
            channel_name: shown.clone(),
            thread_ts: Some(thread_ts.to_owned()),
            reply_to_message_id: Some(ts.to_owned()),
            author_label: author.to_owned(),
            source_excerpt: truncate_chars(&safe_text, 220),
            draft_text: suggest_private_draft(&safe_text),
            status: ProactiveDraftStatus::Pending,
            external_message_id: None,
            error_message: None,
            created_at_ms: now_ms,
            spent_at_ms: None,
        });
        id
    });
    batch.items.push(ProactiveBriefingItem {
        cause_key,
        source_kind: ProactiveSourceKind::Slack,
        urgency: found.urgency,
        title: format!("Slack {shown}: message from {author}"),
        summary: truncate_chars(&safe_text, 200),
        source_label: format!("Slack {shown}"),
        mute_source_id: channel.key.clone(),
        updated_at_ms: now_ms,
        thread_id: None,
        external_url: None,
        repo: None,
        project_id: None,
        draft_id,
        why_surfaced: found.why,
        watch: found.watch,
    });
    true
}

/// How a walk over a channel's new messages ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Down to the reading position.
    Whole,
    /// [MAX_SLACK_BACKLOG_PAGES] read, and there are more.
    TooDeep,
    /// Slack let no more pages through.
    Missed(PageMiss),
}

/// Reads the listed Slack channels. A reading position has three parts:
/// - `cursor`: everything up to here was handled.
/// - `state_fingerprint`: while a backlog is worked off, the next walk starts below this message. Slack
///   answers newest first, so each walk narrows the gap down to `cursor` without skipping any.
/// - `etag`: everything from `state_fingerprint` up to this message was handled already, in walks Slack
///   cut short. Once the gap is closed, reading goes on from here.
async fn harvest_slack_passive(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let platforms = channels::platforms(host);
    let running = platforms.connections(host, ProactiveSourceKind::Slack);
    if running.is_empty() {
        return;
    }
    batch.sources_scanned.push("slack".into());
    // Connections that let nothing more through for now.
    let mut held_back: Vec<String> = Vec::new();

    for wm in due_channels(store, settings, ProactiveSourceKind::Slack, now_ms) {
        let id = wm.source_id.clone();
        let key = format!("slack:{id}");
        let sources = &settings.sources;
        let slack = ProactiveSourceKind::Slack;
        let connection = channels::reader(host, slack, sources, &id, &running).await;
        let Some(connection) = connection.filter(|c| !held_back.contains(c)) else {
            // Its turn comes first the next time, because its row is not touched.
            batch.incomplete_sources.push(key);
            continue;
        };
        let channel = SlackChannel {
            shown: label(sources, slack, &id),
            draftable: can_draft(host, slack, &connection),
            rules: rules_for(settings, &key, now_ms),
            id,
            key,
            connection,
        };

        let mut by_ts: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        let mut next_page: Option<String> = None;
        let mut walk = Walk::TooDeep;
        for _ in 0..MAX_SLACK_BACKLOG_PAGES {
            let mut params = serde_json::json!({ "channelId": channel.id, "limit": 30 });
            for (name, value) in [
                ("oldest", &wm.cursor),
                ("latest", &wm.state_fingerprint),
                ("cursor", &next_page),
            ] {
                if let Some(value) = value {
                    params[name] = serde_json::Value::from(value.as_str());
                }
            }
            let page = platforms
                .slack_page(host, &channel.connection, params)
                .await;
            let page = match page {
                Ok(page) => page,
                Err(miss) => {
                    walk = Walk::Missed(miss);
                    break;
                }
            };
            for msg in page["messages"].as_array().into_iter().flatten() {
                if let Some(ts) = msg["ts"].as_str() {
                    by_ts.insert(ts.to_owned(), msg.clone());
                }
            }
            next_page = page["nextCursor"].as_str().map(ToOwned::to_owned);
            if page["hasMore"] != true || next_page.is_none() {
                walk = Walk::Whole;
                break;
            }
        }
        if walk != Walk::Whole {
            batch.incomplete_sources.push(channel.key.clone());
        }
        if walk == Walk::Missed(PageMiss::Later) {
            held_back.push(channel.connection.clone());
        }

        let mark = SourceWatermark {
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
            ..wm.clone()
        };
        let drain_latest = || {
            next_slack_drain_latest(
                by_ts.keys().next().map(String::as_str),
                wm.state_fingerprint.as_deref(),
            )
        };
        let mark = match walk {
            Walk::Missed(miss) if by_ts.is_empty() => {
                let failures = wm.consecutive_failures.saturating_add(1);
                let (wait_ms, turn_ms) = match miss {
                    PageMiss::Refused => (REFUSED_WAIT_MS, now_ms),
                    // Its turn comes before that of the channels read in this check, and after that
                    // of those that were not asked.
                    PageMiss::Failed | PageMiss::Later => {
                        ((5_000i64 << failures.min(6)).min(300_000), now_ms - 1)
                    }
                };
                SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + wait_ms),
                    updated_at_ms: turn_ms,
                    ..wm
                }
            }
            // These messages are read again, oldest first, once the bottom is reached.
            Walk::TooDeep if wm.etag.is_none() => SourceWatermark {
                state_fingerprint: drain_latest(),
                ..mark
            },
            // Slack may let only one short page through a minute, so what was read counts right away
            // and is not asked for again.
            Walk::Missed(_) | Walk::TooDeep => {
                for (ts, msg) in &by_ts {
                    take_slack_message(batch, &channel, ts, msg, now_ms);
                }
                SourceWatermark {
                    etag: wm.etag.clone().max(by_ts.keys().next_back().cloned()),
                    state_fingerprint: drain_latest(),
                    ..mark
                }
            }
            Walk::Whole => {
                let mut processed = 0usize;
                let mut capped = false;
                let mut last_ts = wm.cursor.clone();
                let mut tie_ids = wm.cursor_tie_ids.clone();
                for (ts, msg) in &by_ts {
                    if wm.cursor.as_ref() == Some(ts) && wm.cursor_tie_ids.contains(ts) {
                        continue;
                    }
                    if processed >= MAX_MESSAGES_PER_CHANNEL {
                        capped = true;
                        batch.incomplete_sources.push(channel.key.clone());
                        break;
                    }
                    if take_slack_message(batch, &channel, ts, msg, now_ms) {
                        processed += 1;
                    }
                    advance_iso_cursor(&mut last_ts, &mut tie_ids, ts, ts);
                }
                if capped {
                    // The rest of this window is read in the next check.
                    SourceWatermark {
                        cursor: last_ts,
                        cursor_tie_ids: tie_ids,
                        ..mark
                    }
                } else {
                    if let Some(top) = &wm.etag {
                        advance_iso_cursor(&mut last_ts, &mut tie_ids, top, top);
                    }
                    SourceWatermark {
                        cursor: last_ts,
                        cursor_tie_ids: tie_ids,
                        state_fingerprint: None,
                        etag: None,
                        ..mark
                    }
                }
            }
        };
        batch.pending_watermarks.push(mark);
    }
}

// ---------------------------------------------------------------------------
// Source 3B: Discord Passive Context Sweep (REST v10, ascending snowflake)
// ---------------------------------------------------------------------------

async fn harvest_discord_passive(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let platforms = channels::platforms(host);
    let running = platforms.connections(host, ProactiveSourceKind::Discord);
    if running.is_empty() {
        return;
    }
    batch.sources_scanned.push("discord".into());

    for wm in due_channels(store, settings, ProactiveSourceKind::Discord, now_ms) {
        let channel_id = &wm.source_id.clone();
        let mute_key = format!("discord:{channel_id}");
        let shown = label(&settings.sources, ProactiveSourceKind::Discord, channel_id);
        let Some(connection_id) = channels::reader(
            host,
            ProactiveSourceKind::Discord,
            &settings.sources,
            channel_id,
            &running,
        )
        .await
        else {
            batch.incomplete_sources.push(mute_key);
            continue;
        };
        let draftable = can_draft(host, ProactiveSourceKind::Discord, &connection_id);
        let rules = rules_for(settings, &mute_key, now_ms);

        let messages = match platforms
            .discord_messages(
                host,
                &connection_id,
                channel_id,
                wm.cursor.as_deref(),
                MAX_MESSAGES_PER_CHANNEL as u8,
            )
            .await
        {
            Some(m) => m,
            None => {
                batch.incomplete_sources.push(mute_key);
                let failures = wm.consecutive_failures.saturating_add(1);
                let backoff_ms = (5_000i64 << failures.min(6)).min(300_000);
                batch.pending_watermarks.push(SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + backoff_ms),
                    updated_at_ms: now_ms,
                    ..wm
                });
                continue;
            }
        };

        let mut last_snowflake = wm.cursor.clone();
        for msg in messages.iter().take(MAX_MESSAGES_PER_CHANNEL) {
            if msg.author_is_bot {
                if last_snowflake
                    .as_deref()
                    .is_none_or(|prev| compare_snowflakes(&msg.id, prev).is_gt())
                {
                    last_snowflake = Some(msg.id.clone());
                }
                continue;
            }
            let safe_text = neutralize_channel_text(&msg.content);
            if safe_text.trim().is_empty() {
                last_snowflake = Some(msg.id.clone());
                continue;
            }

            if let Some(found) = signal(&safe_text, &rules) {
                let state_hash = sha256_hex(format!("discord:{channel_id}:{}", msg.id).as_bytes());
                let cause_key = format!("discord_msg:{channel_id}:{}:{}", msg.id, &state_hash[..8]);
                let draft_id = if found.needs_draft && draftable {
                    let id = format!("drf_{}", uuid::Uuid::new_v4().simple());
                    batch.drafts.push(ProactiveDraft {
                        id: id.clone(),
                        briefing_id: String::new(),
                        platform: ProactiveDraftPlatform::Discord,
                        connection_id: connection_id.clone(),
                        channel_id: channel_id.clone(),
                        channel_name: shown.clone(),
                        thread_ts: None,
                        reply_to_message_id: Some(msg.id.clone()),
                        author_label: msg.author_username.clone(),
                        source_excerpt: truncate_chars(&safe_text, 220),
                        draft_text: suggest_private_draft(&safe_text),
                        status: ProactiveDraftStatus::Pending,
                        external_message_id: None,
                        error_message: None,
                        created_at_ms: now_ms,
                        spent_at_ms: None,
                    });
                    Some(id)
                } else {
                    None
                };

                batch.items.push(ProactiveBriefingItem {
                    cause_key,
                    source_kind: ProactiveSourceKind::Discord,
                    urgency: found.urgency,
                    title: format!("Discord {shown}: message from {}", msg.author_username),
                    summary: truncate_chars(&safe_text, 200),
                    source_label: format!("Discord {shown}"),
                    mute_source_id: mute_key.clone(),
                    updated_at_ms: parse_rfc3339_ms(&msg.timestamp).unwrap_or(now_ms),
                    thread_id: None,
                    external_url: None,
                    repo: None,
                    project_id: None,
                    draft_id,
                    why_surfaced: found.why,
                    watch: found.watch,
                });
            }

            last_snowflake = Some(msg.id.clone());
        }

        if messages.len() >= MAX_MESSAGES_PER_CHANNEL {
            batch.incomplete_sources.push(mute_key);
        }

        batch.pending_watermarks.push(SourceWatermark {
            source_kind: "discord_channel".into(),
            source_id: channel_id.clone(),
            epoch: None,
            cursor: last_snowflake,
            cursor_tie_ids: Vec::new(),
            etag: None,
            state_fingerprint: None,
            open_pr_fps_json: None,
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
        });
    }
}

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

fn parse_github_remote_host_and_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim().trim_end_matches('/').trim_end_matches(".git");
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let host = parsed.host_str()?.to_owned();
        let segs: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
        if segs.len() >= 2 {
            return Some((host, format!("{}/{}", segs[0], segs[1])));
        }
        return None;
    }
    if let Some((left, path)) = trimmed.split_once(':') {
        let host = left.rsplit('@').next()?.trim();
        let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if !host.is_empty() && segs.len() >= 2 {
            return Some((host.to_owned(), format!("{}/{}", segs[0], segs[1])));
        }
    }
    None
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

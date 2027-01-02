//! `goat2 stats`: offline local activity stats (calendar heatmap, ISO-Monday weekly streaks,
//! peak-hour rhythm, Hamilton-rounded surface/model shares) with an epoch-invalidated warm cache
//! and WAL-safe per-turn `promptTokens` SQLite telemetry summary.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Datelike, Local, Offset, TimeZone, Timelike, Utc};
use goat2_contracts::{
    CardFile, LogEvent, OriginClientTransport, ThreadCard, ThreadKind, ThreadTokenUsageSnapshot,
};
use goat2_host_kit::durable_fs::write_file_atomic_private_create_dirs;
use goat2_thread_store::read_copied_log;
use goat2_usage::activity_stats::{
    ActivityRecord, ActivityStatsWarmCache, DEFAULT_HEATMAP_DAYS, LocalActivityStats, LocalDate,
    MAX_HEATMAP_DAYS, TurnPromptTokenRecord, TurnPromptTokenSummary, compute_local_activity_stats,
    summarize_turn_telemetry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::stats_telemetry::{
    TelemetryReadError, TurnTelemetryQuery, open_sqlite_readonly_wal_safe,
    read_turn_prompt_tokens_sqlite,
};
use crate::cli::CliOutcome;
use crate::cli::args::ParseError;

const USAGE: &str = "usage: goat2 stats [--days <n>] [--no-cache] [--telemetry-db <path>] [--session <id>] [--turns <n>]";
const CACHE_SUBDIR: &str = "cache";
const CACHE_FILE_NAME: &str = "activity-stats-cache.json";
const MAX_CACHE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CARD_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_TURNS_LIMIT: usize = 20;
const MAX_TURNS_LIMIT: usize = 10_000;
const CARDS_SCHEMA_VERSION: i64 = 1;

/// Parsed CLI options for `goat2 stats`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatsCli {
    pub days: u32,
    pub no_cache: bool,
    pub telemetry_db: Option<PathBuf>,
    pub session: Option<String>,
    pub turns_limit: usize,
}

impl Default for StatsCli {
    fn default() -> Self {
        Self {
            days: DEFAULT_HEATMAP_DAYS,
            no_cache: false,
            telemetry_db: None,
            session: None,
            turns_limit: DEFAULT_TURNS_LIMIT,
        }
    }
}

/// Parse arguments following `goat2 stats`.
pub fn parse(tail: &[String], json: bool) -> Result<StatsCli, ParseError> {
    let bad = |message: String| ParseError::new("invalid_arguments", message, json);
    let mut parsed = StatsCli::default();
    let mut idx = 0;

    while idx < tail.len() {
        let arg = tail[idx].as_str();
        if arg == "--no-cache" || arg == "--refresh" {
            parsed.no_cache = true;
            idx += 1;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, val)) => (flag, Some(val)),
            None => (arg, None),
        };
        match flag {
            "--days" => {
                let raw = take_value(tail, &mut idx, inline, flag, &bad)?;
                let days = raw
                    .parse::<u32>()
                    .ok()
                    .filter(|&n| (1..=MAX_HEATMAP_DAYS).contains(&n))
                    .ok_or_else(|| {
                        bad(format!(
                            "--days must be an integer between 1 and {MAX_HEATMAP_DAYS}"
                        ))
                    })?;
                parsed.days = days;
            }
            "--telemetry-db" => {
                let raw = take_value(tail, &mut idx, inline, flag, &bad)?;
                parsed.telemetry_db = Some(PathBuf::from(raw));
            }
            "--session" => {
                let raw = take_value(tail, &mut idx, inline, flag, &bad)?;
                parsed.session = Some(raw.to_owned());
            }
            "--turns" => {
                let raw = take_value(tail, &mut idx, inline, flag, &bad)?;
                let limit = raw
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n <= MAX_TURNS_LIMIT)
                    .ok_or_else(|| {
                        bad(format!(
                            "--turns must be an integer between 0 and {MAX_TURNS_LIMIT}"
                        ))
                    })?;
                parsed.turns_limit = limit;
            }
            _ => {
                let safe_flag = arg.split_once('=').map_or(arg, |(f, _)| f);
                return Err(bad(format!(
                    "unknown option for stats: {safe_flag}; {USAGE}"
                )));
            }
        }
        idx += 1;
    }

    Ok(parsed)
}

fn take_value<'a>(
    tail: &'a [String],
    idx: &mut usize,
    inline: Option<&'a str>,
    flag: &str,
    bad: &dyn Fn(String) -> ParseError,
) -> Result<&'a str, ParseError> {
    let raw = match inline {
        Some(val) => val,
        None => {
            *idx += 1;
            tail.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| bad(format!("{flag} requires a value; {USAGE}")))?
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(bad(format!("{flag} cannot be empty; {USAGE}")));
    }
    Ok(trimmed)
}

/// Execute `goat2 stats` on a blocking worker without needing a running host.
pub async fn execute(data_dir: &Path, cmd: &StatsCli) -> CliOutcome {
    let dir = data_dir.to_path_buf();
    let cmd = cmd.clone();
    match tokio::task::spawn_blocking(move || execute_in_tz(&dir, &cmd, Utc::now(), &Local)).await {
        Ok(outcome) => outcome,
        Err(err) => CliOutcome::error("stats_task_failed", err.to_string()),
    }
}

pub(crate) fn execute_in_tz<Tz: TimeZone>(
    data_dir: &Path,
    cmd: &StatsCli,
    now: DateTime<Utc>,
    tz: &Tz,
) -> CliOutcome {
    let local_now = now.with_timezone(tz);
    let Some(reference_date) = LocalDate::new(
        local_now.year(),
        local_now.month() as u8,
        local_now.day() as u8,
    ) else {
        return CliOutcome::error("invalid_clock", "local reference date is out of range");
    };

    let epoch = compute_local_epoch(data_dir);
    let tz_key = compute_tz_key(tz, now);
    let cache_path = data_dir.join(CACHE_SUBDIR).join(CACHE_FILE_NAME);
    let mut cache = if cmd.no_cache {
        ActivityStatsWarmCache::default()
    } else {
        load_warm_cache(&cache_path)
    };

    let (stats, cache_hit) = {
        let (stats_ref, hit) =
            cache.get_or_compute(&epoch, &tz_key, cmd.days, reference_date, || {
                let loaded = load_local_activity_records(data_dir, tz);
                let mut computed =
                    compute_local_activity_stats(&loaded.records, reference_date, cmd.days);
                computed.unreadable_logs = loaded.unreadable_logs;
                computed
            });
        (stats_ref.clone(), hit)
    };
    if !cache_hit {
        save_warm_cache(&cache_path, &cache);
    }

    let telemetry = match load_telemetry(data_dir, cmd) {
        Ok(section) => section,
        Err(outcome) => return outcome,
    };

    CliOutcome::Applied(json!({
        "epoch": epoch,
        "cacheHit": cache_hit,
        "stats": stats,
        "telemetry": telemetry,
    }))
}

fn compute_tz_key<Tz: TimeZone>(tz: &Tz, now: DateTime<Utc>) -> String {
    let year = now.with_timezone(tz).year();
    let now_off = now.with_timezone(tz).offset().fix().local_minus_utc();
    let jan_off = Utc
        .with_ymd_and_hms(year, 1, 1, 12, 0, 0)
        .single()
        .map_or(now_off, |dt| {
            dt.with_timezone(tz).offset().fix().local_minus_utc()
        });
    let jul_off = Utc
        .with_ymd_and_hms(year, 7, 1, 12, 0, 0)
        .single()
        .map_or(now_off, |dt| {
            dt.with_timezone(tz).offset().fix().local_minus_utc()
        });
    let env_tz = std::env::var("TZ").unwrap_or_default();
    format!("{env_tz}|now={now_off}|jan={jan_off}|jul={jul_off}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TelemetrySection {
    available: bool,
    truncated: bool,
    error: Option<String>,
    summary: TurnPromptTokenSummary,
    turns: Vec<TurnPromptTokenRecord>,
}

fn load_telemetry(data_dir: &Path, cmd: &StatsCli) -> Result<Value, CliOutcome> {
    let query = TurnTelemetryQuery {
        session_id: cmd.session.clone(),
        limit: None,
        max_rows: None,
    };

    let section = match &cmd.telemetry_db {
        Some(explicit_path) => match read_turn_prompt_tokens_sqlite(explicit_path, &query) {
            Ok(read) => build_telemetry_section(read.turns, read.truncated, cmd.turns_limit),
            Err(TelemetryReadError::Missing) => {
                return Err(CliOutcome::error(
                    "telemetry_db_missing",
                    "the requested telemetry SQLite database does not exist",
                ));
            }
            Err(err) => {
                return Err(CliOutcome::error("telemetry_read_failed", err.to_string()));
            }
        },
        None => {
            let default_ledger = data_dir.join("usage-ledger-cursor.sqlite3");
            match read_turn_prompt_tokens_sqlite(&default_ledger, &query) {
                Ok(read) => build_telemetry_section(read.turns, read.truncated, cmd.turns_limit),
                Err(TelemetryReadError::Missing) => TelemetrySection {
                    available: false,
                    truncated: false,
                    error: None,
                    summary: summarize_turn_telemetry(&[]),
                    turns: Vec::new(),
                },
                Err(err) => TelemetrySection {
                    available: false,
                    truncated: false,
                    error: Some(err.to_string()),
                    summary: summarize_turn_telemetry(&[]),
                    turns: Vec::new(),
                },
            }
        }
    };

    let mut value = json!({
        "available": section.available,
        "truncated": section.truncated,
        "summary": section.summary,
        "turns": section.turns,
    });
    if let Some(error) = section.error {
        value["error"] = json!(error);
    }
    Ok(value)
}

fn build_telemetry_section(
    all_turns: Vec<TurnPromptTokenRecord>,
    truncated: bool,
    turns_limit: usize,
) -> TelemetrySection {
    let summary = summarize_turn_telemetry(&all_turns);
    let recent = if turns_limit == 0 {
        Vec::new()
    } else if all_turns.len() > turns_limit {
        all_turns[all_turns.len() - turns_limit..].to_vec()
    } else {
        all_turns
    };
    TelemetrySection {
        available: true,
        truncated,
        error: None,
        summary,
        turns: recent,
    }
}

/// Derive a deterministic content/metadata epoch fingerprint over local thread history.
pub(crate) fn compute_local_epoch(data_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2.activity-stats-epoch.v2\0");

    let cards_db = data_dir.join("cards.sqlite");
    hash_file_meta(&mut hasher, "cards.sqlite", &cards_db, false);
    // Ignore empty 0-byte -wal sidecars created by read-only SQLite opens after clean host stops.
    hash_file_meta(
        &mut hasher,
        "cards.sqlite-wal",
        &data_dir.join("cards.sqlite-wal"),
        true,
    );

    if let Ok(conn) = open_sqlite_readonly_wal_safe(&cards_db)
        && conn.execute_batch("BEGIN").is_ok()
    {
        if let Ok((count, max_seq, max_updated)) = conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(card_seq), 0), COALESCE(MAX(updated_at), '') FROM cards",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        ) {
            hasher.update(b"cards_summary:");
            hasher.update(count.to_le_bytes());
            hasher.update(max_seq.to_le_bytes());
            hasher.update(max_updated.as_bytes());
            hasher.update(b"\0");
        }
        if let Ok(complete) =
            conn.query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
                r.get::<_, String>(0)
            })
        {
            hasher.update(b"meta_complete:");
            hasher.update(complete.as_bytes());
            hasher.update(b"\0");
        }
        let _ = conn.execute_batch("ROLLBACK");
    }

    let threads_dir = data_dir.join("threads");
    if let Ok(entries) = std::fs::read_dir(&threads_dir) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let is_dir = entry.file_type().ok()?.is_dir();
                is_dir.then(|| entry.file_name().to_string_lossy().into_owned())
            })
            .collect();
        names.sort();
        for name in names {
            let folder = threads_dir.join(&name);
            hasher.update(b"thr:");
            hasher.update(name.as_bytes());
            hasher.update(b"\0");
            hash_file_meta(&mut hasher, "card.json", &folder.join("card.json"), false);
            hash_file_meta(&mut hasher, "goat.jsonl", &folder.join("goat.jsonl"), false);
            hash_sealed_segments(&mut hasher, &folder);
        }
    }

    format!("{:x}", hasher.finalize())
}

fn hash_file_meta(hasher: &mut Sha256, label: &str, path: &Path, ignore_empty: bool) {
    hasher.update(label.as_bytes());
    hasher.update(b"=");
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() && !(ignore_empty && meta.len() == 0) => {
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
            {
                hasher.update(dur.as_secs().to_le_bytes());
                hasher.update(dur.subsec_nanos().to_le_bytes());
            }
        }
        _ => hasher.update(b"absent"),
    }
    hasher.update(b"\0");
}

fn hash_sealed_segments(hasher: &mut Sha256, folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut segments: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name.starts_with("goat.") && name.ends_with(".jsonl.zst")).then_some(name)
        })
        .collect();
    segments.sort();
    for seg in segments {
        hash_file_meta(hasher, &seg, &folder.join(&seg), false);
    }
}

struct LoadedLocalActivity {
    records: Vec<ActivityRecord>,
    unreadable_logs: u64,
}

fn load_local_activity_records<Tz: TimeZone>(data_dir: &Path, tz: &Tz) -> LoadedLocalActivity {
    let cards = load_local_thread_cards(data_dir);
    let threads_dir = data_dir.join("threads");
    let mut records = Vec::new();
    let mut unreadable_logs = 0u64;

    for (id, card) in cards {
        let thread_dir = threads_dir.join(&id);
        match load_thread_log_records(&card, &thread_dir, tz) {
            ThreadLogLoad::Records(log_records) if !log_records.is_empty() => {
                records.extend(log_records);
            }
            ThreadLogLoad::Records(_) | ThreadLogLoad::Missing => {
                records.extend(card_fallback_records(&card, tz));
            }
            ThreadLogLoad::Unreadable => {
                unreadable_logs = unreadable_logs.saturating_add(1);
                records.extend(card_fallback_records(&card, tz));
            }
        }
    }
    LoadedLocalActivity {
        records,
        unreadable_logs,
    }
}

enum ThreadLogLoad {
    Missing,
    Unreadable,
    Records(Vec<ActivityRecord>),
}

fn load_thread_log_records<Tz: TimeZone>(
    card: &ThreadCard,
    thread_dir: &Path,
    tz: &Tz,
) -> ThreadLogLoad {
    let log_path = thread_dir.join("goat.jsonl");
    match std::fs::symlink_metadata(&log_path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return ThreadLogLoad::Unreadable,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return ThreadLogLoad::Missing,
        Err(_) => return ThreadLogLoad::Unreadable,
    }

    // Refuse symlinked sealed segments before passing the folder to `read_copied_log`.
    if let Ok(entries) = std::fs::read_dir(thread_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("goat.")
                && name_str.ends_with(".jsonl.zst")
                && std::fs::symlink_metadata(entry.path())
                    .is_ok_and(|meta| !meta.file_type().is_file())
            {
                return ThreadLogLoad::Unreadable;
            }
        }
    }

    let Ok(lines) = read_copied_log(thread_dir) else {
        return ThreadLogLoad::Unreadable;
    };

    let surface = classify_surface(card).to_owned();
    let default_model = card_model(card);
    let thread_id = card.id.as_str().to_owned();

    let mut current_model = default_model;
    let mut finished_runs: Vec<(String, String, u64)> = Vec::new();
    let mut finished_run_ids: HashSet<String> = HashSet::new();
    let mut started_runs: Vec<(String, String, String)> = Vec::new();
    let mut inputs: Vec<(String, String)> = Vec::new();

    for line in &lines {
        match &line.event {
            LogEvent::ThreadCreated(created) => {
                let model = created.engine.model_selection.model.trim();
                if !model.is_empty() {
                    current_model = model.to_owned();
                }
            }
            LogEvent::ThreadChanged(changed) => {
                if let Some(sel) = changed.model_selection.as_ref() {
                    let model = sel.model.trim();
                    if !model.is_empty() {
                        current_model = model.to_owned();
                    }
                }
            }
            LogEvent::ProviderSwitched(switched) => {
                let model = switched.model_selection.model.trim();
                if !model.is_empty() {
                    current_model = model.to_owned();
                }
            }
            LogEvent::RunFinished(finished) => {
                finished_run_ids.insert(finished.run_id.as_str().to_owned());
                let tokens = finished
                    .token_usage
                    .as_deref()
                    .and_then(per_run_token_count)
                    .unwrap_or(0);
                finished_runs.push((line.at.clone(), current_model.clone(), tokens));
            }
            LogEvent::RunStarted(started) => {
                started_runs.push((
                    started.run_id.as_str().to_owned(),
                    line.at.clone(),
                    current_model.clone(),
                ));
            }
            LogEvent::InputAccepted(input) => {
                let input_model = input
                    .model_override
                    .as_ref()
                    .map(|ov| ov.selection.model.trim())
                    .filter(|m| !m.is_empty())
                    .map_or_else(|| current_model.clone(), str::to_owned);
                inputs.push((line.at.clone(), input_model));
            }
            _ => {}
        }
    }

    // If no run reported per-run token deltas, attribute the card snapshot once to the last run
    // instead of summing cumulative context snapshots across every run.
    let had_per_run_tokens = finished_runs.iter().any(|(_, _, tok)| *tok > 0);
    if !had_per_run_tokens
        && let Some(last_run) = finished_runs.last_mut()
        && let Some(snapshot) = card.context_usage.as_deref()
    {
        last_run.2 = snapshot
            .total_processed_tokens
            .unwrap_or(snapshot.used_tokens);
    }

    let mut out = Vec::new();
    for (at, model, tokens) in finished_runs {
        if let Some(rec) = build_activity_record(&thread_id, &at, &surface, model, tokens, tz) {
            out.push(rec);
        }
    }
    for (run_id, at, model) in started_runs {
        if !run_id.is_empty() && finished_run_ids.contains(&run_id) {
            continue;
        }
        if let Some(rec) = build_activity_record(&thread_id, &at, &surface, model, 0, tz) {
            out.push(rec);
        }
    }
    if out.is_empty() {
        for (at, model) in inputs {
            if let Some(rec) = build_activity_record(&thread_id, &at, &surface, model, 0, tz) {
                out.push(rec);
            }
        }
    }
    ThreadLogLoad::Records(out)
}

/// Extract per-run token count without double-counting cumulative context window `used_tokens`.
fn per_run_token_count(usage: &ThreadTokenUsageSnapshot) -> Option<u64> {
    if let Some(last_used) = usage.last_used_tokens {
        return Some(last_used);
    }
    let last_sum = usage
        .last_input_tokens
        .unwrap_or(0)
        .saturating_add(usage.last_cached_input_tokens.unwrap_or(0))
        .saturating_add(usage.last_output_tokens.unwrap_or(0))
        .saturating_add(usage.last_reasoning_output_tokens.unwrap_or(0));
    (last_sum > 0).then_some(last_sum)
}

fn load_local_thread_cards(data_dir: &Path) -> BTreeMap<String, ThreadCard> {
    let mut cards: BTreeMap<String, ThreadCard> = BTreeMap::new();
    let mut fallback_ids: Vec<String> = Vec::new();
    let mut index_trusted = false;

    let cards_db = data_dir.join("cards.sqlite");
    if let Ok(conn) = open_sqlite_readonly_wal_safe(&cards_db)
        && conn.execute_batch("BEGIN").is_ok()
    {
        let version = conn
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .ok();
        let complete = conn
            .query_row("SELECT value FROM meta WHERE key = 'complete'", [], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        if version == Some(CARDS_SCHEMA_VERSION)
            && complete.as_deref() == Some("1")
            && let Ok(mut stmt) =
                conn.prepare("SELECT id, dirty, creating, active_run, doc FROM cards")
            && let Ok(mut rows) = stmt.query([])
        {
            index_trusted = true;
            while let Ok(Some(row)) = rows.next() {
                let Ok(id) = row.get::<_, String>(0) else {
                    continue;
                };
                let dirty = row.get::<_, i64>(1).unwrap_or(1) != 0;
                let creating = row.get::<_, i64>(2).unwrap_or(0) != 0;
                let active_run = row.get::<_, i64>(3).unwrap_or(0) != 0;
                let doc = row.get::<_, Option<String>>(4).ok().flatten();
                if !dirty
                    && !creating
                    && !active_run
                    && let Some(raw_doc) = doc.as_deref()
                    && let Ok(card_file) = serde_json::from_str::<CardFile>(raw_doc)
                {
                    cards.insert(id, card_file.card);
                } else if !creating {
                    fallback_ids.push(id);
                }
            }
        }
        let _ = conn.execute_batch("ROLLBACK");
    }

    let threads_dir = data_dir.join("threads");
    if index_trusted {
        for id in fallback_ids {
            if let Some(card) = read_card_json(&threads_dir.join(&id).join("card.json")) {
                cards.insert(id, card);
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(&threads_dir) {
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            if index_trusted && cards.contains_key(&id) {
                continue;
            }
            if let Some(card) = read_card_json(&entry.path().join("card.json")) {
                cards.insert(id, card);
            }
        }
    }

    cards
}

fn read_card_json(path: &Path) -> Option<ThreadCard> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_CARD_FILE_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_CARD_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_CARD_FILE_BYTES {
        return None;
    }
    if let Ok(card_file) = serde_json::from_str::<CardFile>(&text) {
        return Some(card_file.card);
    }
    serde_json::from_str::<ThreadCard>(&text).ok()
}

fn card_model(card: &ThreadCard) -> String {
    let raw = card.engine.model_selection.model.trim();
    if raw.is_empty() {
        card.engine.provider_instance_id.as_str().to_owned()
    } else {
        raw.to_owned()
    }
}

fn card_fallback_records<Tz: TimeZone>(card: &ThreadCard, tz: &Tz) -> Vec<ActivityRecord> {
    let primary_ts = card
        .last_activity_at
        .as_deref()
        .or(card.latest_run_completed_at.as_deref())
        .or_else(|| card.latest_user_message_at.as_ref().map(|dt| dt.0.as_str()))
        .or_else(|| card.created_at.as_ref().map(|dt| dt.0.as_str()))
        .unwrap_or(card.updated_at.as_str());
    let surface = classify_surface(card).to_owned();
    let model = card_model(card);
    let tokens = card
        .context_usage
        .as_ref()
        .map(|u| u.total_processed_tokens.unwrap_or(u.used_tokens))
        .unwrap_or(0);

    let mut out = Vec::new();
    if let Some(rec) = build_activity_record(
        card.id.as_str(),
        primary_ts,
        &surface,
        model.clone(),
        tokens,
        tz,
    ) {
        if let Some(created_at) = card.created_at.as_ref().map(|dt| dt.0.as_str())
            && created_at != primary_ts
            && let Some(created_rec) =
                build_activity_record(card.id.as_str(), created_at, &surface, model, 0, tz)
            && created_rec.local_date != rec.local_date
        {
            out.push(created_rec);
        }
        out.push(rec);
    }
    out
}

fn build_activity_record<Tz: TimeZone>(
    thread_id: &str,
    ts_str: &str,
    surface: &str,
    model: String,
    tokens: u64,
    tz: &Tz,
) -> Option<ActivityRecord> {
    let utc = DateTime::parse_from_rfc3339(ts_str)
        .ok()?
        .with_timezone(&Utc);
    let local = utc.with_timezone(tz);
    let local_date = LocalDate::new(local.year(), local.month() as u8, local.day() as u8)?;
    Some(ActivityRecord {
        thread_id: thread_id.to_owned(),
        local_date,
        local_hour: local.hour() as u8,
        surface: surface.to_owned(),
        model,
        tokens,
    })
}

fn classify_surface(card: &ThreadCard) -> &'static str {
    if card.kind == ThreadKind::Bot || card.bot_id.is_some() {
        return "bot";
    }
    if card.kind == ThreadKind::Worker {
        return "worker";
    }
    if let Some(origin) = &card.origin_client {
        return match origin.transport {
            OriginClientTransport::Cli => "cli",
            OriginClientTransport::Mcp => "mcp",
            _ => "external",
        };
    }
    if card.bot_api_origin.is_some() {
        return "api";
    }
    if card.launched_by.is_some() {
        return "launched";
    }
    "user"
}

fn load_warm_cache(path: &Path) -> ActivityStatsWarmCache {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return ActivityStatsWarmCache::default();
    };
    if !meta.file_type().is_file() || meta.len() > MAX_CACHE_BYTES {
        return ActivityStatsWarmCache::default();
    }
    let mut text = String::new();
    let Ok(file) = std::fs::File::open(path) else {
        return ActivityStatsWarmCache::default();
    };
    if file
        .take(MAX_CACHE_BYTES + 1)
        .read_to_string(&mut text)
        .is_err()
    {
        return ActivityStatsWarmCache::default();
    }
    if text.len() as u64 > MAX_CACHE_BYTES {
        return ActivityStatsWarmCache::default();
    }
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_warm_cache(path: &Path, cache: &ActivityStatsWarmCache) {
    let Some(data_dir) = path.parent().and_then(Path::parent) else {
        return;
    };
    if !data_dir.is_dir() {
        return;
    }
    if std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file()) {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(cache) else {
        return;
    };
    let _ = write_file_atomic_private_create_dirs(path, &bytes);
}

/// Render human-readable terminal summary for `goat2 stats`.
pub(crate) fn render_human(value: &Value) -> Option<String> {
    let stats_val = value.get("stats")?;
    let stats: LocalActivityStats = serde_json::from_value(stats_val.clone()).ok()?;
    let cache_hit = value
        .get("cacheHit")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cache_label = if cache_hit { "hit" } else { "miss" };

    let mut lines = vec![
        format!(
            "Local Activity Stats (as of {}, heatmap: last {} days, cache: {cache_label})",
            stats.reference_date, stats.heatmap.total_days
        ),
        format!(
            "Totals (all-time): {} threads | {} events | {} tokens",
            stats.total_threads, stats.total_events, stats.total_tokens
        ),
        format!(
            "Streaks (ISO Mon): current {}w (longest {}w, active {}w, week {}) | daily {}d (longest {}d)",
            stats.streaks.current_weeks,
            stats.streaks.longest_weeks,
            stats.streaks.active_weeks,
            stats.streaks.current_iso_week,
            stats.streaks.current_days,
            stats.streaks.longest_days,
        ),
    ];

    let peak = match stats.rhythm.peak_hour {
        Some(hour) => format!("{hour:02}:00 ({} events)", stats.rhythm.peak_hour_count),
        None => "none".to_owned(),
    };
    let periods: Vec<String> = stats
        .rhythm
        .period_shares
        .iter()
        .map(|s| format!("{} {}%", s.label, s.percent))
        .collect();
    if periods.is_empty() {
        lines.push(format!("Rhythm (all-time): peak hour {peak}"));
    } else {
        lines.push(format!(
            "Rhythm (all-time): peak hour {peak} | {}",
            periods.join(", ")
        ));
    }

    lines.push(format!(
        "Heatmap ({}..{}, {}/{} active days, max {}/day):",
        stats.heatmap.start_date,
        stats.heatmap.end_date,
        stats.heatmap.active_days,
        stats.heatmap.total_days,
        stats.heatmap.max_daily_count,
    ));
    for row in render_heatmap_rows(&stats.heatmap.days) {
        lines.push(format!("  {row}"));
    }

    if !stats.surface_shares.is_empty() {
        lines.push("Surface shares (all-time, 100%):".to_owned());
        for s in &stats.surface_shares {
            lines.push(format!("  {:12} {:>3}% ({})", s.label, s.percent, s.count));
        }
    }

    if !stats.model_shares.is_empty() {
        lines.push("Model shares (all-time, 100%):".to_owned());
        for s in &stats.model_shares {
            lines.push(format!("  {:28} {:>3}% ({})", s.label, s.percent, s.count));
        }
    }

    if stats.unreadable_logs > 0 {
        lines.push(format!(
            "Note: {} thread log(s) could not be read; fell back to card metadata.",
            stats.unreadable_logs
        ));
    }

    if let Some(telem) = value.get("telemetry") {
        if telem.get("available").and_then(Value::as_bool) == Some(true)
            && let Some(summary) = telem.get("summary")
        {
            let turns = summary.get("turns").and_then(Value::as_u64).unwrap_or(0);
            if turns > 0 {
                let total_pt = summary
                    .get("totalPromptTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let avg_pt = summary
                    .get("avgPromptTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let max_pt = summary
                    .get("maxPromptTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let latest_pt = summary
                    .get("latestPromptTokens")
                    .and_then(Value::as_u64)
                    .map_or_else(|| "-".to_owned(), |v| v.to_string());
                let trunc = if telem.get("truncated").and_then(Value::as_bool) == Some(true) {
                    " [newest window]"
                } else {
                    ""
                };
                lines.push(format!(
                    "Per-turn promptTokens{trunc}: {turns} turns | total {total_pt} | avg {avg_pt} | max {max_pt} | latest {latest_pt}"
                ));
            }
        } else if let Some(err) = telem.get("error").and_then(Value::as_str) {
            lines.push(format!("Per-turn promptTokens: unavailable ({err})"));
        }
    }

    Some(lines.join("\n"))
}

fn render_heatmap_rows(days: &[goat2_usage::activity_stats::HeatmapDay]) -> Vec<String> {
    const GLYPHS: [char; 5] = ['.', '░', '▒', '▓', '█'];
    if days.is_empty() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for chunk in days.chunks(28) {
        let mut line = String::with_capacity(chunk.len());
        for day in chunk {
            let idx = usize::from(day.level.min(4));
            line.push(GLYPHS[idx]);
        }
        rows.push(line);
    }
    rows
}

#[cfg(test)]
#[path = "stats_cmd_tests.rs"]
mod tests;

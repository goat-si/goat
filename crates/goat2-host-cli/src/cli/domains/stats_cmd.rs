//! `goat2 stats`: offline local activity stats (calendar heatmap, ISO-Monday weekly streaks,
//! peak-hour rhythm, Hamilton-rounded surface/model shares) with an epoch-invalidated warm cache
//! and WAL-safe per-turn `promptTokens` SQLite telemetry summary.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike, Utc};
use goat2_contracts::{CardFile, ThreadCard, ThreadKind};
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
    let cache_path = data_dir.join(CACHE_FILE_NAME);
    let mut cache = if cmd.no_cache {
        ActivityStatsWarmCache::default()
    } else {
        load_warm_cache(&cache_path)
    };

    let (stats, cache_hit) = if let Some(cached) = cache.get(&epoch, cmd.days, reference_date) {
        (cached.clone(), true)
    } else {
        let records = load_local_activity_records(data_dir, tz);
        let computed = compute_local_activity_stats(&records, reference_date, cmd.days);
        cache.put(epoch.clone(), cmd.days, reference_date, computed.clone());
        save_warm_cache(&cache_path, &cache);
        (computed, false)
    };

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct TelemetrySection {
    available: bool,
    summary: TurnPromptTokenSummary,
    turns: Vec<TurnPromptTokenRecord>,
}

fn load_telemetry(data_dir: &Path, cmd: &StatsCli) -> Result<Value, CliOutcome> {
    let query = TurnTelemetryQuery {
        session_id: cmd.session.clone(),
        limit: None,
    };

    let result = match &cmd.telemetry_db {
        Some(explicit_path) => match read_turn_prompt_tokens_sqlite(explicit_path, &query) {
            Ok(turns) => Ok(turns),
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
                Ok(turns) => Ok(turns),
                Err(TelemetryReadError::Missing) => Err(()),
                Err(_) => Err(()),
            }
        }
    };

    let section = match result {
        Ok(all_turns) => {
            let summary = summarize_turn_telemetry(&all_turns);
            let recent = if cmd.turns_limit == 0 {
                Vec::new()
            } else if all_turns.len() > cmd.turns_limit {
                all_turns[all_turns.len() - cmd.turns_limit..].to_vec()
            } else {
                all_turns
            };
            TelemetrySection {
                available: true,
                summary,
                turns: recent,
            }
        }
        Err(()) => TelemetrySection {
            available: false,
            summary: summarize_turn_telemetry(&[]),
            turns: Vec::new(),
        },
    };

    Ok(json!({
        "available": section.available,
        "summary": section.summary,
        "turns": section.turns,
    }))
}

/// Derive a deterministic content/metadata epoch fingerprint over local thread history and ledger.
pub(crate) fn compute_local_epoch(data_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2.activity-stats-epoch.v1\0");

    for file_name in [
        "cards.sqlite",
        "cards.sqlite-wal",
        "usage-ledger-cursor.sqlite3",
        "usage-ledger-cursor.sqlite3-wal",
    ] {
        hash_file_meta(&mut hasher, file_name, &data_dir.join(file_name));
    }

    let cards_db = data_dir.join("cards.sqlite");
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
            hash_file_meta(&mut hasher, "card.json", &folder.join("card.json"));
        }
    }

    format!("{:x}", hasher.finalize())
}

fn hash_file_meta(hasher: &mut Sha256, label: &str, path: &Path) {
    hasher.update(label.as_bytes());
    hasher.update(b"=");
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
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

fn load_local_activity_records<Tz: TimeZone>(data_dir: &Path, tz: &Tz) -> Vec<ActivityRecord> {
    let cards = load_local_thread_cards(data_dir);
    let mut records = Vec::with_capacity(cards.len());
    for card in cards.into_values() {
        if let Some(record) = card_to_activity_record(&card, tz) {
            records.push(record);
        }
    }
    records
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

fn card_to_activity_record<Tz: TimeZone>(card: &ThreadCard, tz: &Tz) -> Option<ActivityRecord> {
    let ts_str = card
        .last_activity_at
        .as_deref()
        .or(card.latest_run_completed_at.as_deref())
        .or_else(|| card.latest_user_message_at.as_ref().map(|dt| dt.0.as_str()))
        .or_else(|| card.created_at.as_ref().map(|dt| dt.0.as_str()))
        .unwrap_or(card.updated_at.as_str());
    let utc = DateTime::parse_from_rfc3339(ts_str)
        .ok()?
        .with_timezone(&Utc);
    let local = utc.with_timezone(tz);
    let local_date = LocalDate::new(local.year(), local.month() as u8, local.day() as u8)?;
    let local_hour = local.hour() as u8;

    let surface = classify_surface(card).to_owned();
    let model = {
        let raw = card.engine.model_selection.model.trim();
        if raw.is_empty() {
            card.engine.provider_instance_id.as_str().to_owned()
        } else {
            raw.to_owned()
        }
    };
    let tokens = card
        .context_usage
        .as_ref()
        .map(|u| u.total_processed_tokens.unwrap_or(u.used_tokens))
        .unwrap_or(0);

    Some(ActivityRecord {
        thread_id: card.id.as_str().to_owned(),
        local_date,
        local_hour,
        surface,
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
    if card.origin_client.is_some() {
        return "cli";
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
    let Some(parent) = path.parent() else {
        return;
    };
    if !parent.is_dir() {
        return;
    }
    if std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file()) {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(cache) else {
        return;
    };
    let tmp = parent.join(format!(
        ".{CACHE_FILE_NAME}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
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
            "Local Activity Stats ({}, last {} days, cache: {cache_label})",
            stats.reference_date, stats.heatmap.total_days
        ),
        format!(
            "Totals: {} threads | {} events | {} tokens",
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
        lines.push(format!("Rhythm: peak hour {peak}"));
    } else {
        lines.push(format!("Rhythm: peak hour {peak} | {}", periods.join(", ")));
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
        lines.push("Surface shares (100%):".to_owned());
        for s in &stats.surface_shares {
            lines.push(format!("  {:12} {:>3}% ({})", s.label, s.percent, s.count));
        }
    }

    if !stats.model_shares.is_empty() {
        lines.push("Model shares (100%):".to_owned());
        for s in &stats.model_shares {
            lines.push(format!("  {:28} {:>3}% ({})", s.label, s.percent, s.count));
        }
    }

    if let Some(telem) = value.get("telemetry")
        && telem.get("available").and_then(Value::as_bool) == Some(true)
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
            lines.push(format!(
                "Per-turn promptTokens: {turns} turns | total {total_pt} | avg {avg_pt} | max {max_pt} | latest {latest_pt}"
            ));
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

//! What a person picked before from the `$`, `/` and `@` menus. The apps keep the picks; this module says how much they count and which
//! rows the bare `@` menu lists as recent. `tests/fixtures/skill-ranking.json` holds Rust, Swift and Kotlin to the same answers.

use serde::{Deserialize, Serialize};

const DAY_MS: f64 = 86_400_000.0;
const MAX_AGE_MS: i64 = 180 * 86_400_000;
const MAX_ITEMS: usize = 400;
const MAX_PICKS: usize = 24;

/// The picks of one menu row, oldest first. The id starts with its kind, as in `skill:` or `bot:`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionUsage {
    pub id: String,
    pub picked_at_ms: Vec<i64>,
}

/// Half-lives of `FRECENCY_HALF_LIFE_DAYS` (`mentionRanking.ts`).
fn half_life_days(id: &str) -> f64 {
    match id.split_once(':').map_or(id, |(kind, _)| kind) {
        "window" | "tab" => 1.0,
        "thread" => 3.0,
        "app" => 7.0,
        "file" | "model" => 14.0,
        _ => 30.0,
    }
}

/// How much the picks count now, 0 to 1 (`computeFrecency` without the usage an operating system reports).
pub fn mention_frecency(usage: &MentionUsage, now_ms: i64) -> f64 {
    let half_life = half_life_days(&usage.id);
    let sum: f64 = usage
        .picked_at_ms
        .iter()
        .map(|at| {
            let age_days = now_ms.saturating_sub(*at).max(0) as f64 / DAY_MS;
            (-age_days / half_life).exp2()
        })
        .sum();
    ((1.0 + sum).log2() / 9f64.log2()).min(1.0)
}

/// The ids picked before, the most used lately first. The caller leaves out those it cannot offer now.
pub fn rank_recent_mentions(usage: &[MentionUsage], now_ms: i64) -> Vec<String> {
    let mut scored: Vec<(f64, i64, &str)> = usage
        .iter()
        .filter_map(|entry| {
            let last = *entry.picked_at_ms.iter().max()?;
            let recent = now_ms.saturating_sub(last) <= MAX_AGE_MS;
            recent.then(|| (mention_frecency(entry, now_ms), last, entry.id.as_str()))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(b.2))
    });
    scored.into_iter().map(|(_, _, id)| id.to_owned()).collect()
}

/// Adds a pick and drops what is too old or too much to keep. The row picked last comes last.
pub fn record_mention_pick(usage: &[MentionUsage], id: &str, now_ms: i64) -> Vec<MentionUsage> {
    let fresh = |at: &i64| now_ms.saturating_sub(*at) <= MAX_AGE_MS;
    let mut kept: Vec<MentionUsage> = usage
        .iter()
        .filter(|entry| entry.id != id && entry.picked_at_ms.iter().any(fresh))
        .cloned()
        .collect();
    let mut picks: Vec<i64> = usage
        .iter()
        .filter(|entry| entry.id == id)
        .flat_map(|entry| entry.picked_at_ms.iter().copied().filter(fresh))
        .collect();
    if !id.is_empty() {
        picks.push(now_ms);
        let extra = picks.len().saturating_sub(MAX_PICKS);
        kept.push(MentionUsage {
            id: id.to_owned(),
            picked_at_ms: picks.split_off(extra),
        });
    }
    let extra = kept.len().saturating_sub(MAX_ITEMS);
    kept.split_off(extra)
}

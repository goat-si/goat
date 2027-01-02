//! SQLite persistence for opt-in read-only stewardship configuration and deduplicated cause
//! lifecycle (open, quiet-hours deferred, auto-closed on recovery) inside `proactive-activity.sqlite`.

use goat2_contracts::{ProactiveBriefing, ProactiveBriefingStatus};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{ProactiveStore, briefing_kind_str, briefing_status_str, trigger_kind_str};

pub const DEFAULT_FAILING_ROUTINE_MIN_CONSECUTIVE: u32 = 3;
pub const DEFAULT_STALLED_SUBAGENT_MS: i64 = 20 * 60 * 1000;
pub const DEFAULT_IDLE_GOAL_MS: i64 = 24 * 60 * 60 * 1000;
pub const DEFAULT_STEWARDSHIP_SWEEP_MS: i64 = 15 * 60 * 1000;

/// Opt-in configuration for read-only stewardship diagnostics (default disabled).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StewardshipConfig {
    pub enabled: bool,
    pub failing_routine_min_consecutive: u32,
    pub stalled_subagent_ms: i64,
    pub idle_goal_ms: i64,
    pub sweep_interval_ms: i64,
}

impl Default for StewardshipConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            failing_routine_min_consecutive: DEFAULT_FAILING_ROUTINE_MIN_CONSECUTIVE,
            stalled_subagent_ms: DEFAULT_STALLED_SUBAGENT_MS,
            idle_goal_ms: DEFAULT_IDLE_GOAL_MS,
            sweep_interval_ms: DEFAULT_STEWARDSHIP_SWEEP_MS,
        }
    }
}

impl StewardshipConfig {
    pub fn normalized(mut self) -> Self {
        self.failing_routine_min_consecutive = self.failing_routine_min_consecutive.clamp(2, 20);
        self.stalled_subagent_ms = self.stalled_subagent_ms.clamp(60_000, 86_400_000);
        self.idle_goal_ms = self.idle_goal_ms.clamp(60_000, 30 * 86_400_000);
        self.sweep_interval_ms = self.sweep_interval_ms.clamp(60_000, 86_400_000);
        self
    }
}

/// Which read-only stewardship diagnostic produced a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StewardshipCauseKind {
    FailingRoutine,
    StalledSubagent,
    IdleGoal,
}

impl StewardshipCauseKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FailingRoutine => "failing_routine",
            Self::StalledSubagent => "stalled_subagent",
            Self::IdleGoal => "idle_goal",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "stalled_subagent" => Self::StalledSubagent,
            "idle_goal" => Self::IdleGoal,
            _ => Self::FailingRoutine,
        }
    }
}

/// Lifecycle state of one deduplicated stewardship cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StewardshipCauseState {
    Open,
    Deferred,
    Recovered,
}

impl StewardshipCauseState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Deferred => "deferred",
            Self::Recovered => "recovered",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "open" => Self::Open,
            "deferred" => Self::Deferred,
            _ => Self::Recovered,
        }
    }
}

/// Persisted deduplication record for one stewardship cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StewardshipCauseRow {
    pub cause_key: String,
    pub cause_kind: StewardshipCauseKind,
    pub entity_id: String,
    pub episode_id: u32,
    pub state: StewardshipCauseState,
    pub briefing_id: Option<String>,
    pub first_seen_at_ms: i64,
    pub last_seen_at_ms: i64,
    pub closed_at_ms: Option<i64>,
    pub summary: String,
}

pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS proactive_stewardship_config (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            enabled INTEGER NOT NULL DEFAULT 0,
            failing_routine_min_consecutive INTEGER NOT NULL DEFAULT 3,
            stalled_subagent_ms INTEGER NOT NULL DEFAULT 1200000,
            idle_goal_ms INTEGER NOT NULL DEFAULT 86400000,
            sweep_interval_ms INTEGER NOT NULL DEFAULT 900000,
            updated_at_ms INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS proactive_stewardship_causes (
            cause_key TEXT PRIMARY KEY,
            cause_kind TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            episode_id INTEGER NOT NULL DEFAULT 1,
            state TEXT NOT NULL,
            briefing_id TEXT,
            first_seen_at_ms INTEGER NOT NULL,
            last_seen_at_ms INTEGER NOT NULL,
            closed_at_ms INTEGER,
            summary TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_stewardship_state
            ON proactive_stewardship_causes(state);",
    )
    .map_err(|e| format!("init stewardship schema failed: {e}"))
}

impl ProactiveStore {
    pub fn get_stewardship_config(&self) -> Result<StewardshipConfig, String> {
        let conn = self.connect()?;
        let row = conn
            .query_row(
                "SELECT enabled, failing_routine_min_consecutive, stalled_subagent_ms,
                        idle_goal_ms, sweep_interval_ms
                 FROM proactive_stewardship_config WHERE id = 1",
                [],
                |r| {
                    Ok(StewardshipConfig {
                        enabled: r.get::<_, i64>(0)? != 0,
                        failing_routine_min_consecutive: r.get::<_, u32>(1)?,
                        stalled_subagent_ms: r.get::<_, i64>(2)?,
                        idle_goal_ms: r.get::<_, i64>(3)?,
                        sweep_interval_ms: r.get::<_, i64>(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("read stewardship config failed: {e}"))?;
        Ok(row.unwrap_or_default().normalized())
    }

    pub fn set_stewardship_config(
        &self,
        cfg: &StewardshipConfig,
        now_ms: i64,
    ) -> Result<StewardshipConfig, String> {
        let norm = cfg.clone().normalized();
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO proactive_stewardship_config
                (id, enabled, failing_routine_min_consecutive, stalled_subagent_ms,
                 idle_goal_ms, sweep_interval_ms, updated_at_ms)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                enabled = excluded.enabled,
                failing_routine_min_consecutive = excluded.failing_routine_min_consecutive,
                stalled_subagent_ms = excluded.stalled_subagent_ms,
                idle_goal_ms = excluded.idle_goal_ms,
                sweep_interval_ms = excluded.sweep_interval_ms,
                updated_at_ms = excluded.updated_at_ms",
            params![
                i64::from(norm.enabled),
                norm.failing_routine_min_consecutive,
                norm.stalled_subagent_ms,
                norm.idle_goal_ms,
                norm.sweep_interval_ms,
                now_ms,
            ],
        )
        .map_err(|e| format!("save stewardship config failed: {e}"))?;
        Ok(norm)
    }

    pub fn list_stewardship_causes(&self) -> Result<Vec<StewardshipCauseRow>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT cause_key, cause_kind, entity_id, episode_id, state, briefing_id,
                        first_seen_at_ms, last_seen_at_ms, closed_at_ms, summary
                 FROM proactive_stewardship_causes
                 ORDER BY last_seen_at_ms DESC",
            )
            .map_err(|e| format!("prepare stewardship causes failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(StewardshipCauseRow {
                    cause_key: r.get(0)?,
                    cause_kind: StewardshipCauseKind::parse(&r.get::<_, String>(1)?),
                    entity_id: r.get(2)?,
                    episode_id: r.get(3)?,
                    state: StewardshipCauseState::parse(&r.get::<_, String>(4)?),
                    briefing_id: r.get(5)?,
                    first_seen_at_ms: r.get(6)?,
                    last_seen_at_ms: r.get(7)?,
                    closed_at_ms: r.get(8)?,
                    summary: r.get(9)?,
                })
            })
            .map_err(|e| format!("query stewardship causes failed: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("read stewardship cause row failed: {e}"))?);
        }
        Ok(out)
    }

    /// Records a finding deferred by night quiet hours without surfacing an owner card.
    /// Does not downgrade an already-open card.
    pub fn upsert_stewardship_deferred(
        &self,
        cause_key: &str,
        cause_kind: StewardshipCauseKind,
        entity_id: &str,
        summary: &str,
        now_ms: i64,
    ) -> Result<bool, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin stewardship defer tx failed: {e}"))?;
        let existing: Option<(u32, String)> = tx
            .query_row(
                "SELECT episode_id, state FROM proactive_stewardship_causes WHERE cause_key = ?1",
                params![cause_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("lookup stewardship cause failed: {e}"))?;
        match existing {
            Some((_, state)) if state == StewardshipCauseState::Open.as_str() => {
                tx.execute(
                    "UPDATE proactive_stewardship_causes
                     SET last_seen_at_ms = ?2, summary = ?3
                     WHERE cause_key = ?1",
                    params![cause_key, now_ms, summary],
                )
                .map_err(|e| format!("touch open stewardship cause failed: {e}"))?;
                tx.commit()
                    .map_err(|e| format!("commit stewardship touch failed: {e}"))?;
                Ok(false)
            }
            Some((ep, state)) if state == StewardshipCauseState::Deferred.as_str() => {
                tx.execute(
                    "UPDATE proactive_stewardship_causes
                     SET last_seen_at_ms = ?2, summary = ?3, episode_id = ?4
                     WHERE cause_key = ?1",
                    params![cause_key, now_ms, summary, ep],
                )
                .map_err(|e| format!("update deferred stewardship cause failed: {e}"))?;
                tx.commit()
                    .map_err(|e| format!("commit stewardship defer failed: {e}"))?;
                Ok(true)
            }
            Some((ep, _)) => {
                let next_ep = ep.saturating_add(1);
                tx.execute(
                    "UPDATE proactive_stewardship_causes
                     SET cause_kind = ?2, entity_id = ?3, episode_id = ?4, state = 'deferred',
                         briefing_id = NULL, first_seen_at_ms = ?5, last_seen_at_ms = ?5,
                         closed_at_ms = NULL, summary = ?6
                     WHERE cause_key = ?1",
                    params![
                        cause_key,
                        cause_kind.as_str(),
                        entity_id,
                        next_ep,
                        now_ms,
                        summary
                    ],
                )
                .map_err(|e| format!("re-defer stewardship cause failed: {e}"))?;
                tx.commit()
                    .map_err(|e| format!("commit stewardship re-defer failed: {e}"))?;
                Ok(true)
            }
            None => {
                tx.execute(
                    "INSERT INTO proactive_stewardship_causes
                        (cause_key, cause_kind, entity_id, episode_id, state, briefing_id,
                         first_seen_at_ms, last_seen_at_ms, closed_at_ms, summary)
                     VALUES (?1, ?2, ?3, 1, 'deferred', NULL, ?4, ?4, NULL, ?5)",
                    params![cause_key, cause_kind.as_str(), entity_id, now_ms, summary],
                )
                .map_err(|e| format!("insert deferred stewardship cause failed: {e}"))?;
                tx.commit()
                    .map_err(|e| format!("commit stewardship insert defer failed: {e}"))?;
                Ok(true)
            }
        }
    }

    /// Opens exactly 1 deduplicated owner card for `cause_key` when not already `Open`.
    /// Returns `Ok(true)` if a new owner card was inserted, `Ok(false)` if already open.
    pub fn open_stewardship_card(
        &self,
        cause_key: &str,
        cause_kind: StewardshipCauseKind,
        entity_id: &str,
        mut briefing: ProactiveBriefing,
        summary: &str,
        now_ms: i64,
    ) -> Result<bool, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin stewardship open tx failed: {e}"))?;
        let existing: Option<(u32, String, Option<String>)> = tx
            .query_row(
                "SELECT episode_id, state, briefing_id
                 FROM proactive_stewardship_causes WHERE cause_key = ?1",
                params![cause_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("lookup stewardship cause failed: {e}"))?;

        let episode_id = match existing {
            Some((_, state, Some(_))) if state == StewardshipCauseState::Open.as_str() => {
                tx.execute(
                    "UPDATE proactive_stewardship_causes
                     SET last_seen_at_ms = ?2, summary = ?3
                     WHERE cause_key = ?1",
                    params![cause_key, now_ms, summary],
                )
                .map_err(|e| format!("refresh open stewardship cause failed: {e}"))?;
                tx.commit()
                    .map_err(|e| format!("commit stewardship refresh failed: {e}"))?;
                return Ok(false);
            }
            Some((ep, state, _)) if state == StewardshipCauseState::Deferred.as_str() => ep,
            Some((ep, _, _)) => ep.saturating_add(1),
            None => 1,
        };

        briefing.firing_id = format!("stewardship:{cause_key}:ep{episode_id}");
        let items_json = serde_json::to_string(&briefing.items)
            .map_err(|e| format!("serialize stewardship items: {e}"))?;
        let prov_json = serde_json::to_string(&briefing.provenance)
            .map_err(|e| format!("serialize stewardship provenance: {e}"))?;
        tx.execute(
            "INSERT OR IGNORE INTO proactive_briefings
                (id, bot_id, kind, trigger_kind, firing_id, created_at_ms, title, summary,
                 items_json, provenance_json, status, token_cost_est)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0)",
            params![
                briefing.id,
                briefing.bot_id,
                briefing_kind_str(briefing.kind),
                trigger_kind_str(briefing.trigger_kind),
                briefing.firing_id,
                briefing.created_at_ms,
                briefing.title,
                briefing.summary,
                items_json,
                prov_json,
                briefing_status_str(briefing.status),
            ],
        )
        .map_err(|e| format!("insert stewardship briefing failed: {e}"))?;
        tx.execute(
            "INSERT INTO proactive_stewardship_causes
                (cause_key, cause_kind, entity_id, episode_id, state, briefing_id,
                 first_seen_at_ms, last_seen_at_ms, closed_at_ms, summary)
             VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?6, NULL, ?7)
             ON CONFLICT(cause_key) DO UPDATE SET
                cause_kind = excluded.cause_kind,
                entity_id = excluded.entity_id,
                episode_id = excluded.episode_id,
                state = 'open',
                briefing_id = excluded.briefing_id,
                last_seen_at_ms = excluded.last_seen_at_ms,
                closed_at_ms = NULL,
                summary = excluded.summary",
            params![
                cause_key,
                cause_kind.as_str(),
                entity_id,
                episode_id,
                briefing.id,
                now_ms,
                summary,
            ],
        )
        .map_err(|e| format!("upsert open stewardship cause failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit stewardship open tx failed: {e}"))?;
        Ok(true)
    }

    /// Marks a recovered cause closed and auto-dismisses its open owner card if present.
    /// Returns `Ok(Some(briefing_id))` when an open owner card was auto-closed.
    pub fn close_recovered_stewardship_cause(
        &self,
        cause_key: &str,
        now_ms: i64,
    ) -> Result<Option<String>, String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin stewardship recover tx failed: {e}"))?;
        let existing: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT state, briefing_id FROM proactive_stewardship_causes WHERE cause_key = ?1",
                params![cause_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("lookup stewardship recover failed: {e}"))?;
        let Some((state, briefing_id)) = existing else {
            return Ok(None);
        };
        if state == StewardshipCauseState::Recovered.as_str() {
            return Ok(None);
        }
        let closed_card = if state == StewardshipCauseState::Open.as_str() {
            if let Some(ref bid) = briefing_id {
                tx.execute(
                    "UPDATE proactive_briefings SET status = ?2 WHERE id = ?1",
                    params![bid, briefing_status_str(ProactiveBriefingStatus::Dismissed)],
                )
                .map_err(|e| format!("auto-close stewardship briefing failed: {e}"))?;
            }
            briefing_id
        } else {
            None
        };
        tx.execute(
            "UPDATE proactive_stewardship_causes
             SET state = 'recovered', closed_at_ms = ?2, briefing_id = NULL
             WHERE cause_key = ?1",
            params![cause_key, now_ms],
        )
        .map_err(|e| format!("mark stewardship cause recovered failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("commit stewardship recover tx failed: {e}"))?;
        Ok(closed_card)
    }
}

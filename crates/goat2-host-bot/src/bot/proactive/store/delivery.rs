//! What proactive messages said: the text sent to the main bot chat and the recommendations in it,
//! read back into the next briefing so the bot can follow up or correct itself.

use super::*;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_RECOMMENDATIONS: usize = 5;
const MAX_RECOMMENDATIONS_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Recommendation {
    pub topic: String,
    pub recommendation: String,
    #[serde(default)]
    pub evidence_urls: Vec<String>,
    #[serde(default)]
    pub created_at_ms: i64,
}

/// The chat side of a briefing, saved with it before the message is appended to the thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub text: String,
    pub recommendations: Vec<Recommendation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delivered {
    pub briefing_id: String,
    pub kind: ProactiveBriefingKind,
    pub created_at_ms: i64,
    pub text: String,
    pub recommendations: Vec<Recommendation>,
}

/// At most five entries and 2 KiB of JSON; later entries are dropped first.
pub(super) fn recommendations_json(all: &[Recommendation]) -> Result<String, String> {
    let mut kept = &all[..all.len().min(MAX_RECOMMENDATIONS)];
    loop {
        let json = serde_json::to_string(kept)
            .map_err(|e| format!("serialize recommendations failed: {e}"))?;
        if json.len() <= MAX_RECOMMENDATIONS_BYTES || kept.is_empty() {
            return Ok(json);
        }
        kept = &kept[..kept.len() - 1];
    }
}

impl ProactiveStore {
    fn deliveries(&self, filter: &str, since_ms: i64) -> Result<Vec<Delivered>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, kind, created_at_ms, delivered_message_text, recommendations_json
                 FROM proactive_briefings
                 WHERE delivered_message_text IS NOT NULL AND created_at_ms >= ?1 AND {filter}
                 ORDER BY created_at_ms ASC LIMIT 20"
            ))
            .map_err(|e| format!("prepare deliveries failed: {e}"))?;
        let rows = stmt
            .query_map(params![since_ms], |r| {
                let recommendations: Option<String> = r.get(4)?;
                Ok(Delivered {
                    briefing_id: r.get(0)?,
                    kind: parse_briefing_kind(&r.get::<_, String>(1)?),
                    created_at_ms: r.get(2)?,
                    text: r.get(3)?,
                    recommendations: recommendations
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default(),
                })
            })
            .map_err(|e| format!("query deliveries failed: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("decode delivery failed: {e}"))
    }

    /// Messages that reached the chat since `since_ms`, oldest first.
    pub(crate) fn delivered_since(&self, since_ms: i64) -> Result<Vec<Delivered>, String> {
        self.deliveries("delivery_state = 'delivered'", since_ms)
    }

    /// Messages saved with their briefing whose append was never confirmed.
    pub(crate) fn pending_deliveries(&self, since_ms: i64) -> Result<Vec<Delivered>, String> {
        self.deliveries("delivery_state = 'pending'", since_ms)
    }

    pub(crate) fn settle_delivery(&self, briefing_id: &str, sent: bool) -> Result<(), String> {
        self.connect()?
            .execute(
                "UPDATE proactive_briefings SET delivery_state = ?1 WHERE id = ?2",
                params![if sent { "delivered" } else { "dropped" }, briefing_id],
            )
            .map(|_| ())
            .map_err(|e| format!("settle delivery failed: {e}"))
    }

    /// Cursors that mean the same on every machine: forge repositories and channels. Thread cursors
    /// belong to one machine's log, and a waiting forge host to its login.
    pub(crate) fn portable_watermarks(&self, limit: usize) -> Result<Vec<SourceWatermark>, String> {
        let ids: Vec<(String, String)> = {
            let conn = self.connect()?;
            let mut stmt = conn
                .prepare(
                    "SELECT source_kind, source_id FROM proactive_watermarks
                     WHERE source_kind IN ('github_repo', 'slack_channel', 'discord_channel')
                     ORDER BY updated_at_ms DESC LIMIT ?1",
                )
                .map_err(|e| format!("prepare watermarks failed: {e}"))?;
            let rows = stmt
                .query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| format!("query watermarks failed: {e}"))?;
            rows.collect::<Result<_, _>>()
                .map_err(|e| format!("decode watermark failed: {e}"))?
        };
        let mut marks = Vec::with_capacity(ids.len());
        for (kind, id) in ids {
            marks.extend(self.get_watermark(&kind, &id)?);
        }
        Ok(marks)
    }

    /// Whether the morning briefing of that firing's day went out, whatever time it was set to then.
    pub(crate) fn briefed_on_day_of(&self, firing_id: &str) -> Result<bool, String> {
        // `morning:<bot>:<date>:<HH>:<MM>` without the time.
        let Some(day) = firing_id.rsplitn(3, ':').nth(2) else {
            return Ok(false);
        };
        self.connect()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM proactive_briefings
                 WHERE firing_id > ?1 || ':' AND firing_id < ?1 || ';')",
                params![day],
                |row| row.get(0),
            )
            .map_err(|e| format!("read the day's briefing failed: {e}"))
    }

    /// When this store was first armed. Nothing older than a day before it is ever surfaced.
    pub(crate) fn baseline_ms(&self) -> Result<Option<i64>, String> {
        Ok(self
            .get_watermark("baseline", "global")?
            .map(|w| w.updated_at_ms))
    }
}

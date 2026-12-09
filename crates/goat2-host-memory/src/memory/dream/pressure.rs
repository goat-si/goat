//! Pressure Dream admission and cursor commit for the transactional dream engine.

use super::*;

/// Result of [`MemoryService::run_pressure_dream_if_due`].
#[derive(Debug, Clone)]
pub enum PressureDreamOutcome {
    /// No Pressure Dream ran; the reason (`below_threshold`, `spacing`, `already_running`, ...).
    Skipped(&'static str),
    /// A Tier 0 Pressure Dream ran.
    Ran(Box<TransactionalDreamResult>),
}

impl MemoryDreamEngine {
    /// Checks the 1-hour Pressure Dream spacing (persisted stamp and in-process monotonic clock)
    /// and, when it passes, stamps `last_pressure_dream_at = now` in the same locked cursor update
    /// before any work starts. Returns the stamped cursor, or `None` when spacing refuses.
    pub(super) async fn admit_pressure_dream(
        &self,
        cursor_store: &DreamCursorStore,
        now: DateTime<Utc>,
        ts_str: &str,
    ) -> Result<Option<DreamCursor>, MemoryError> {
        let since_last = self.since_last_pressure_admit();
        let cs = cursor_store.clone();
        let stamp = ts_str.to_owned();
        let (admitted, cursor) = tokio::task::spawn_blocking(move || {
            let mut admitted = false;
            let cursor = cs.try_update(|c| {
                // A stamp this engine wrote always parses; an unreadable one is treated as absent.
                let last = c
                    .last_pressure_dream_at
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc));
                admitted = goat2_memory::l1_pressure::pressure_spacing_ok(
                    now,
                    last,
                    since_last,
                    goat2_memory::l1_pressure::PRESSURE_DREAM_SPACING,
                );
                if admitted {
                    c.last_pressure_dream_at = Some(stamp);
                }
                Ok(admitted)
            })?;
            Ok::<_, MemoryError>((admitted, cursor))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
        if !admitted {
            return Ok(None);
        }
        self.mark_pressure_admitted();
        Ok(Some(cursor))
    }

    /// Commits a Pressure Dream's cursor change: only the fencing epoch rises. Cadence, session
    /// count, backlog, stall and traversal state stay as the last normal dream left them.
    pub(super) async fn commit_pressure_cursor(
        &self,
        cursor_store: &DreamCursorStore,
        run_epoch: u64,
    ) -> Result<(), MemoryError> {
        let cs = cursor_store.clone();
        tokio::task::spawn_blocking(move || {
            cs.update(|c| c.dream_epoch = c.dream_epoch.max(run_epoch))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
        Ok(())
    }
}

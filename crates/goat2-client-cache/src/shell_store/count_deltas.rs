//! Count changes of one card write, summed per machine, launcher and project before they reach the count tables.

use super::*;

#[derive(Default)]
pub(super) struct MachineDelta {
    active: i64,
    archived: i64,
    running: i64,
    needs_you: i64,
    root: i64,
    max_added_ts: Option<i64>,
    recompute_latest: bool,
}

impl MachineDelta {
    pub(super) fn add_card(
        &mut self,
        archived: bool,
        running: bool,
        needs_you: bool,
        is_root: bool,
        updated_at_ms: i64,
    ) {
        if archived {
            self.archived += 1;
        } else {
            self.active += 1;
            if running {
                self.running += 1;
            }
            if needs_you {
                self.needs_you += 1;
            }
            if is_root {
                self.root += 1;
            }
        }
        self.max_added_ts = Some(
            self.max_added_ts
                .map_or(updated_at_ms, |prev| prev.max(updated_at_ms)),
        );
    }

    pub(super) fn remove_card(
        &mut self,
        archived: bool,
        running: bool,
        needs_you: bool,
        is_root: bool,
        recompute_latest: bool,
    ) {
        if archived {
            self.archived -= 1;
        } else {
            self.active -= 1;
            if running {
                self.running -= 1;
            }
            if needs_you {
                self.needs_you -= 1;
            }
            if is_root {
                self.root -= 1;
            }
        }
        if recompute_latest {
            self.recompute_latest = true;
        }
    }
}

#[derive(Default)]
pub(super) struct LauncherDelta {
    total: i64,
    running: i64,
    needs_you: i64,
    unread: i64,
    lift_running: i64,
    max_added_ts: Option<i64>,
    recompute_latest: bool,
}

fn launcher_counter_flags(eff_flags: u32) -> (bool, bool, bool, bool) {
    let needs_you = (eff_flags & PRIORITY_FLAG_NEEDS_YOU) != 0;
    let running =
        !needs_you && (eff_flags & (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT)) != 0;
    let remote_delegated = (eff_flags & PRIORITY_FLAG_REMOTE_DELEGATED) != 0;
    let unread =
        (eff_flags & (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE)) != 0 && !remote_delegated;
    let lift_running = running && !remote_delegated;
    (running, needs_you, unread, lift_running)
}

impl LauncherDelta {
    pub(super) fn add_card(&mut self, eff_flags: u32, updated_at_ms: i64) {
        self.total += 1;
        let (running, needs_you, unread, lift_running) = launcher_counter_flags(eff_flags);
        if running {
            self.running += 1;
        }
        if needs_you {
            self.needs_you += 1;
        }
        if unread {
            self.unread += 1;
        }
        if lift_running {
            self.lift_running += 1;
        }
        self.max_added_ts = Some(
            self.max_added_ts
                .map_or(updated_at_ms, |prev| prev.max(updated_at_ms)),
        );
    }

    pub(super) fn remove_card(&mut self, eff_flags: u32, recompute_latest: bool) {
        self.total -= 1;
        let (running, needs_you, unread, lift_running) = launcher_counter_flags(eff_flags);
        if running {
            self.running -= 1;
        }
        if needs_you {
            self.needs_you -= 1;
        }
        if unread {
            self.unread -= 1;
        }
        if lift_running {
            self.lift_running -= 1;
        }
        if recompute_latest {
            self.recompute_latest = true;
        }
    }
}

pub(super) fn apply_machine_deltas(
    conn: &Connection,
    deltas: &BTreeMap<String, MachineDelta>,
) -> Result<(), CacheError> {
    for (machine_id, delta) in deltas {
        let current: Option<(i64, i64, i64, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms, root_count
                 FROM shell_machine_counts WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .optional()?;

        let (base_active, base_archived, base_running, base_needs_you, base_latest, base_root) =
            match current {
                Some((a, ar, r, ny, latest, root)) => (a, ar, r, ny, Some(latest), root),
                None => (0, 0, 0, 0, None, 0),
            };
        let next_active = (base_active + delta.active).max(0);
        let next_archived = (base_archived + delta.archived).max(0);
        let next_running = (base_running + delta.running).max(0);
        let next_needs_you = (base_needs_you + delta.needs_you).max(0);
        let next_root = (base_root + delta.root).max(0);

        if next_active == 0 && next_archived == 0 {
            if current.is_some() {
                conn.prepare_cached("DELETE FROM shell_machine_counts WHERE machine_id = ?1")?
                    .execute(params![machine_id])?;
            }
            continue;
        }

        if let Some(prev_latest) = base_latest
            && delta.active == 0
            && delta.archived == 0
            && delta.running == 0
            && delta.needs_you == 0
            && delta.root == 0
            && !delta.recompute_latest
            && delta.max_added_ts.is_none_or(|added| added <= prev_latest)
        {
            continue;
        }

        let next_latest = if delta.recompute_latest {
            conn.prepare_cached(
                "SELECT COALESCE(MAX(updated_at_ms), 0) FROM shell_cards WHERE machine_id = ?1",
            )?
            .query_row(params![machine_id], |row| row.get::<_, i64>(0))?
        } else {
            match (base_latest, delta.max_added_ts) {
                (Some(prev), Some(added)) => prev.max(added),
                (Some(prev), None) => prev,
                (None, Some(added)) => added,
                (None, None) => 0,
            }
        };

        conn.prepare_cached(
            "INSERT INTO shell_machine_counts (
                 machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms, root_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(machine_id) DO UPDATE SET
                 total_count = excluded.total_count,
                 archived_count = excluded.archived_count,
                 running_count = excluded.running_count,
                 needs_you_count = excluded.needs_you_count,
                 latest_updated_at_ms = excluded.latest_updated_at_ms,
                 root_count = excluded.root_count",
        )?
        .execute(params![
            machine_id,
            next_active,
            next_archived,
            next_running,
            next_needs_you,
            next_latest,
            next_root,
        ])?;
    }
    Ok(())
}

pub(super) fn apply_launcher_deltas(
    conn: &Connection,
    deltas: &BTreeMap<String, LauncherDelta>,
) -> Result<(), CacheError> {
    for (launcher_key, delta) in deltas {
        let current: Option<(i64, i64, i64, i64, i64, i64)> = conn
            .prepare_cached(
                "SELECT total_count, running_count, needs_you_count, unread_count, lift_running_count, latest_updated_at_ms
                 FROM shell_launcher_counts WHERE launcher_key = ?1",
            )?
            .query_row(params![launcher_key], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .optional()?;

        let (base_total, base_running, base_needs_you, base_unread, base_lift_running, base_latest) =
            match current {
                Some((t, r, ny, u, lr, latest)) => (t, r, ny, u, lr, Some(latest)),
                None => (0, 0, 0, 0, 0, None),
            };
        let next_total = (base_total + delta.total).max(0);
        let next_running = (base_running + delta.running).max(0);
        let next_needs_you = (base_needs_you + delta.needs_you).max(0);
        let next_unread = (base_unread + delta.unread).max(0);
        let next_lift_running = (base_lift_running + delta.lift_running).max(0);

        if next_total == 0 {
            if current.is_some() {
                conn.prepare_cached("DELETE FROM shell_launcher_counts WHERE launcher_key = ?1")?
                    .execute(params![launcher_key])?;
            }
            continue;
        }

        if let Some(prev_latest) = base_latest
            && delta.total == 0
            && delta.running == 0
            && delta.needs_you == 0
            && delta.unread == 0
            && delta.lift_running == 0
            && !delta.recompute_latest
            && delta.max_added_ts.is_none_or(|added| added <= prev_latest)
        {
            continue;
        }

        let next_latest = if delta.recompute_latest {
            conn.prepare_cached(
                "SELECT COALESCE(MAX(updated_at_ms), 0)
                 FROM shell_cards
                 WHERE launcher_key IS NOT NULL AND launcher_key = ?1 AND archived = 0",
            )?
            .query_row(params![launcher_key], |row| row.get::<_, i64>(0))?
        } else {
            match (base_latest, delta.max_added_ts) {
                (Some(prev), Some(added)) => prev.max(added),
                (Some(prev), None) => prev,
                (None, Some(added)) => added,
                (None, None) => 0,
            }
        };

        conn.prepare_cached(
            "INSERT INTO shell_launcher_counts (
                 launcher_key, total_count, running_count, needs_you_count, unread_count, lift_running_count, latest_updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(launcher_key) DO UPDATE SET
                 total_count = excluded.total_count,
                 running_count = excluded.running_count,
                 needs_you_count = excluded.needs_you_count,
                 unread_count = excluded.unread_count,
                 lift_running_count = excluded.lift_running_count,
                 latest_updated_at_ms = excluded.latest_updated_at_ms",
        )?
        .execute(params![
            launcher_key,
            next_total,
            next_running,
            next_needs_you,
            next_unread,
            next_lift_running,
            next_latest,
        ])?;
    }
    Ok(())
}

pub(super) fn apply_project_deltas(
    conn: &Connection,
    deltas: &BTreeMap<(String, String), i64>,
) -> Result<(), CacheError> {
    for ((machine_id, project_id), &delta) in deltas {
        if delta == 0 {
            continue;
        }
        let current: Option<i64> = conn
            .prepare_cached(
                "SELECT root_count FROM shell_project_counts WHERE machine_id = ?1 AND project_id = ?2",
            )?
            .query_row(params![machine_id, project_id], |row| row.get(0))
            .optional()?;

        let next_root = (current.unwrap_or(0) + delta).max(0);
        if next_root == 0 {
            if current.is_some() {
                conn.prepare_cached(
                    "DELETE FROM shell_project_counts WHERE machine_id = ?1 AND project_id = ?2",
                )?
                .execute(params![machine_id, project_id])?;
            }
            continue;
        }

        conn.prepare_cached(
            "INSERT INTO shell_project_counts (machine_id, project_id, root_count)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(machine_id, project_id) DO UPDATE SET
                 root_count = excluded.root_count",
        )?
        .execute(params![machine_id, project_id, next_root])?;
    }
    Ok(())
}

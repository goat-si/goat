//! One pass over an area.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime};

use super::moves::{Moves, remove_all};
use super::names::Scan;
use super::{Area, AreaReport, Context, Reclaimer, areas, lock, tree, unix};

/// Minimum interval between `in_use` open-file refreshes inside a single deletion loop.
const OPEN_REFRESH_EVERY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pass {
    /// The disk is low: reclaim down to the low mark as above the high mark.
    pub(super) disk_low: bool,
    /// A person asked for this now.
    pub(super) asked: bool,
}

impl Reclaimer {
    /// One pass over `area` at `now`. Deleting takes at most `budget` (an entry begun is finished).
    pub(super) fn pass(
        &self,
        area: Area,
        ctx: &Context,
        how: Pass,
        budget: Duration,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> AreaReport {
        let _one = lock(&self.running);
        let rules = (self.rules)(area);
        let mut skipped = BTreeMap::new();
        let moves = Moves::of(&self.data_dir);
        let (mut remaining, mut removed, mut reclaimed) = (0u64, 0u64, 0u64);
        if moves.undo() {
            let _trash = lock(&self.trash);
            for (aside, root) in areas::left_aside(area, &self.data_dir) {
                if let Err(error) = tree::delete_aside(&aside, &root) {
                    tracing::warn!(%error, area = area.as_str(), "an entry left aside was not deleted");
                }
            }
        } else {
            remaining += 1;
            skipped.insert("earlier_check_unfinished".to_owned(), 1);
        }
        let (mut found, complete) = self.find(area, ctx, &mut skipped, stop);
        // Consent UI (`how.asked`) describes `AgentConversations` as conversations without a
        // thread, so exclude referenced `BrainEphemera` there; also exclude `< max_idle`
        // `BrainEphemera` so recent threads never inflate `before` / `forced` / `over_high_mark`.
        found.retain(|entry| match &entry.candidate.kind {
            areas::CandidateKind::BrainEphemera { .. } => {
                !how.asked
                    && now.duration_since(entry.last_used).unwrap_or_default() > rules.max_idle
            }
            _ => true,
        });
        let before: u64 = found.iter().map(|f| f.bytes).sum();
        // A person approved exactly what is past its limit, nothing younger.
        let forced = !how.asked && (how.disk_low || before > rules.high_bytes);
        let mut left = before;
        let mut due = Vec::new();
        for entry in found {
            let idle = now.duration_since(entry.last_used).unwrap_or_default();
            let goes = match &entry.candidate.kind {
                areas::CandidateKind::BrainEphemera { .. } => idle > rules.max_idle,
                areas::CandidateKind::OneOff => {
                    idle > rules.max_idle || (!how.asked && idle > rules.min_idle)
                }
                areas::CandidateKind::Standard | areas::CandidateKind::Conversation(_) => {
                    let early = forced && left > rules.low_bytes;
                    idle > rules.max_idle || (early && idle > rules.min_idle)
                }
            };
            if goes {
                left -= entry.bytes;
                due.push(entry);
            }
        }
        let mut scan = if due.is_empty() {
            Scan {
                open: Some(BTreeSet::new()),
                ..Scan::default()
            }
        } else {
            Scan {
                open: (self.in_use)(),
                open_at: Some(Instant::now()),
                ..Scan::default()
            }
        };
        if area == Area::AgentConversations {
            // One that is open stays, so what it names stays as well.
            if let Some(open) = &scan.open {
                due.retain(|entry| {
                    let needs_scan =
                        matches!(entry.candidate.kind, areas::CandidateKind::Conversation(_));
                    let goes = !needs_scan || !entry.is_open(open);
                    if !goes {
                        *skipped.entry("in_use".to_owned()).or_default() += 1;
                    }
                    goes
                });
            }
            due = self.unnamed(due, how.asked, &mut skipped, &mut scan, now, stop);
            remaining += scan.unknown + scan.deferred;
            // Re-evaluate high-mark early eviction after excluding protected `still_named`
            // conversations so subagents kept by live threads never trigger premature eviction
            // of <7d unnamed conversations.
            if scan.still_named_bytes > 0 && forced {
                let effective_before = before.saturating_sub(scan.still_named_bytes);
                let effective_forced = how.disk_low || effective_before > rules.high_bytes;
                let mut effective_left = effective_before;
                due.retain(|entry| {
                    let idle = now.duration_since(entry.last_used).unwrap_or_default();
                    let keep = match &entry.candidate.kind {
                        areas::CandidateKind::Conversation(_) => {
                            let early = effective_forced && effective_left > rules.low_bytes;
                            idle > rules.max_idle || (early && idle > rules.min_idle)
                        }
                        _ => true,
                    };
                    if keep {
                        effective_left = effective_left.saturating_sub(entry.bytes);
                    }
                    keep
                });
            }
            // What stays because something names it gives back its tool output, as the conversation of a
            // thread does. A person approved conversations nothing names, not parts of others.
            let mut still_named = lock(&self.still_named);
            if let Some(names) = scan.still_named.take() {
                *still_named = names;
            }
            let still_named = still_named.clone();
            if !how.asked {
                let output = still_named
                    .iter()
                    // One a thread runs in now is in the list of [Self::find] already.
                    .filter(|(_, id)| !areas::has_conversation(ctx, id))
                    .flat_map(|(profile, id)| areas::brain_ephemera(profile, id, ctx))
                    .collect();
                let (output, _) = Self::read(output, area, &mut skipped, stop);
                due.extend(output.into_iter().filter(|entry| {
                    now.duration_since(entry.last_used).unwrap_or_default() > rules.max_idle
                }));
            }
        }
        let started = Instant::now();
        for entry in due {
            let late = started.elapsed() >= budget || stop();
            if !late
                && scan
                    .open_at
                    .is_none_or(|at| at.elapsed() >= OPEN_REFRESH_EVERY)
            {
                scan.open = (self.in_use)();
                scan.open_at = Some(Instant::now());
            }
            // Asking the host reads every thread: not for what this pass does not reach any more.
            let ephemera_blocked = if let areas::CandidateKind::BrainEphemera {
                profile,
                conversation_id,
                on_card,
            } = &entry.candidate.kind
                && !late
            {
                let used_since = |ctx: &Context| {
                    let (used, active) = areas::conversation_use(profile, conversation_id, ctx);
                    if active {
                        Some("active_session")
                    } else if used > entry.last_used
                        || now.duration_since(used).unwrap_or_default() <= rules.max_idle
                    {
                        Some("used_meanwhile")
                    } else {
                        None
                    }
                };
                match self.context.get().map(|context| context()) {
                    Some(None) => Some("used_meanwhile"),
                    Some(Some(fresh))
                        if *on_card && !areas::has_conversation(&fresh, conversation_id) =>
                    {
                        Some("used_meanwhile")
                    }
                    Some(Some(fresh)) => used_since(&fresh),
                    None => used_since(ctx),
                }
            } else {
                None
            };
            let why = match &scan.open {
                None => Some("cannot_tell_what_is_in_use"),
                Some(_) if late => Some("out_of_time"),
                Some(_) if ephemera_blocked.is_some() => ephemera_blocked,
                Some(open) if entry.is_open(open) => Some("in_use"),
                Some(_) => remove_all(&entry, area.reads(), &moves).err(),
            };
            match why {
                None => {
                    removed += entry.count;
                    reclaimed += entry.bytes;
                    if matches!(
                        entry.candidate.kind,
                        areas::CandidateKind::BrainEphemera { on_card: false, .. }
                    ) {
                        scan.still_named_bytes = scan.still_named_bytes.saturating_sub(entry.bytes);
                    }
                }
                Some(why) => {
                    remaining += entry.count;
                    *skipped.entry(why.to_owned()).or_default() += entry.count;
                }
            }
        }
        let after = before.saturating_sub(reclaimed);
        let reclaimable_after = after.saturating_sub(scan.still_named_bytes);
        self.update(area.as_str(), |report| {
            report.last_pass_at = Some(unix(now));
            report.bytes_before = before;
            report.bytes_after = after;
            report.bytes_reclaimed = reclaimed;
            report.removed = removed;
            report.remaining = remaining;
            report.skipped = skipped;
            report.consecutive_skips = 0;
            // Inside the 24h reference-scan cooldown after a completed scan, `still_named_bytes`
            // is unknown (0); preserve a prior `false` instead of flipping `over_high_mark` back
            // to `true` and triggering hourly busy-bypassing `find()` passes.
            let in_scan_cooldown =
                scan.at.is_none() && scan.deferred > 0 && report.last_reference_scan_at.is_some();
            report.over_high_mark = if in_scan_cooldown {
                report.over_high_mark && reclaimable_after > rules.high_bytes
            } else {
                reclaimable_after > rules.high_bytes
            };
            report.over_high_mark_since = report
                .over_high_mark
                .then(|| report.over_high_mark_since.unwrap_or(unix(now)));
            if removed > 0 {
                report.last_progress_at = Some(unix(now));
            }
            let work = report.actionable_remaining() > 0 || !complete;
            report.consecutive_stalls = if removed == 0 && work {
                report.consecutive_stalls.saturating_add(1)
            } else {
                0
            };
            if scan.at.is_some() {
                report.last_reference_scan_at = scan.at;
                report.reference_scan_failed = scan.failed;
            }
        });
        if removed > 0 {
            tracing::info!(
                area = area.as_str(),
                bytes_before = before,
                bytes_after = after,
                bytes_reclaimed = reclaimed,
                removed,
                remaining,
                "storage cleanup pass"
            );
        }
        lock(&self.report)
            .get(area.as_str())
            .cloned()
            .unwrap_or_default()
    }
}

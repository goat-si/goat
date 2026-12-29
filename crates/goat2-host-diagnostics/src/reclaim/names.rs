//! Leaves out the conversations something still names.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use super::report::MIB;
use super::{Area, DAY, Found, Reclaimer, areas, in_use, lock, refs, unix};

/// Reading everything that could name a conversation is a scan of many gigabytes: at most this
/// often, and only for this many bytes, unless a person asked. One that failed is tried again sooner.
const REFERENCE_SCAN_EVERY: Duration = DAY;

const REFERENCE_SCAN_RETRY: Duration = DAY;

/// Why conversations stay after a scan that could not read everything.
pub(super) const UNREADABLE: &str = "references_unreadable";

pub(super) const REFERENCE_SCAN_MIN_BYTES: u64 = 64 * MIB;

/// What a look for names said.
#[derive(Debug, Default)]
pub(super) struct Scan {
    /// When it ran, None when it did not.
    pub(super) at: Option<u64>,
    /// True only when `refs::mentioned` itself failed to read everything (I/O error).
    pub(super) failed: bool,
    /// Conversations it could say nothing about (unreadable, used_meanwhile, out_of_time, etc.).
    pub(super) unknown: u64,
    /// Conversations past their limit deferred until the next reference scan is due.
    pub(super) deferred: u64,
    /// Bytes of conversations proven `still_named` (protected; excluded from `over_high_mark`).
    pub(super) still_named_bytes: u64,
    /// Those conversations, each with its profile; None when the names were not read.
    pub(super) still_named: Option<Vec<(PathBuf, String)>>,
    /// What was open last, read again after the look.
    pub(super) open: in_use::OpenPaths,
    /// When `open` was last read from `self.in_use`.
    pub(super) open_at: Option<Instant>,
}

impl Reclaimer {
    /// Leaves out conversations something names, or that could not be checked. The others come back by
    /// family, so that a conversation and the agents it started go together or not at all.
    pub(super) fn unnamed(
        &self,
        due: Vec<Found>,
        asked: bool,
        skipped: &mut BTreeMap<String, u64>,
        scan: &mut Scan,
        now: SystemTime,
        stop: &dyn Fn() -> bool,
    ) -> Vec<Found> {
        let ids: HashSet<(PathBuf, String)> = due.iter().filter_map(Found::conversation).collect();
        if ids.is_empty() {
            return due;
        }
        let bytes: u64 = due
            .iter()
            .filter(|entry| matches!(entry.candidate.kind, areas::CandidateKind::Conversation(_)))
            .map(|entry| entry.bytes)
            .sum();
        let (last, failed) = lock(&self.report)
            .get(Area::AgentConversations.as_str())
            .map_or((None, false), |report| {
                (report.last_reference_scan_at, report.reference_scan_failed)
            });
        let wait = if failed {
            REFERENCE_SCAN_RETRY
        } else {
            REFERENCE_SCAN_EVERY
        };
        // A clock set back must not put the scan off.
        let since = last.and_then(|at| unix(now).checked_sub(at));
        let soon = since.is_some_and(|since| since < wait.as_secs());
        let named = if !asked && failed && soon {
            Err(UNREADABLE)
        } else if !asked && (soon || bytes < REFERENCE_SCAN_MIN_BYTES) {
            Err("reference_scan_not_due")
        } else {
            let profiles = areas::profiles(&self.data_dir);
            refs::mentioned(&self.data_dir, &profiles, &ids, stop)
                .inspect(|_| scan.at = Some(unix(now)))
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        return "out_of_time";
                    }
                    scan.at = Some(unix(now));
                    scan.failed = true;
                    tracing::warn!(%error, "provider conversations not checked; all are kept");
                    UNREADABLE
                })
        };
        let mut touched_ids: HashSet<String> = HashSet::new();
        let named = named.and_then(|names| {
            // The look can take many minutes. Re-read open files and live thread cards:
            // - If we cannot read either, fail closed on all unnamed conversations.
            // - If any `due` conversation newly appeared in `threads.conversations` (e.g. a
            //   thread was restored from `deleted-threads/` mid-scan, which could also bring back
            //   retired sessions in disjoint families), fail closed on all unnamed conversations.
            // - If only specific conversations became open or locked meanwhile, exclude ONLY their
            //   connected family(ies) so disjoint untouched idle conversations still reclaim safely.
            scan.open = (self.in_use)();
            scan.open_at = Some(Instant::now());
            let Some(open) = scan.open.as_ref() else {
                scan.at = None;
                return Err("cannot_tell_what_is_in_use");
            };
            let threads = match self.context.get() {
                Some(context) => match context() {
                    Some(t) => Some(t),
                    None => {
                        scan.at = None;
                        return Err("used_meanwhile");
                    }
                },
                None => None,
            };
            for entry in &due {
                let areas::CandidateKind::Conversation(id) = &entry.candidate.kind else {
                    continue;
                };
                if threads
                    .as_ref()
                    .is_some_and(|t| areas::has_conversation(t, id))
                {
                    scan.at = None;
                    return Err("used_meanwhile");
                }
                if entry.is_open(open) || entry.candidate.is_locked_now() {
                    touched_ids.insert(id.clone());
                }
            }
            Ok(names)
        });
        let mut families: HashMap<String, usize> = HashMap::new();
        let mut tainted_ids: HashSet<String> = touched_ids.clone();
        let mut excluded_by_touch: u64 = 0;
        if let Ok(names) = &named {
            scan.still_named = Some(Vec::new());
            for (at, family) in names.families.iter().enumerate() {
                if family.iter().any(|id| touched_ids.contains(id)) {
                    excluded_by_touch += 1;
                    tainted_ids.extend(family.iter().cloned());
                } else {
                    families.extend(family.iter().map(|id| (id.clone(), at)));
                }
            }
        }
        // Only discard `scan.at` when concurrent open/lock actually blocked every removable family.
        if excluded_by_touch > 0 && families.is_empty() {
            scan.at = None;
        }
        let mut out: Vec<Found> = Vec::new();
        let mut place: HashMap<usize, usize> = HashMap::new();
        for entry in due {
            let areas::CandidateKind::Conversation(id) = &entry.candidate.kind else {
                out.push(entry);
                continue;
            };
            let why = match (&named, families.get(id)) {
                (Ok(_), Some(family)) => {
                    match place.get(family) {
                        Some(at) => out[*at].join(entry),
                        None => {
                            place.insert(*family, out.len());
                            out.push(entry);
                        }
                    }
                    continue;
                }
                (Ok(_), None) if tainted_ids.contains(id) => "used_meanwhile",
                (Ok(_), None) => {
                    scan.still_named_bytes += entry.bytes;
                    if let Some(names) = &mut scan.still_named {
                        names.extend(entry.conversation());
                    }
                    "still_named"
                }
                (Err(why), _) => why,
            };
            *skipped.entry(why.to_owned()).or_default() += 1;
            if why == "reference_scan_not_due" {
                scan.deferred += 1;
            } else if why != "still_named" {
                scan.unknown += 1;
            }
        }
        out
    }
}

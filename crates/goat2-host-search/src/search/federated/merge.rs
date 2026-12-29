//! Deterministic deduplication, ranking, and warning aggregation for federated thread search.

use std::collections::HashMap;

use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::{
    THREAD_SEARCH_HOSTS_MAX, ThreadSearchSource, UnavailableSearchHost, UnavailableSearchHostReason,
};

use super::super::rules::MATCH_SCAN_LIMIT;
use super::super::{Progress, SearchMatch, SearchRequest, SearchResults, parse_us};
use super::{
    FederatedSearchOutcome, PeerDescriptor, PeerSearchError, PeerSearchOutput, PeerSearchWarning,
};

#[derive(Debug, Clone)]
struct Candidate {
    hit: SearchMatch,
    is_local: bool,
    source_id: String,
    relevance: u8,
    source_subtier: u8,
    updated_us: i64,
}

fn relevance_tier(query: &str, m: &SearchMatch) -> u8 {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return 0;
    }
    let title = m.title.trim().to_ascii_lowercase();
    if title == q {
        3
    } else if title.starts_with(&q) {
        2
    } else if title.contains(&q) || m.source == ThreadSearchSource::Title {
        1
    } else {
        0
    }
}

fn source_subtier(source: &ThreadSearchSource) -> u8 {
    match source {
        ThreadSearchSource::Title => 2,
        ThreadSearchSource::User => 1,
        ThreadSearchSource::Assistant | ThreadSearchSource::Unknown(_) => 0,
    }
}

fn make_candidate(query: &str, hit: SearchMatch, is_local: bool, source_id: String) -> Candidate {
    let relevance = relevance_tier(query, &hit);
    let subtier = source_subtier(&hit.source);
    let updated_us = parse_us(&hit.updated_at).unwrap_or(i64::MIN);
    Candidate {
        hit,
        is_local,
        source_id,
        relevance,
        source_subtier: subtier,
        updated_us,
    }
}

/// Chooses the better candidate when two hosts report the same `thread_id`:
/// freshest `updated_at` wins, then higher relevance tier, then higher source subtier, then local
/// over remote, then lexicographically smaller `source_id` for total determinism.
fn dedup_better(a: &Candidate, b: &Candidate) -> bool {
    let key_a = (
        a.updated_us,
        a.hit.updated_at.as_str(),
        a.relevance,
        a.source_subtier,
        a.is_local,
        std::cmp::Reverse(a.source_id.as_str()),
    );
    let key_b = (
        b.updated_us,
        b.hit.updated_at.as_str(),
        b.relevance,
        b.source_subtier,
        b.is_local,
        std::cmp::Reverse(b.source_id.as_str()),
    );
    key_a > key_b
}

/// Deterministic ranking across distinct threads:
/// exact title match / relevance boost descending, newest `updated_at` descending, source subtier
/// descending, and stable `thread_id` ascending tie-breaker.
fn compare_ranked(a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
    b.relevance
        .cmp(&a.relevance)
        .then_with(|| b.updated_us.cmp(&a.updated_us))
        .then_with(|| b.hit.updated_at.cmp(&a.hit.updated_at))
        .then_with(|| b.source_subtier.cmp(&a.source_subtier))
        .then_with(|| a.hit.thread_id.as_str().cmp(b.hit.thread_id.as_str()))
}

fn insert_candidate(
    dedup: &mut HashMap<String, Candidate>,
    query: &str,
    hit: SearchMatch,
    is_local: bool,
    source_id: String,
) {
    let key = hit.thread_id.as_str().to_owned();
    let cand = make_candidate(query, hit, is_local, source_id);
    if dedup
        .get(&key)
        .is_none_or(|existing| dedup_better(&cand, existing))
    {
        dedup.insert(key, cand);
    }
}

pub(super) fn merge_federated_results(
    req: &SearchRequest,
    local: SearchResults,
    peer_results: Vec<(PeerDescriptor, Result<PeerSearchOutput, PeerSearchError>)>,
) -> FederatedSearchOutcome {
    let mut warnings = Vec::new();
    let mut unavailable_hosts = Vec::new();
    let mut peer_truncated = false;
    let mut index_complete = local.index_complete;
    let mut progress_indexed = 0usize;
    let mut progress_total = 0usize;
    let mut has_progress = false;

    if let Some(p) = local.progress {
        has_progress = true;
        progress_indexed = progress_indexed.saturating_add(p.indexed);
        progress_total = progress_total.saturating_add(p.total);
    }

    let local_matches: Vec<SearchMatch> = local
        .matches
        .into_iter()
        .map(|mut hit| {
            hit.host = None;
            hit.host_name = None;
            hit
        })
        .collect();

    let mut peer_hits: Vec<(String, SearchMatch)> = Vec::new();
    for (peer, result) in peer_results {
        match result {
            Ok(output) => {
                if output.results.truncated || output.results.total > output.results.matches.len() {
                    peer_truncated = true;
                }
                if !output.results.index_complete {
                    index_complete = false;
                }
                if let Some(p) = output.results.progress {
                    has_progress = true;
                    progress_indexed = progress_indexed.saturating_add(p.indexed);
                    progress_total = progress_total.saturating_add(p.total);
                }
                let host_name = output
                    .host_name
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty())
                    .or_else(|| {
                        (!peer.name.trim().is_empty()).then(|| peer.name.trim().to_owned())
                    });
                let host_id = if !output.device_id.is_empty() {
                    output.device_id
                } else {
                    output.peer_id
                };
                for mut hit in output.results.matches {
                    if let Some(allowed) = &req.kinds
                        && let Some(kind) = &hit.kind
                        && !allowed.contains(kind)
                    {
                        continue;
                    }
                    if req.exclude_side_chats && hit.side_chat == Some(true) {
                        continue;
                    }
                    hit.host = Some(host_id.clone());
                    hit.host_name = host_name.clone();
                    peer_hits.push((host_id.clone(), hit));
                }
            }
            Err(err) => {
                // An older peer that does not advertise search_threads/1 should not degrade local
                // index completeness; surface it via peer_warnings instead.
                if err != PeerSearchError::Unsupported {
                    index_complete = false;
                }
                let unavailable_reason = match &err {
                    PeerSearchError::Timeout => Some(UnavailableSearchHostReason::TimedOut),
                    PeerSearchError::Unavailable(_) | PeerSearchError::IdentityMismatch => {
                        Some(UnavailableSearchHostReason::Offline)
                    }
                    PeerSearchError::Unsupported => None,
                };
                if let Some(reason) = unavailable_reason {
                    let host = if !peer.device_id.is_empty() {
                        peer.device_id.clone()
                    } else {
                        peer.peer_id.clone()
                    };
                    let trimmed = peer.name.trim();
                    let raw_name = if trimmed.is_empty() {
                        host.as_str()
                    } else {
                        trimmed
                    };
                    let name: String = raw_name.chars().take(CARD_TITLE_MAX_CHARS).collect();
                    if !host.trim().is_empty() {
                        unavailable_hosts.push(UnavailableSearchHost { host, name, reason });
                    }
                }
                warnings.push(PeerSearchWarning {
                    peer_id: peer.peer_id,
                    device_id: peer.device_id,
                    reason: err.to_string(),
                });
            }
        }
    }

    // Keep warnings and unavailable hosts deterministically ordered.
    warnings.sort_by(|a, b| {
        a.device_id
            .cmp(&b.device_id)
            .then_with(|| a.peer_id.cmp(&b.peer_id))
    });
    unavailable_hosts.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.name.cmp(&b.name)));
    unavailable_hosts.dedup_by(|a, b| a.host == b.host);
    unavailable_hosts.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.host.cmp(&b.host)));
    unavailable_hosts.truncate(THREAD_SEARCH_HOSTS_MAX);
    let peer_warnings: Vec<String> = warnings
        .iter()
        .map(|w| format!("{}: {}", w.device_id, w.reason))
        .collect();

    let limit = req.limit.max(1);
    let progress = (!index_complete && has_progress).then_some(Progress {
        indexed: progress_indexed,
        total: progress_total,
    });

    // When no peer returned any hits (all peers empty, skipped/unsupported, or timed out),
    // preserve the exact local hit ordering instead of re-sorting local results by relevance tier.
    if peer_hits.is_empty() {
        let total = local.total;
        let matches: Vec<SearchMatch> = local_matches
            .into_iter()
            .skip(req.offset)
            .take(limit)
            .collect();
        let next_offset = (req.offset.saturating_add(limit) < total).then_some(req.offset + limit);
        return FederatedSearchOutcome {
            results: SearchResults {
                matches,
                total,
                truncated: local.truncated || peer_truncated,
                next_offset,
                index_complete,
                progress,
                peer_warnings,
                unavailable_hosts,
                local_only: false,
            },
            warnings,
        };
    }

    let mut truncated = local.truncated || local.total > local_matches.len() || peer_truncated;
    let mut dedup: HashMap<String, Candidate> = HashMap::new();
    for hit in local_matches {
        insert_candidate(&mut dedup, &req.query, hit, true, String::new());
    }
    for (host_id, hit) in peer_hits {
        insert_candidate(&mut dedup, &req.query, hit, false, host_id);
    }

    let mut ranked: Vec<Candidate> = dedup.into_values().collect();
    ranked.sort_by(compare_ranked);

    if ranked.len() > MATCH_SCAN_LIMIT {
        truncated = true;
        ranked.truncate(MATCH_SCAN_LIMIT);
    }

    let total = ranked.len();
    let matches: Vec<SearchMatch> = ranked
        .into_iter()
        .skip(req.offset)
        .take(limit)
        .map(|c| c.hit)
        .collect();
    let next_offset = (req.offset.saturating_add(limit) < total).then_some(req.offset + limit);

    FederatedSearchOutcome {
        results: SearchResults {
            matches,
            total,
            truncated,
            next_offset,
            index_complete,
            progress,
            peer_warnings,
            unavailable_hosts,
            local_only: false,
        },
        warnings,
    }
}

//! Fail-closed automatic `host` resolution for omitted `host` on `thread.*` calls targeting a
//! remote child launched by the caller thread.

use goat2_contracts::ThreadId;
use goat2_host_peer::framing::DispatchedThread;

use crate::api::{ErrorCode, SurfaceResult};

/// Resolves an omitted `host` for `target_thread_id` from the caller's own dispatched remote
/// launch bindings:
/// - If `is_local_thread` is true or `target_thread_id == caller_thread_id`, returns `Ok(None)`
///   so local threads always win.
/// - Scans `dispatched` strictly for `origin_thread_id == caller_thread_id` and
///   `remote_thread_id == Some(target_thread_id)`, deduplicating by `remote_peer_node_id`.
/// - Returns `Ok(Some(peer_node_id))` when exactly one peer matches, `Ok(None)` when none match
///   (caller falls through to local fail-closed lookup), and `Err(ambiguous_host)` when the same
///   `threadId` is bound across multiple distinct peers.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP dispatch error type across remote_dispatch
pub fn auto_resolve_dispatched_peer<'a, I>(
    caller_thread_id: &ThreadId,
    target_thread_id: &ThreadId,
    is_local_thread: bool,
    dispatched: I,
) -> Result<Option<String>, SurfaceResult>
where
    I: IntoIterator<Item = &'a DispatchedThread>,
{
    if is_local_thread || target_thread_id == caller_thread_id {
        return Ok(None);
    }
    let mut matched: Option<&str> = None;
    for entry in dispatched {
        if &entry.origin_thread_id != caller_thread_id {
            continue;
        }
        if entry.remote_thread_id.as_ref() != Some(target_thread_id) {
            continue;
        }
        let peer = entry.remote_peer_node_id.as_str();
        match matched {
            None => matched = Some(peer),
            Some(existing) if existing == peer => {}
            Some(_) => {
                return Err(SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "This threadId matches remote launches on multiple hosts; pass host explicitly.",
                    false,
                ));
            }
        }
    }
    Ok(matched.map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ReportDeliveryMode;
    use goat2_host_peer::rpc::RemoteWorkKind;

    fn binding(origin: &str, peer: &str, remote_tid: Option<&str>, corr: &str) -> DispatchedThread {
        DispatchedThread {
            correlation_id: corr.into(),
            origin_thread_id: ThreadId::new(origin),
            remote_peer_node_id: peer.into(),
            remote_peer_name: format!("name-{peer}"),
            remote_thread_id: remote_tid.map(ThreadId::new),
            remote_device_id: None,
            work_kind: RemoteWorkKind::Launch,
            notify_on_completion: true,
            report_delivery: ReportDeliveryMode::Wake,
            created_at: "2026-12-20T00:00:00Z".into(),
        }
    }

    #[test]
    fn resolves_unique_own_child_and_deduplicates_retries_on_same_peer() {
        let rows = vec![
            binding("caller", "peer-a", Some("thr_child"), "c1"),
            binding("caller", "peer-a", Some("thr_child"), "c2"),
            binding("other", "peer-b", Some("thr_child"), "c3"),
        ];
        let got = auto_resolve_dispatched_peer(
            &ThreadId::new("caller"),
            &ThreadId::new("thr_child"),
            false,
            &rows,
        )
        .unwrap();
        assert_eq!(got.as_deref(), Some("peer-a"));
    }

    #[test]
    fn fails_closed_when_same_thread_id_matches_multiple_distinct_peers() {
        let rows = vec![
            binding("caller", "peer-a", Some("thr_dup"), "c1"),
            binding("caller", "peer-b", Some("thr_dup"), "c2"),
        ];
        let err = auto_resolve_dispatched_peer(
            &ThreadId::new("caller"),
            &ThreadId::new("thr_dup"),
            false,
            &rows,
        )
        .unwrap_err();
        match err {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "ambiguous_host"),
            other => panic!("expected ambiguous_host error, got {other:?}"),
        }
    }

    #[test]
    fn local_thread_self_and_other_callers_never_auto_route() {
        let rows = vec![binding("other", "peer-a", Some("thr_remote"), "c1")];
        // Other caller cannot hijack
        assert_eq!(
            auto_resolve_dispatched_peer(
                &ThreadId::new("caller"),
                &ThreadId::new("thr_remote"),
                false,
                &rows
            )
            .unwrap(),
            None
        );
        // Local card always wins
        let own = vec![binding("caller", "peer-a", Some("thr_local"), "c2")];
        assert_eq!(
            auto_resolve_dispatched_peer(
                &ThreadId::new("caller"),
                &ThreadId::new("thr_local"),
                true,
                &own
            )
            .unwrap(),
            None
        );
        // Self always stays local
        let self_row = vec![binding("caller", "peer-a", Some("caller"), "c3")];
        assert_eq!(
            auto_resolve_dispatched_peer(
                &ThreadId::new("caller"),
                &ThreadId::new("caller"),
                false,
                &self_row
            )
            .unwrap(),
            None
        );
    }
}

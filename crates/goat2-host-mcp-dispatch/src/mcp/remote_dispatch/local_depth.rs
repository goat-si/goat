//! Local launch depth is independent of notification links and peer dispatch.
use super::*;

const MAX_DEPTH: u8 = 5;
const MAX_DEPTH_ENTRIES: usize = 16_384;

fn parent(card: &ThreadCard) -> Option<ThreadId> {
    if let Some(link) = &card.parent {
        return Some(link.thread_id.clone());
    }
    let launch = card.launched_by.as_ref()?;
    launch
        .environment_id
        .is_none()
        .then(|| ThreadId::new(launch.thread_id.as_str()))
}

/// Walk at most four local edges. A peer owns its own ancestry. A detached
/// or independent launch keeps its creation depth even without a parent.
pub(crate) fn child_depth(host: &Host, caller: &ThreadCard) -> Option<u8> {
    let mut depth = 1u8;
    let mut root = caller.id.clone();
    let mut next = parent(caller);
    while let Some(id) = next {
        if depth >= MAX_DEPTH {
            return None;
        }
        depth += 1;
        next = parent(&host.store().card(&id)?);
        root = id;
    }
    let dispatch = host.mesh_state().remote_dispatch();
    let state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
    let base = state
        .persisted
        .local_launch_depths
        .get(root.as_str())
        .copied()
        .unwrap_or(0);
    depth.checked_add(base).filter(|d| *d <= MAX_DEPTH)
}

pub(crate) fn refusal() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "nesting_depth_exceeded",
        format!("Local thread ancestry is incomplete or exceeds the maximum depth of {MAX_DEPTH}."),
        false,
    )
}

/// Reserve before the card becomes visible. A failed creation leaves at
/// most a stale numeric entry, pruned with deleted cards on later launches.
pub(crate) struct Reservation<'a> {
    host: &'a Host,
    id: ThreadId,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut state = self
            .host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state
            .persisted
            .creating_local_launches
            .remove(self.id.as_str());
    }
}

pub(crate) fn reserve<'a>(
    host: &'a Host,
    id: &ThreadId,
    depth: u8,
) -> Result<Reservation<'a>, Box<SurfaceResult>> {
    let dispatch = host.mesh_state().remote_dispatch();
    let mut state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
    let ledger = &mut state.persisted;
    // Prune periodically, not on the common path. Never evict a live
    // thread to make space: that would reset its depth.
    let count = ledger.local_launch_depths.len();
    if count >= MAX_DEPTH_ENTRIES || (count > 0 && count.is_multiple_of(1024)) {
        ledger.local_launch_depths.retain(|key, _| {
            ledger.creating_local_launches.contains(key)
                || host
                    .store()
                    .thread_incarnation(&ThreadId::new(key.as_str()))
                    .is_some()
                || host.store().card(&ThreadId::new(key.as_str())).is_some()
        });
    }
    if ledger.local_launch_depths.len() >= MAX_DEPTH_ENTRIES {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "child_budget",
            "Local launch depth history is full. Remove unused threads before launching more.",
            false,
        )));
    }
    let key = id.as_str().to_owned();
    ledger.local_launch_depths.insert(key.clone(), depth);
    if dispatch.persist_checked(ledger).is_err() {
        ledger.local_launch_depths.remove(&key);
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "Could not record local launch depth. No thread was created.",
            true,
        )));
    }
    ledger.creating_local_launches.insert(key);
    Ok(Reservation {
        host,
        id: id.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pruning_keeps_live_and_in_flight_launches() {
        let (host, dir) = crate::core::bot_work_kind_tests::make_host().await;
        let caller =
            crate::core::bot_work_kind_tests::person_caller(&host, dir.path(), "live", false);
        let pending = ThreadId::new("pending");
        let _reservation = reserve(&host, &pending, 3).unwrap();
        let dispatch = host.mesh_state().remote_dispatch();
        {
            let mut guard = dispatch.state.lock().unwrap();
            let depths = &mut guard.persisted.local_launch_depths;
            depths.insert(caller.thread_id.as_str().into(), 2);
            for index in 2..1024 {
                depths.insert(format!("gone-{index}"), 1);
            }
        }
        let _other = reserve(&host, &ThreadId::new("next"), 4).unwrap();
        let state = dispatch.state.lock().unwrap();
        let depths = &state.persisted.local_launch_depths;
        assert_eq!(depths.len(), 3);
        assert_eq!(depths[caller.thread_id.as_str()], 2);
        assert_eq!(depths["pending"], 3);
        assert_eq!(depths["next"], 4);
    }
}

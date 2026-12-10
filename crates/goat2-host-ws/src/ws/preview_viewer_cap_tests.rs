use super::*;

#[test]
fn host_preview_slots_stop_at_the_cap_and_free_on_drop() {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let held: Vec<_> = (0..3)
        .map(|_| PreviewHostSlot::acquire_from(&COUNTER, 3).expect("under the cap"))
        .collect();
    assert!(
        PreviewHostSlot::acquire_from(&COUNTER, 3).is_none(),
        "fourth viewer refused"
    );
    drop(held);
    assert_eq!(COUNTER.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(PreviewHostSlot::acquire_from(&COUNTER, 3).is_some());
}

#[test]
fn connection_preview_room_counts_every_surface() {
    let counts: PreviewSubCounts = Arc::default();
    assert!(preview_connection_has_room(&counts));
    counts.lock().unwrap().insert(
        (
            ThreadId::new("t-1"),
            goat2_contracts::PreviewFrameSurface::Browser,
        ),
        MAX_PREVIEW_SUBS_PER_CONNECTION - 1,
    );
    assert!(preview_connection_has_room(&counts));
    counts.lock().unwrap().insert(
        (
            ThreadId::new("t-2"),
            goat2_contracts::PreviewFrameSurface::Desktop,
        ),
        1,
    );
    assert!(!preview_connection_has_room(&counts));
}

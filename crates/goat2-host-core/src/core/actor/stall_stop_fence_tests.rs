use super::*;

#[test]
fn synthetic_actor_run_state_must_still_match_after_screen_fence() {
    let old = RunId::new("old");
    let replacement = RunId::new("replacement");
    assert!(stop_fence_matches(Some(&old), Some(&old)));
    assert!(!stop_fence_matches(Some(&old), None));
    assert!(!stop_fence_matches(Some(&old), Some(&replacement)));
    assert!(stop_fence_matches(None, Some(&replacement)));
}

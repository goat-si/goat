//! B-13: the typed "model refused before anything ran" decline reason.

use goat2_engine_api::{MODEL_REFUSED_PREFIX, is_model_refused, is_send_refused, model_refused};

#[test]
fn only_a_built_model_refusal_reads_as_one() {
    let reason = model_refused("claude-haiku-4 is not on this plan");
    assert!(reason.starts_with(MODEL_REFUSED_PREFIX));
    assert!(is_model_refused(&reason));
    assert!(!is_send_refused(&reason));
    for other in [
        "",
        "the engine is restarting",
        "model claude-haiku-4 is not available",
        "refused: model refused before anything ran: x",
    ] {
        assert!(!is_model_refused(other), "{other}");
    }
}

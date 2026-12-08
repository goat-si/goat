/// Final review of c36434a8a6, finding 5: the ACP registry's discovery and sign-out end on
/// their own (with v1's messages, sign_in.rs) before the host gives up on the call.
#[test]
fn registry_sign_in_steps_end_before_the_host_deadlines() {
    use goat2_engine_acp::sign_in::{DISCOVERY_TIMEOUT, SIGN_OUT_TIMEOUT};
    let ends_first = [
        (DISCOVERY_TIMEOUT, super::PROBE_DEADLINE),
        (DISCOVERY_TIMEOUT, super::auth::DRIVER_CALL_DEADLINE),
        (SIGN_OUT_TIMEOUT, super::auth::DRIVER_CALL_DEADLINE),
    ];
    for (step, host) in ends_first {
        assert!(step < host, "{step:?} must end before {host:?}");
    }
}

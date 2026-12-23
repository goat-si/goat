//! The slot's health watchdog: probes the sidecar's health endpoint every heartbeat interval,
//! keeps the slot state in step with SSE and probe freshness, and halts the slot when the
//! sidecar refuses its credentials.

use std::sync::{Arc, PoisonError};
use std::time::Instant;

use goat2_contracts::sidecar::SidecarSlotState;
use tokio::sync::watch;

use super::{SlotShared, now_epoch_ms, wait_for_shutdown};
use crate::sidecar::{SidecarError, redact_sidecar_message};

pub(super) async fn run_watchdog_loop(shared: Arc<SlotShared>, mut halt_rx: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(shared.config.heartbeat_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            _ = ticker.tick() => {}
        }

        {
            let guard = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.is_terminal() {
                break;
            }
        }

        let probe_result = tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut halt_rx) => break,
            res = shared.client.health_check() => res,
        };

        let now_inst = Instant::now();
        let now_ms = now_epoch_ms();
        let heartbeat_timeout = shared.config.heartbeat_timeout;

        match probe_result {
            Ok(payload) if is_healthy_status(&payload.status) => {
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(true);
                    st.last_health_ok = Some(now_inst);
                    st.last_heartbeat_ms = Some(now_ms);
                    if st.sse_is_fresh(now_inst, heartbeat_timeout) {
                        st.state = SidecarSlotState::Healthy;
                        st.healthy = true;
                        st.consecutive_failures = 0;
                        st.last_error = None;
                    } else {
                        st.healthy = false;
                        if st.sse_connected {
                            st.state = SidecarSlotState::Degraded;
                            if st.last_error.is_none() {
                                st.last_error = Some("SSE stream idle timeout".to_owned());
                            }
                        } else if st.state != SidecarSlotState::Starting {
                            st.state = SidecarSlotState::Disconnected;
                        }
                    }
                });
            }
            Ok(payload) => {
                let detail = redact_sidecar_message(
                    &format!("sidecar health reported status '{}'", payload.status),
                    Some(&shared.config.bearer_token),
                );
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(false);
                    st.healthy = false;
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.last_error = Some(detail);
                    st.state = if st.sse_connected {
                        SidecarSlotState::Degraded
                    } else {
                        SidecarSlotState::Disconnected
                    };
                });
            }
            Err(err) => {
                let is_auth_failure = matches!(err, SidecarError::Unauthorized { .. });
                let redacted = shared.redact_error(&err);
                shared.update_state(|st| {
                    if st.is_terminal() {
                        return;
                    }
                    st.health_probe_ok = Some(false);
                    st.healthy = false;
                    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    st.last_error = Some(redacted);
                    if is_auth_failure {
                        st.state = SidecarSlotState::Failed;
                        st.sse_connected = false;
                    } else if st.sse_connected {
                        st.state = SidecarSlotState::Degraded;
                    } else {
                        st.state = SidecarSlotState::Disconnected;
                    }
                });
                if is_auth_failure {
                    let _ = shared.halt_tx.send(true);
                    break;
                }
            }
        }

        // Enforce SSE and health-probe freshness independently (never conflate via max).
        shared.update_state(|st| {
            if st.is_terminal() {
                return;
            }
            let sse_stale = st
                .last_sse_activity
                .is_some_and(|last| now_inst.saturating_duration_since(last) > heartbeat_timeout);
            let health_stale = st.health_probe_ok == Some(true)
                && st.last_health_ok.is_some_and(|last| {
                    now_inst.saturating_duration_since(last) > heartbeat_timeout
                });

            if !st.sse_is_fresh(now_inst, heartbeat_timeout)
                || !st.health_is_fresh(now_inst, heartbeat_timeout)
            {
                st.healthy = false;
                if st.state != SidecarSlotState::Starting {
                    st.state = if st.sse_connected {
                        SidecarSlotState::Degraded
                    } else {
                        SidecarSlotState::Disconnected
                    };
                }
                if st.last_error.is_none() {
                    if sse_stale {
                        st.last_error = Some("SSE stream idle timeout".to_owned());
                    } else if health_stale {
                        st.last_error = Some("sidecar health probe timed out".to_owned());
                    }
                }
            }
        });
    }
}

fn is_healthy_status(status: &str) -> bool {
    let normalized = status.trim();
    normalized.eq_ignore_ascii_case("ok")
        || normalized.eq_ignore_ascii_case("healthy")
        || normalized.eq_ignore_ascii_case("ready")
}

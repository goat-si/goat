//! Retry only a lost core. A bad address, an ownership change or a protocol error is final.
use std::time::Duration;

use super::super::{HcError, TerminalError};

pub(super) fn transient(error: &TerminalError) -> bool {
    match error {
        TerminalError::Core(HcError::Closed | HcError::Unavailable(_)) => true,
        TerminalError::Core(HcError::Rpc { kind, .. }) => kind == "unavailable",
        _ => false,
    }
}

fn delay(attempt: u32, subscription: &str) -> Option<Duration> {
    if attempt >= 6 {
        return None;
    }
    let base = (250_u64 << attempt).min(2800);
    let jitter = subscription.bytes().fold(u64::from(attempt), |n, b| {
        n.wrapping_mul(31).wrapping_add(u64::from(b))
    }) % 100;
    Some(Duration::from_millis(base + jitter))
}

pub(super) async fn wait(attempt: &mut u32, subscription: &str) -> bool {
    let Some(mut duration) = delay(*attempt, subscription) else {
        return false;
    };
    *attempt += 1;
    if cfg!(any(test, feature = "test-support")) {
        duration /= 100;
    }
    tokio::time::sleep(duration).await;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_budget_covers_a_multi_second_outage_and_stops() {
        let delays: Vec<_> = (0..7).filter_map(|n| delay(n, "view-b")).collect();
        assert_eq!(delays.len(), 6);
        let total: Duration = delays.iter().sum();
        assert!((Duration::from_secs(9)..Duration::from_secs(10)).contains(&total));
        assert!(delays.iter().all(|d| *d < Duration::from_secs(3)));
        assert!(!transient(&TerminalError::Core(HcError::PermissionDenied(
            "refused".into()
        ))));
        assert!(!transient(&TerminalError::NotOwned("t1".into())));
    }
}

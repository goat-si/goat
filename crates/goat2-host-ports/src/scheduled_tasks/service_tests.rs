use std::time::Duration;

use super::*;
use crate::scheduled_tasks::guards::{ActiveRunGuard, MAX_TICK_SLEEP, next_tick_backoff};

mod memory_origin_tests {
    use super::*;

    #[test]
    fn internal_result_mark_survives_a_missed_start_and_expires_with_the_firing() {
        let service = ScheduledTaskService::in_memory(None).unwrap();
        let thread = ThreadId::new("thread");
        let guard = ActiveRunGuard::register(
            &service.active_runs,
            "task".into(),
            "firing".into(),
            thread.clone(),
            false,
            false,
        );
        let run = RunId::new("internal");
        service.withhold_bot_result(&thread, &run);
        guard.set_run_id(&run);
        assert!(service.bot_result_withheld("firing", &run));
        assert!(!service.bot_result_withheld("firing", &RunId::new("next")));
        drop(guard);
        assert!(!service.bot_result_withheld("firing", &run));
    }

    #[test]
    fn memory_webhook_origin_matches_only_the_firing_input() {
        let service = ScheduledTaskService::in_memory(None).unwrap();
        let thread = ThreadId::new("thread");
        let guard = ActiveRunGuard::register(
            &service.active_runs,
            "task".into(),
            "firing".into(),
            thread.clone(),
            false,
            true,
        );
        guard.set_input_and_run(&InputId::new("webhook"), None);
        assert!(service.memory_is_webhook_input(&thread, &[InputId::new("webhook")]));
        assert!(!service.memory_is_webhook_input(&thread, &[InputId::new("other")]));
    }
}

mod backoff_tests {
    use super::*;

    #[test]
    fn next_tick_backoff_doubles_and_caps_at_max_tick_sleep() {
        let mut backoff = None;
        let expected = [
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            MAX_TICK_SLEEP,
            MAX_TICK_SLEEP,
        ];
        for want in expected {
            let next = next_tick_backoff(backoff);
            assert_eq!(next, want);
            backoff = Some(next);
        }
    }

    #[test]
    fn hub_claim_backoff_waits_15_30_then_60_seconds_and_a_seal_resets_it() {
        use crate::scheduled_tasks::guards::HubClaimBackoff;
        let mut backoff = HubClaimBackoff::default();
        assert!(!backoff.blocked(0));
        let mut now = 0;
        for wait in [15_000, 30_000, 60_000, 60_000] {
            backoff.record(now, false);
            assert!(backoff.blocked(now + wait - 1), "blocked before {wait} ms");
            assert!(!backoff.blocked(now + wait), "free after {wait} ms");
            now += wait;
        }
        // A clock that moved back by more than a full wait never stalls the ticker.
        assert!(!backoff.blocked(now - 2 * 60_000));
        backoff.record(now, true);
        assert_eq!(backoff, HubClaimBackoff::default());
        backoff.record(now, false);
        assert!(
            !backoff.blocked(now + 15_000),
            "a seal restarted the schedule"
        );
    }
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(
        dir.path(),
        "scheduled-tasks.sqlite",
        |dir| {
            crate::scheduled_tasks::store::ScheduleStore::open(dir).unwrap();
        },
    );
}

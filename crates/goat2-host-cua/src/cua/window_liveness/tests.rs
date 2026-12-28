use std::cell::Cell;

use super::*;

/// Probes that answer at once, one of "answers" each, the last one again and again.
fn refused(patience: Duration, answers: &[Answer]) -> (bool, usize) {
    let asked = Cell::new(0);
    let refused = stays_silent(patience, |wait| {
        assert!(wait <= PROBE);
        let answer = answers[asked.get().min(answers.len() - 1)];
        asked.set(asked.get() + 1);
        answer
    });
    (refused, asked.get())
}

#[test]
fn only_a_window_that_stays_silent_is_refused() {
    use Answer::{Answered, Hung, Silent, Unknown};
    assert_eq!(refused(REFUSE_AFTER, &[Answered]), (false, 1));
    assert_eq!(refused(REFUSE_AFTER, &[Unknown]), (false, 1));
    assert_eq!(refused(REFUSE_AFTER, &[Hung]), (true, 1));
    // Busy for a moment.
    assert_eq!(refused(REFUSE_AFTER, &[Silent, Answered]), (false, 2));
    // Two whole waits and what is left of the third, also when a probe gives up early.
    let started = Instant::now();
    let (silent, asked) = refused(Duration::from_millis(600), &[Silent]);
    assert!(silent);
    assert!((1..=3).contains(&asked), "{asked}");
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[test]
fn calls_that_do_not_touch_the_app_are_not_probed() {
    let call = |tool: &str, expect: Value| {
        target_of(tool, &json!({"pid": 1, "window_id": 7, "expect": expect}))
    };
    let window = json!([{"window": {"exists": false}}]);
    let element = json!([{"element": {"exists": true}}]);
    assert_eq!(call("click", Value::Null), Some(7));
    assert_eq!(call("get_window_state", Value::Null), Some(7));
    assert_eq!(call("verify_state", element), Some(7));
    assert_eq!(call("verify_state", json!([])), Some(7));
    assert_eq!(call("verify_state", window), None);
    assert_eq!(call("zoom", Value::Null), None);
    assert_eq!(target_of("list_windows", &json!({"pid": 1})), None);
    // How inputs name their window.
    let target = json!({"target": {"kind": "window", "pid": 1, "window_id": 7}, "key": "a"});
    assert_eq!(target_of("press_key", &target), Some(7));
    let screen = json!({"target": {"kind": "desktop"}});
    assert_eq!(target_of("click", &screen), None);
}

/// The agent gets a typed error that says nothing happened, and the driver is not taken for stuck.
#[test]
fn the_refusal_reads_as_a_typed_error() {
    let args = json!({"pid": 1, "window_id": 7});
    for tool in ["get_window_state", "click"] {
        let error =
            crate::cua::desktop::driver_replies::driver_error(&refusal(), Some(tool), Some(&args))
                .unwrap();
        assert_eq!(error.code, NOT_RESPONDING);
        assert_eq!(error.detail.as_deref(), Some(NOT_RESPONDING));
        assert_eq!(error.refused, Some("targetRefused"));
        assert_eq!(error.effective_recovery_action().as_str(), "retry");
        assert!(!error.effect_started);
        let shown = crate::cua::engine::app_error(&error);
        assert_eq!(shown.code(), NOT_RESPONDING);
        assert!(
            shown.message().contains("not responding"),
            "{}",
            shown.message()
        );
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::cua::window_liveness::test_window::{Answers, TestWindow};

    async fn asked(window_id: u64, seconds: u64) -> (bool, Duration) {
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
        (is_hung(window_id, deadline).await, started.elapsed())
    }

    #[tokio::test]
    async fn a_window_that_answers_passes_at_once() {
        let window = TestWindow::open(Answers::Always);
        let (hung, took) = asked(window.id, 30).await;
        assert!(!hung);
        assert!(took < REFUSE_AFTER, "{took:?}");
    }

    #[tokio::test]
    async fn a_window_whose_thread_is_stuck_is_refused_after_two_seconds() {
        let window = TestWindow::open(Answers::Never);
        let (hung, took) = asked(window.id, 30).await;
        assert!(hung);
        assert!(took >= REFUSE_AFTER, "{took:?}");
        assert!(took < REFUSE_AFTER * 2, "{took:?}");
        // Windows calls it hung after five seconds without a message. From then on there is no wait.
        let mut tick = tokio::time::interval(PROBE);
        for _ in 0..60 {
            tick.tick().await;
            if win::probe(window.id, PROBE) == Answer::Hung {
                let (hung, took) = asked(window.id, 30).await;
                assert!(hung);
                assert!(took < REFUSE_AFTER / 2, "{took:?}");
                return;
            }
        }
        panic!("Windows never called the window hung");
    }

    #[tokio::test]
    async fn a_window_that_is_busy_for_a_moment_passes() {
        let window = TestWindow::open(Answers::After(Duration::from_millis(700)));
        assert!(!asked(window.id, 30).await.0);
    }

    #[tokio::test]
    async fn a_probe_ends_with_the_call_and_leaves_unknown_windows_to_the_driver() {
        let window = TestWindow::open(Answers::Never);
        let (hung, took) = asked(window.id, 1).await;
        assert!(hung);
        assert!(took < REFUSE_AFTER, "{took:?}");
        assert!(!asked(window.id, 0).await.0);
        let gone = window.id;
        drop(window);
        assert!(!asked(gone, 30).await.0);
        assert!(!asked(0, 30).await.0);
        assert!(!asked(u64::MAX, 30).await.0);
    }

    /// Other blocking work can fill the threads the probe needs. The call still ends on time.
    #[test]
    fn a_probe_that_gets_no_thread_ends_with_the_call() {
        let window = TestWindow::open(Answers::Never);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let (release, released) = std::sync::mpsc::channel::<()>();
            let (busy_tx, busy) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                let _ = busy_tx.send(());
                let _ = released.recv_timeout(Duration::from_secs(10));
            });
            busy.await.unwrap();
            let (hung, took) = asked(window.id, 1).await;
            drop(release);
            assert!(!hung);
            assert!(took < Duration::from_secs(5), "{took:?}");
        });
    }
}

//! The limiter on tokio's paused clock: tiers, per-channel spacing, FIFO lanes, 429 retries and
//! shutdown (`apps/engine-helper/test/slack-sidecar.test.ts` rate-limit cases).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

use super::*;

fn limited(header: Option<&str>) -> SlackError {
    SlackError::rate_limited(
        "chat.postMessage rate limited (HTTP 429)",
        header.map(str::to_owned),
    )
}

#[test]
fn the_policy_table_matches_the_helper() {
    let post = resolve_method_policy("chat.postMessage");
    assert_eq!(
        (post.tier, post.burst, post.per_channel_min_interval_ms),
        ("tier3", 50.0, Some(1_000))
    );
    assert_eq!(resolve_method_policy("chat.appendStream").tier, "tier4");
    assert_eq!(resolve_method_policy("apps.connections.open").tier, "tier1");
    assert_eq!(resolve_method_policy("reactions.remove").tier, "tier2");
    assert_eq!(
        resolve_method_policy("anything.else").requests_per_minute,
        20.0
    );
}

#[test]
fn retry_after_parses_seconds_and_dates_with_a_cap() {
    assert_eq!(parse_retry_after_ms(None, 1_000), 1_000);
    assert_eq!(parse_retry_after_ms(Some(" 2 "), 1_000), 2_000);
    assert_eq!(parse_retry_after_ms(Some("1.5"), 1_000), 1_500);
    assert_eq!(
        parse_retry_after_ms(Some("99999"), 1_000),
        MAX_RETRY_AFTER_MS
    );
    assert_eq!(parse_retry_after_ms(Some("soon"), 750), 750);
    assert_eq!(
        parse_retry_after_ms(Some("Wed, 21 Oct 2015 07:28:00 GMT"), 1_000),
        0
    );
}

#[tokio::test(start_paused = true)]
async fn one_channel_gets_one_post_a_second_in_order() {
    let limiter = Arc::new(RateLimiter::default());
    let started = Instant::now();
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for n in 0..3u32 {
        let limiter = limiter.clone();
        let order = order.clone();
        tasks.push(tokio::spawn(async move {
            limiter
                .run("chat.postMessage", Some("C1"), |_| {
                    let order = order.clone();
                    async move {
                        order.lock().await.push((n, started.elapsed().as_millis()));
                        Ok::<_, SlackError>(())
                    }
                })
                .await
        }));
        tokio::task::yield_now().await;
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let order = order.lock().await.clone();
    assert_eq!(order.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [0, 1, 2]);
    assert!(order[1].1 >= 1_000 && order[2].1 >= 2_000, "{order:?}");
    // Another channel is not held back by C1's spacing.
    let other = Instant::now();
    limiter
        .run("chat.postMessage", Some("C2"), |_| async {
            Ok::<_, SlackError>(())
        })
        .await
        .unwrap();
    assert_eq!(other.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_429_waits_retry_after_then_retries_until_the_budget_runs_out() {
    let limiter = RateLimiter::default();
    let calls = AtomicU32::new(0);
    let started = Instant::now();
    let done = limiter
        .run("chat.update", Some("C1"), |attempt| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                if attempt == 1 {
                    Err(limited(Some("3")))
                } else {
                    Ok(attempt)
                }
            }
        })
        .await
        .unwrap();
    assert_eq!(done, 2);
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert_eq!(limiter.stats().total_retries, 1);

    let exhausted = limiter
        .run("reactions.add", None, |_| async {
            Err::<(), _>(limited(Some("1")))
        })
        .await
        .unwrap_err();
    assert_eq!(
        exhausted,
        SlackError::RetriesExhausted {
            method: "reactions.add".into(),
            attempts: 4,
            retry_after_ms: 1_000
        }
    );
    let other = limiter
        .run("users.info", None, |_| async {
            Err::<(), _>(SlackError::validation("bad"))
        })
        .await
        .unwrap_err();
    assert_eq!(
        other,
        SlackError::validation("bad"),
        "other errors are not retried"
    );
}

#[tokio::test(start_paused = true)]
async fn a_tier_one_method_waits_a_minute_for_its_second_call() {
    let limiter = RateLimiter::default();
    let started = Instant::now();
    for _ in 0..2 {
        limiter
            .run("apps.connections.open", None, |_| async {
                Ok::<_, SlackError>(())
            })
            .await
            .unwrap();
    }
    assert!(started.elapsed() >= Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn abort_all_fails_waiting_and_running_calls_and_refuses_new_ones() {
    let limiter = Arc::new(RateLimiter::default());
    limiter.pause_global(Duration::from_secs(30));
    let waiting = {
        let limiter = limiter.clone();
        tokio::spawn(async move {
            limiter
                .run("chat.update", Some("C1"), |_| async {
                    Ok::<_, SlackError>(())
                })
                .await
        })
    };
    let running = {
        let limiter = limiter.clone();
        tokio::spawn(async move {
            limiter
                .run("users.list", None, |_| {
                    std::future::pending::<Result<(), SlackError>>()
                })
                .await
        })
    };
    tokio::task::yield_now().await;
    limiter.abort_all("lease_lost:lease_expired");
    limiter.abort_all("second reason is ignored");
    assert_eq!(
        waiting.await.unwrap().unwrap_err(),
        SlackError::shutdown("lease_lost:lease_expired")
    );
    assert_eq!(
        running.await.unwrap().unwrap_err(),
        SlackError::shutdown("lease_lost:lease_expired")
    );
    let late = limiter
        .run("chat.update", None, |_| async { Ok::<_, SlackError>(()) })
        .await;
    assert!(matches!(late, Err(SlackError::Shutdown(_))));
    assert!(limiter.stats().shutdown);
}

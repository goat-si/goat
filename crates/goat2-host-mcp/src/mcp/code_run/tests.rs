use super::*;
use std::time::Duration;

#[tokio::test]
async fn code_run_ordered_progress_queue_preserves_seq_order_and_flushes_before_return() {
    let delivered = Arc::new(std::sync::Mutex::new(Vec::<(u32, String)>::new()));
    let sink = delivered.clone();
    let queue = OrderedProgressQueue::start(move |seq, msg| {
        let sink = sink.clone();
        async move {
            // Reverse delay: earlier items take longer than later ones. With per-call spawn
            // these would arrive out of order; the ordered queue must strictly preserve FIFO.
            let delay_ms = match seq {
                1 => 40,
                2 => 20,
                _ => 0,
            };
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            sink.lock().unwrap().push((seq, msg));
        }
    });

    queue.enqueue(1, "first".to_owned());
    queue.enqueue(2, "second".to_owned());
    queue.enqueue(3, "third".to_owned());
    queue.flush(Duration::from_secs(2)).await;

    assert_eq!(
        *delivered.lock().unwrap(),
        vec![
            (1, "first".to_owned()),
            (2, "second".to_owned()),
            (3, "third".to_owned()),
        ]
    );
}

#[tokio::test]
async fn code_run_ordered_progress_queue_flush_bounds_wedged_sink() {
    let queue = OrderedProgressQueue::start(|_seq, _msg| async move {
        std::future::pending::<()>().await;
    });
    queue.enqueue(1, "stuck".to_owned());
    let start = Instant::now();
    queue.flush(Duration::from_millis(50)).await;
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(queue.dropped.load(Ordering::Acquire));
}

#[tokio::test]
async fn code_run_progress_queue_reports_overflow() {
    let queue = OrderedProgressQueue::start(|_, _| async { std::future::pending::<()>().await });
    for seq in 1..=100 {
        queue.enqueue(seq, "message".into());
    }
    assert!(queue.dropped.load(Ordering::Acquire));
    queue.flush(Duration::from_millis(10)).await;
}

#[test]
fn code_run_echo_notification_tail_caps_entries_and_bytes() {
    let many: Vec<String> = (1..=20).map(|i| format!("msg-{i}")).collect();
    let (tail, trimmed) = echo_notification_tail(&many);
    assert!(trimmed);
    assert_eq!(tail.len(), MAX_ECHOED_NOTIFICATIONS);
    assert_eq!(tail.first().map(String::as_str), Some("msg-13"));
    assert_eq!(tail.last().map(String::as_str), Some("msg-20"));

    let large: Vec<String> = (0..5).map(|i| format!("{i}:{}", "x".repeat(800))).collect();
    let (tail, trimmed) = echo_notification_tail(&large);
    assert!(trimmed);
    assert_eq!(tail.len(), 2);
    assert!(tail.iter().map(String::len).sum::<usize>() <= MAX_ECHOED_NOTIFICATION_BYTES);
}

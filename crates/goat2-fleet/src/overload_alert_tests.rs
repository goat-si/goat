use super::*;

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn coordinator(thread: &str, machines: &[&str]) -> Coordinator {
    Coordinator {
        thread_id: thread.to_owned(),
        machines: set(machines),
    }
}

/// Feeds one reading and delivers what is due; the machines each thread was told about.
fn tick(
    alerts: &mut OverloadAlerts,
    critical: &[&str],
    threads: &[Coordinator],
    now: u64,
) -> Vec<(String, Vec<String>)> {
    alerts.observe(&set(critical), now);
    let due = alerts.due(threads, now);
    for alert in &due {
        alerts.delivered(alert, now);
    }
    due.into_iter()
        .map(|a| {
            let machines = a.machines.into_iter().map(|(m, _)| m).collect();
            (a.thread_id, machines)
        })
        .collect()
}

fn told(thread: &str, machines: &[&str]) -> (String, Vec<String>) {
    (
        thread.to_owned(),
        machines.iter().map(|m| (*m).to_owned()).collect(),
    )
}

#[test]
fn a_spike_tells_nobody_and_a_held_level_tells_once() {
    let mut alerts = OverloadAlerts::default();
    let threads = [coordinator("a", &["m"])];
    assert!(tick(&mut alerts, &["m"], &threads, 0).is_empty());
    assert!(tick(&mut alerts, &[], &threads, 5_000).is_empty());
    assert!(tick(&mut alerts, &["m"], &threads, 9_000).is_empty());
    assert!(!alerts.any_held(18_999));
    assert!(tick(&mut alerts, &["m"], &threads, 18_999).is_empty());
    assert_eq!(
        tick(&mut alerts, &["m"], &threads, 19_000),
        [told("a", &["m"])]
    );
    // The same stretch never tells again, even after the quiet time.
    for now in [20_000, QUIET_MS, 3 * QUIET_MS] {
        assert!(tick(&mut alerts, &["m"], &threads, now).is_empty(), "{now}");
    }
}

#[test]
fn a_flapping_machine_tells_once_per_quiet_time() {
    let mut alerts = OverloadAlerts::default();
    let threads = [coordinator("a", &["m"])];
    let mut heard = Vec::new();
    // Critical for 30 s, fine for 30 s, for an hour, read every 5 s.
    for now in (0..60 * 60_000).step_by(5_000) {
        let critical: &[&str] = if (now / 30_000) % 2 == 0 { &["m"] } else { &[] };
        if !tick(&mut alerts, critical, &threads, now).is_empty() {
            heard.push(now);
        }
    }
    assert_eq!(heard.len(), 4, "{heard:?}");
    assert!(
        heard.windows(2).all(|w| w[1] - w[0] >= QUIET_MS),
        "{heard:?}"
    );
}

#[test]
fn only_threads_that_depend_on_the_machine_hear_about_it() {
    let mut alerts = OverloadAlerts::default();
    let threads = [
        coordinator("a", &["m", "n"]),
        coordinator("b", &["n"]),
        coordinator("c", &["o"]),
    ];
    alerts.observe(&set(&["m", "n"]), 0);
    assert_eq!(
        tick(&mut alerts, &["m", "n"], &threads, HOLD_MS),
        [told("a", &["m", "n"]), told("b", &["n"])]
    );
    // A second machine that turns critical later is news of its own.
    assert!(tick(&mut alerts, &["m", "n", "o"], &threads, HOLD_MS + 1).is_empty());
    assert_eq!(
        tick(&mut alerts, &["m", "n", "o"], &threads, 2 * HOLD_MS + 1),
        [told("c", &["o"])]
    );
}

/// An alert that was not delivered stays due, also for a thread that starts to coordinate later.
#[test]
fn an_alert_stays_due_until_it_is_delivered() {
    let mut alerts = OverloadAlerts::default();
    let threads = [coordinator("a", &["m"])];
    alerts.observe(&set(&["m"]), 0);
    assert_eq!(alerts.due(&threads, HOLD_MS).len(), 1);
    alerts.observe(&set(&["m"]), HOLD_MS + 5_000);
    let due = alerts.due(&threads, HOLD_MS + 5_000);
    assert_eq!(due.len(), 1);
    alerts.delivered(&due[0], HOLD_MS + 5_000);
    assert!(alerts.due(&threads, HOLD_MS + 6_000).is_empty());
    let late = [coordinator("late", &["m"])];
    assert_eq!(alerts.due(&late, HOLD_MS + 6_000).len(), 1);
    // Once the machine recovers nothing is due.
    alerts.observe(&set(&[]), HOLD_MS + 7_000);
    assert!(alerts.due(&late, HOLD_MS + 7_000).is_empty());
}

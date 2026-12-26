//! #4768 fault injection: a server updater whose end cannot be confirmed never keeps new runs out, or
//! the lease held, past its bound, and a revoked fence never lets it restart a server.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-fence-{name}-{}-{}",
        std::process::id(),
        unix_ms_now()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn exactly_one_side_wins_the_fence() {
    let dir = scratch("race");
    // The host revokes first: the updater can no longer commit, and a second revoke agrees.
    let revoked = dir.join("a.fence");
    assert_eq!(revoke(&revoked), FenceState::Revoked);
    assert_eq!(revoke(&revoked), FenceState::Revoked);
    let err = commit(&revoked).unwrap_err();
    assert!(err.contains("not restarted"), "{err}");
    // The updater commits first: the host reads Committed, the updater may commit again.
    let committed = dir.join("b.fence");
    commit(&committed).unwrap();
    commit(&committed).unwrap();
    assert_eq!(revoke(&committed), FenceState::Committed);
    // A fence that cannot be created is never read as revoked, and never lets the updater go on.
    let missing = dir.join("no-such-dir").join("c.fence");
    assert!(matches!(revoke(&missing), FenceState::Unknown(_)));
    assert!(commit(&missing).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Serializes the tests that use the process-wide lease.
static LEASE_TESTS: Mutex<()> = Mutex::new(());

fn lease_lock() -> std::sync::MutexGuard<'static, ()> {
    LEASE_TESTS.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn an_old_watcher_never_releases_a_newer_lease_and_an_expired_one_is_free() {
    let _serial = lease_lock();
    let now = unix_ms_now();
    let old = claim(now, now + 60_000).unwrap();
    assert!(claim(now, now + 60_000).is_err(), "one updater at a time");
    // The lease bounds itself: past its end another update may claim it.
    let newer = claim(now + 60_001, now + 120_000).unwrap();
    release(old);
    assert!(
        running(now + 60_002),
        "the old generation left the newer lease alone"
    );
    assert!(may_stop(now + 60_002));
    stop_settled(newer);
    assert!(running(now + 60_002) && !may_stop(now + 60_002));
    release(newer);
    assert!(!running(now));
}

fn plan(dir: &Path, confirmed: bool, generation: u64) -> WatchPlan {
    WatchPlan {
        generation,
        fence: Some(dir.join(format!("server-update-{generation}.fence"))),
        confirmed,
        not_after_ms: 1_000,
    }
}

/// A watcher that can never confirm the end (a failing systemctl, a task_end that errors, a hung
/// child) still settles admission and releases the lease once its bound passed.
#[test]
fn an_unconfirmable_end_settles_at_the_deadline_once_the_fence_is_revoked() {
    let _serial = lease_lock();
    let dir = scratch("unconfirmable");
    let now = unix_ms_now();
    let generation = claim(now, now + 3_600_000).unwrap();
    let plan = plan(&dir, true, generation);
    let calls = Mutex::new(Vec::new());
    let settled_after = Mutex::new(None);
    let ended = watch(
        &plan,
        |until| {
            calls.lock().unwrap().push(until);
            false
        },
        || *settled_after.lock().unwrap() = Some(calls.lock().unwrap().len()),
    );
    assert!(!ended);
    // Settled right after the deadline's wait (fence revoked), before the grace's wait.
    assert_eq!(*settled_after.lock().unwrap(), Some(1));
    assert_eq!(*calls.lock().unwrap(), vec![1_000, plan.release_after_ms()]);
    assert!(!running(now), "the lease is released at the bound");
    // C-Gate R1 P0: an updater whose end was never seen may still start late: its revoked fence stays,
    // so its commit is refused.
    let fence = plan.fence.as_ref().unwrap();
    assert!(
        fence.exists(),
        "a revoked fence stays when the end was not seen"
    );
    assert!(commit(fence).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An unconfirmed start (systemd-run or schtasks /Run without an answer) is revoked at once:
/// admission reopens before any wait, and an updater that comes up late cannot commit.
#[test]
fn an_unconfirmed_start_is_revoked_at_once() {
    let _serial = lease_lock();
    let dir = scratch("unconfirmed");
    let now = unix_ms_now();
    let generation = claim(now, now + 3_600_000).unwrap();
    let plan = plan(&dir, false, generation);
    let fence = plan.fence.clone().unwrap();
    let settled_before_wait = Mutex::new(false);
    let waited = Mutex::new(false);
    watch(
        &plan,
        |_| {
            // The late updater tries to commit while the host watches: refused.
            assert!(commit(&fence).is_err());
            assert!(!may_stop(unix_ms_now()));
            *waited.lock().unwrap() = true;
            true
        },
        || *settled_before_wait.lock().unwrap() = !*waited.lock().unwrap(),
    );
    assert!(*settled_before_wait.lock().unwrap());
    assert!(!running(now));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An updater that committed first gets the grace to finish its restart; admission reopens only
/// after it, never at the deadline.
#[test]
fn a_committed_updater_keeps_admission_closed_through_its_grace_only() {
    let _serial = lease_lock();
    let dir = scratch("committed");
    let now = unix_ms_now();
    let generation = claim(now, now + 3_600_000).unwrap();
    let plan = plan(&dir, true, generation);
    commit(plan.fence.as_ref().unwrap()).unwrap();
    let calls = Mutex::new(0);
    let settled_after = Mutex::new(None);
    watch(
        &plan,
        |_| {
            *calls.lock().unwrap() += 1;
            false
        },
        || *settled_after.lock().unwrap() = Some(*calls.lock().unwrap()),
    );
    assert_eq!(*settled_after.lock().unwrap(), Some(2));
    assert!(!running(now));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_confirmed_end_settles_and_releases_without_revoking() {
    let _serial = lease_lock();
    let dir = scratch("ended");
    let now = unix_ms_now();
    let generation = claim(now, now + 3_600_000).unwrap();
    let plan = plan(&dir, true, generation);
    let settled = Mutex::new(false);
    assert!(watch(&plan, |_| true, || *settled.lock().unwrap() = true));
    assert!(*settled.lock().unwrap());
    assert!(!running(now));
    assert!(
        !plan.fence.as_ref().unwrap().exists(),
        "a seen end removes its fence"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn polling_a_probe_that_never_answers_ends_at_its_bound() {
    let started = Instant::now();
    let until = unix_ms_now() + 200;
    let mut probes = 0;
    assert!(!poll_until(
        until,
        Duration::from_millis(20),
        unix_ms_now,
        || {
            probes += 1;
            false
        }
    ));
    assert!(probes > 1);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(poll_until(0, Duration::from_secs(60), unix_ms_now, || true));
}

#[test]
fn only_a_host_that_is_its_units_main_process_is_bound_to_it() {
    let own = &[4242, 4000];
    let sshd = "0::/system.slice/sshd.service\n";
    let docker = "0::/system.slice/docker.service\n";
    let goat = "0::/system.slice/goat2-host.service\n";
    let keepalive = "0::/system.slice/myapp.service\n";
    let session = "0::/user.slice/user-1000.slice/session-3.scope\n";
    let user_unit = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/goat2.service\n";
    // A session or container without systemd: nothing stops the group around it.
    assert_eq!(
        containment(Some(session), own, |_, _| None),
        Containment::Free
    );
    assert_eq!(
        containment(Some("0::/\n"), own, |_, _| None),
        Containment::Free
    );
    // An SSH session in sshd.service (no pam_systemd) or a docker exec: the unit's main process is
    // the daemon, which this host's restart never stops.
    assert_eq!(
        containment(Some(sshd), own, |unit, user| {
            assert_eq!((unit, user), ("sshd.service", false));
            Some(1)
        }),
        Containment::Foreign
    );
    assert_eq!(
        containment(Some(docker), own, |_, _| Some(900)),
        Containment::Foreign
    );
    // This host is the unit's main process: its restart stops the unit and kills the cgroup.
    assert_eq!(
        containment(Some(keepalive), own, |_, _| Some(4242)),
        Containment::Bound
    );
    // A wrapper shell that is this host's direct parent (`sh -c 'goat2-host serve'`) ends when the host
    // ends, which stops the unit and kills an updater left in it (C-Gate R1 P2).
    assert_eq!(
        containment(Some(keepalive), own, |_, _| Some(4000)),
        Containment::Bound
    );
    // The main process cannot be read, the unit is inactive, or the cgroup is unknown: refused.
    assert_eq!(
        containment(Some(sshd), own, |_, _| None),
        Containment::Bound
    );
    assert_eq!(
        containment(Some(sshd), own, |_, _| Some(0)),
        Containment::Bound
    );
    assert_eq!(containment(None, own, |_, _| Some(1)), Containment::Bound);
    // This product's own service is always bound, whatever its main process reads.
    assert_eq!(
        containment(Some(goat), own, |_, _| Some(1)),
        Containment::Bound
    );
    assert_eq!(
        containment(Some(user_unit), own, |_, _| Some(1)),
        Containment::Bound
    );
    // cgroup v1 lines that disagree on the unit: refused.
    assert_eq!(
        containment(
            Some("12:pids:/system.slice/a.service\n1:name=systemd:/system.slice/b.service\n"),
            own,
            |_, _| Some(1)
        ),
        Containment::Bound
    );
    assert_eq!(
        innermost_service("0::/user.slice/user-1000.slice/user@1000.service/app.slice/x.service\n"),
        Ok(Some(("x.service".to_owned(), true)))
    );
}

#[test]
fn a_session_bus_without_a_user_manager_is_not_a_user_manager() {
    assert!(!user_manager_answers_for_test(true, false));
    assert!(!user_manager_answers_for_test(false, true));
    assert!(user_manager_answers_for_test(true, true));
}

fn user_manager_answers_for_test(bus: bool, answers: bool) -> bool {
    crate::service::auto_update::user_manager_answers(bus, || answers)
}

/// systemd units take POSIX paths; `/data/auto-update.log` is not absolute on Windows (no drive).
#[cfg(unix)]
#[test]
fn the_transient_unit_logs_to_the_update_log_and_inherits_proxies_by_name_only() {
    let argv = vec!["/opt/goat2-host".to_owned(), "update".to_owned()];
    let args: Vec<String> = systemd_run_args(
        "goat2-auto-update-1-2",
        Path::new("/data/auto-update.log"),
        |name| name == "HTTPS_PROXY" || name == "SSL_CERT_FILE",
        &argv,
    )
    .into_iter()
    .map(|a| a.into_string().unwrap())
    .collect();
    let dash = args.iter().position(|a| a == "--").unwrap();
    let flags = &args[..dash];
    assert!(flags.contains(&"StandardOutput=append:/data/auto-update.log".to_owned()));
    assert!(flags.contains(&"StandardError=append:/data/auto-update.log".to_owned()));
    assert!(flags.contains(&"--setenv=HTTPS_PROXY".to_owned()));
    assert!(flags.contains(&"--setenv=SSL_CERT_FILE".to_owned()));
    assert!(
        !flags
            .iter()
            .any(|a| a.contains("HTTP_PROXY=") || a == "--setenv=NO_PROXY")
    );
    assert_eq!(&args[dash + 1..], argv.as_slice());
    // A log path systemd would expand (%) or a relative one is left to the client's own output.
    let plain: Vec<String> = systemd_run_args("u", Path::new("rel.log"), |_| false, &argv)
        .into_iter()
        .map(|a| a.into_string().unwrap())
        .collect();
    assert!(!plain.iter().any(|a| a.starts_with("Standard")));
}

struct FailingRunner;

impl crate::service::task::Runner for FailingRunner {
    fn run(
        &self,
        _: &str,
        _: &[&str],
        _: Duration,
    ) -> Result<crate::service::task::CommandOutput, String> {
        Err("Task Scheduler does not answer".into())
    }
}

/// A Task Scheduler read that keeps failing (task_end Err) is bounded too.
#[test]
fn a_task_whose_state_cannot_be_read_is_watched_only_until_its_bound() {
    let started = Instant::now();
    assert!(!crate::service::auto_update::task_over_by(
        &FailingRunner,
        "\\goat2-auto-update-1-2",
        true,
        0,
        unix_ms_now() + 150,
        unix_ms_now,
        Duration::from_millis(20),
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// C-Gate R1 P0: `systemctl show` answers `LoadState=not-found ActiveState=inactive` (exit 0) for a
/// unit that does not exist. An unconfirmed start whose unit never appeared is not ended; a unit that
/// was confirmed, or seen loaded, and then collected is.
#[test]
fn a_unit_systemd_does_not_know_is_ended_only_once_it_existed() {
    use crate::service::auto_update::unit_reads_ended;
    let mut seen = false;
    assert!(!unit_reads_ended(
        Some("inactive"),
        Some("not-found"),
        &mut seen
    ));
    assert!(!unit_reads_ended(
        Some("activating"),
        Some("loaded"),
        &mut seen
    ));
    assert!(seen);
    assert!(
        unit_reads_ended(Some("inactive"), Some("not-found"), &mut seen),
        "collected"
    );
    let mut confirmed = true;
    assert!(unit_reads_ended(
        Some("inactive"),
        Some("not-found"),
        &mut confirmed
    ));
    let mut fresh = false;
    assert!(unit_reads_ended(Some("failed"), Some("loaded"), &mut fresh));
    assert!(
        !unit_reads_ended(None, None, &mut false),
        "an unread state is no end"
    );
}

/// C-Gate R1 P0: generations start at 1 in every process, so a fence named by its generation alone
/// was reused, and cleared, by the next process's first update.
#[test]
fn fences_are_never_reused_and_old_ones_are_swept() {
    let dir = scratch("names");
    // Generation 1 of two processes, or of one process at two times: never the same file.
    let a = fence_path_at(&dir, 100, 5_000, 1);
    let b = fence_path_at(&dir, 100, 5_001, 1);
    assert_ne!(
        fence_path_at(&dir, 100, 5_000, 1),
        fence_path_at(&dir, 101, 5_000, 1)
    );
    assert_ne!(a, b);
    assert_eq!(revoke(&a), FenceState::Revoked);
    assert_eq!(revoke(&b), FenceState::Revoked);
    std::fs::File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - FENCE_KEEP - Duration::from_secs(60))
        .unwrap();
    sweep_fences(&dir, std::time::SystemTime::now());
    assert!(!a.exists(), "an old fence goes");
    assert!(b.exists(), "a recent revoked fence stays");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn stale_fences_older_than_two_hours_are_swept() {
    let dir = scratch("stale-2h");
    let stale_revoked = fence_path_at(&dir, 200, 1_000, 1);
    let stale_commit = fence_path_at(&dir, 200, 2_000, 2);
    let mid_revoked = fence_path_at(&dir, 200, 3_000, 3);
    let fresh_commit = fence_path_at(&dir, 200, 4_000, 4);

    assert_eq!(revoke(&stale_revoked), FenceState::Revoked);
    commit(&stale_commit).unwrap();
    assert_eq!(revoke(&mid_revoked), FenceState::Revoked);
    commit(&fresh_commit).unwrap();

    let now = std::time::SystemTime::now();
    // > FENCE_KEEP (2h): revoked fence is swept.
    std::fs::File::options()
        .write(true)
        .open(&stale_revoked)
        .unwrap()
        .set_modified(now - FENCE_KEEP - Duration::from_secs(60))
        .unwrap();
    // > COMMIT_FENCE_KEEP (60m) and < FENCE_KEEP (2h): commit fence is swept, revoked fence stays.
    let seventy_five_min_ago = now - COMMIT_FENCE_KEEP - Duration::from_secs(15 * 60);
    std::fs::File::options()
        .write(true)
        .open(&stale_commit)
        .unwrap()
        .set_modified(seventy_five_min_ago)
        .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&mid_revoked)
        .unwrap()
        .set_modified(seventy_five_min_ago)
        .unwrap();
    // < COMMIT_FENCE_KEEP (30m): commit fence stays.
    std::fs::File::options()
        .write(true)
        .open(&fresh_commit)
        .unwrap()
        .set_modified(now - Duration::from_secs(30 * 60))
        .unwrap();

    #[cfg(unix)]
    let (outside, symlink_fence) = {
        let outside = dir.join("outside.txt");
        std::fs::write(&outside, "commit").unwrap();
        let sym = dir.join("server-update-999-1-1.fence");
        std::os::unix::fs::symlink(&outside, &sym).unwrap();
        (outside, sym)
    };

    sweep_fences(&dir, now);
    assert!(!stale_revoked.exists(), "a >2h revoked fence must be swept");
    assert!(!stale_commit.exists(), "a >60m commit fence must be swept");
    assert!(
        mid_revoked.exists(),
        "a 75m revoked fence (<2h) must be preserved"
    );
    assert!(
        fresh_commit.exists(),
        "a 30m commit fence (<60m) must be preserved"
    );
    #[cfg(unix)]
    {
        assert!(symlink_fence.symlink_metadata().is_ok());
        assert!(outside.exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

use std::sync::mpsc;

use super::test_hooks::stick;
use super::*;

/// A fresh folder under the system temp folder, removed on drop (this crate has no tempfile).
struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "goat2-fs-gate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

fn is_dir(path: &Path) -> impl FnOnce() -> bool + Send + 'static {
    let path = path.to_path_buf();
    move || path.is_dir()
}

/// Six requests for a folder that never answers: the one worker keeps serving, every request
/// answers within the bound, at most PROBES_PER_FOLDER threads stay parked, and the next
/// request answers at once.
#[test]
fn a_stuck_folder_answers_in_time_and_holds_few_threads() {
    let rt = runtime();
    let dir = TestDir::new();
    let stuck = dir.path().join("stuck");
    let other = dir.path().join("other");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let folder = stick(&stuck);
    let started = Instant::now();
    let (tx, rx) = mpsc::channel();
    for _ in 0..6 {
        let (tx, stuck) = (tx.clone(), stuck.clone());
        rt.spawn(async move {
            let _ = tx.send(probe(&stuck, is_dir(&stuck)).await);
        });
    }
    // Wait (bounded) until a probe is parked in the folder, then arm the deadlines below.
    assert!(folder.wait_entered(1, Duration::from_secs(10)));
    let (other_tx, other_rx) = mpsc::channel();
    let probe_other = other.clone();
    rt.spawn(async move {
        let _ = other_tx.send(probe(&probe_other, is_dir(&probe_other)).await);
    });
    assert_eq!(
        other_rx.recv_timeout(Duration::from_secs(3)),
        Ok(Ok(true)),
        "another folder must answer while one is stuck"
    );
    let mut not_responding = 0;
    for _ in 0..6 {
        let answer = rx
            .recv_timeout(
                (PROBE_TIMEOUT + Duration::from_secs(10)).saturating_sub(started.elapsed()),
            )
            .expect("a probe of the stuck folder never answered");
        match answer {
            Err(FsGateError::NotResponding { .. }) => not_responding += 1,
            Err(FsGateError::Busy { .. }) => {}
            Ok(value) => panic!("a stuck probe answered {value}"),
        }
    }
    assert!(not_responding >= 1);
    assert!(
        folder.parked() <= PROBES_PER_FOLDER,
        "{} parked",
        folder.parked()
    );
    assert!(is_not_responding(&stuck));
    let listed = not_responding_folders();
    assert!(
        listed
            .iter()
            .any(|f| f.path == stuck && f.stuck_probes >= 1),
        "{listed:?}"
    );

    let again = Instant::now();
    let answer = rt.block_on(probe(&stuck, is_dir(&stuck)));
    assert!(
        matches!(answer, Err(FsGateError::NotResponding { .. })),
        "{answer:?}"
    );
    assert!(
        again.elapsed() < Duration::from_secs(1),
        "{:?}",
        again.elapsed()
    );

    // A late response clears its own backoff and lets an immediate retry run.
    drop(folder);
    let deadline = Instant::now() + Duration::from_secs(10);
    while not_responding_folders()
        .iter()
        .any(|f| f.path == stuck && f.stuck_probes > 0)
    {
        assert!(
            Instant::now() < deadline,
            "the released probes never returned"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!is_not_responding(&stuck));
    assert_eq!(rt.block_on(probe(&stuck, is_dir(&stuck))), Ok(true));
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// The blocking form, called from plain threads and from inside a runtime, is bounded the same.
#[test]
fn probe_blocking_is_bounded_too() {
    let dir = TestDir::new();
    let stuck = dir.path().join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    assert_eq!(probe_blocking(&stuck, is_dir(&stuck)), Ok(true));
    let folder = stick(&stuck);
    let started = Instant::now();
    let (tx, rx) = mpsc::channel();
    for _ in 0..4 {
        let (tx, stuck) = (tx.clone(), stuck.clone());
        std::thread::spawn(move || {
            let _ = tx.send(probe_blocking(&stuck, is_dir(&stuck)));
        });
    }
    assert!(folder.wait_entered(1, Duration::from_secs(10)));
    for _ in 0..4 {
        let answer = rx
            .recv_timeout(
                (PROBE_TIMEOUT + Duration::from_secs(10)).saturating_sub(started.elapsed()),
            )
            .expect("a blocking probe of the stuck folder never answered");
        assert!(answer.is_err(), "{answer:?}");
    }
    assert!(
        folder.parked() <= PROBES_PER_FOLDER,
        "{} parked",
        folder.parked()
    );
    let rt = runtime();
    let again = Instant::now();
    let inside = rt.block_on(async {
        let stuck = stuck.clone();
        tokio::task::spawn_blocking(move || probe_blocking(&stuck, is_dir(&stuck)))
            .await
            .unwrap()
    });
    assert!(
        matches!(inside, Err(FsGateError::NotResponding { .. })),
        "{inside:?}"
    );
    assert!(again.elapsed() < Duration::from_secs(1));
    drop(folder);
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// A request cancelled while its probe hangs still leaves the folder marked once the probe
/// outlives the bound, so later requests answer at once instead of waiting for a permit.
#[test]
fn a_cancelled_request_still_marks_its_stuck_folder() {
    let rt = runtime();
    let dir = TestDir::new();
    let stuck = dir.path().join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    let folder = stick(&stuck);
    let probe_path = stuck.clone();
    let task = rt.spawn(async move { probe(&probe_path, is_dir(&probe_path)).await });
    assert!(folder.wait_entered(1, Duration::from_secs(10)));
    task.abort();
    let entered = Instant::now();
    assert!(!is_not_responding(&stuck), "not marked before the bound");
    let deadline = entered + PROBE_TIMEOUT + Duration::from_secs(10);
    while !is_not_responding(&stuck) {
        assert!(
            Instant::now() < deadline,
            "the abandoned stuck probe was never noticed"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let again = Instant::now();
    let answer = rt.block_on(probe(&stuck, is_dir(&stuck)));
    assert!(
        matches!(answer, Err(FsGateError::NotResponding { .. })),
        "{answer:?}"
    );
    assert!(again.elapsed() < Duration::from_secs(1));
    drop(folder);
    rt.shutdown_timeout(Duration::from_secs(5));
}

#[test]
fn recovery_rechecks_queued_work_and_uses_only_the_spare_slot() {
    let rt = runtime();
    let dir = TestDir::new();
    let key = dir.path();
    // Hold a real permit and advance the first probe to its deadline without sleeping.
    let old = Op::new();
    let first = gate().admit(key, false).unwrap();
    let _permit = first.permits.clone().try_acquire_owned().unwrap();
    let queued = gate().admit(key, false).unwrap();
    gate().started(key, &old, None, None).unwrap();
    gate().timed_out(key, &old).unwrap();
    assert_eq!(
        gate().started(key, &Op::new(), queued.recovery, None),
        Err(cached(key))
    );
    drop(queued);
    assert_eq!(probe_blocking(key, || true), Err(cached(key)));
    let retry = gate().admit(key, true).unwrap();
    assert_eq!(first.permits.available_permits(), 0);
    assert!(matches!(
        gate().admit(key, true),
        Err(FsGateError::NotResponding { cached: true, .. })
    ));
    drop(retry);
    // Neither an OS error nor a panic certifies that the workspace is readable.
    let failed = rt.block_on(probe_workspace(key, || {
        Err(std::io::ErrorKind::PermissionDenied.into())
    }));
    assert_eq!(
        failed.unwrap().unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(is_not_responding(key));
    let path = key.to_owned();
    let panic = rt.block_on(async {
        tokio::spawn(async move { probe_workspace(&path, || panic!("failed recovery")).await })
            .await
    });
    assert!(panic.unwrap_err().is_panic());
    assert!(is_not_responding(key));

    gate()
        .lock()
        .map
        .get_mut(key)
        .unwrap()
        .running
        .get_mut(&old.id)
        .unwrap()
        .backoff_until = Some(Instant::now());
    assert_eq!(probe_blocking(key, || true), Ok(true));
    let changes = watch_changes();
    rt.block_on(probe_workspace(key, || Ok(())))
        .unwrap()
        .unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(!is_not_responding(key));
    assert_eq!(first.permits.available_permits(), PROBES_PER_FOLDER - 1);
    assert_eq!(rt.block_on(probe(key, || true)), Ok(true));
    gate().finished(key, &old);
}

#[test]
fn a_cancelled_or_late_recovery_cannot_retire_an_older_stall() {
    let rt = runtime();
    let dir = TestDir::new();
    let key = dir.path();
    let old = Op::new();
    let first = gate().admit(key, false).unwrap();
    let _permit = first.permits.clone().try_acquire_owned().unwrap();
    gate().started(key, &old, None, None).unwrap();
    gate().timed_out(key, &old).unwrap();

    for cancel in [true, false] {
        let folder = stick(key);
        let path = key.to_owned();
        let task = rt.spawn(async move { probe_workspace(&path, || Ok(())).await });
        assert!(folder.wait_entered(1, Duration::from_secs(10)));
        if cancel {
            task.abort();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
        } else {
            assert!(matches!(
                rt.block_on(task).unwrap(),
                Err(FsGateError::NotResponding { cached: false, .. })
            ));
        }
        folder.release();
        // The released closure has finished its bookkeeping once its permit is free.
        let _returned = rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), first.permits.acquire())
                .await
                .unwrap()
                .unwrap()
        });
        assert!(is_not_responding(key));
    }
    gate().finished(key, &old);
}

/// An admitted probe keeps its folder through a prune: a re-admission shares the same permits,
/// so no prune can let more than PROBES_PER_FOLDER probes of one folder run.
#[test]
fn a_prune_keeps_folders_with_admitted_probes() {
    let dir = TestDir::new();
    let path = dir.path().join("admitted");
    let admission = gate().admit(&path, false).unwrap();
    gate().lock().prune(Instant::now());
    let again = gate().admit(&path, false).unwrap();
    assert!(Arc::ptr_eq(&admission.permits, &again.permits));
    drop((admission, again));
    gate().lock().prune(Instant::now());
    assert!(
        !gate().lock().map.contains_key(&path),
        "idle once nobody waits"
    );
}

/// With the blocking pool full, a probe that never started answers Busy, is aborted (it never
/// runs later), gives its permits back, and the folder is not marked.
#[test]
fn a_probe_that_never_started_is_aborted_and_releases_its_folder() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dir = TestDir::new();
    let path = dir.path().to_path_buf();
    // Occupy the only blocking thread until released, and wait until it holds it.
    let (hold_tx, hold_rx) = mpsc::channel::<()>();
    let (busy_tx, busy_rx) = mpsc::channel::<()>();
    rt.spawn_blocking(move || {
        let _ = busy_tx.send(());
        let _ = hold_rx.recv();
    });
    busy_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let ran_probe = ran.clone();
    let answer = rt.block_on(probe(&path, move || {
        ran_probe.store(true, Ordering::SeqCst)
    }));
    assert!(
        matches!(answer, Err(FsGateError::Busy { .. })),
        "{answer:?}"
    );
    assert!(
        !is_not_responding(&path),
        "a probe that never ran marks nothing"
    );
    let _ = hold_tx.send(());
    // The freed thread must not run the abandoned probe; a new probe of the folder runs.
    assert_eq!(rt.block_on(probe(&path, is_dir(&path))), Ok(true));
    assert!(!ran.load(Ordering::SeqCst), "the abandoned probe ran later");
    let permits = gate()
        .lock()
        .map
        .get(&path)
        .map(|f| f.permits.available_permits());
    assert!(
        permits.is_none_or(|p| p == PROBES_PER_FOLDER),
        "{permits:?}"
    );
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// A probe's own panic reaches its caller and leaves no stuck mark or held permit behind.
#[test]
fn a_panicking_probe_releases_its_folder() {
    let rt = runtime();
    let dir = TestDir::new();
    let path = dir.path().to_path_buf();
    for _ in 0..PROBES_PER_FOLDER + 1 {
        let path = path.clone();
        let joined = rt.block_on(async move {
            tokio::spawn(async move { probe(&path, || -> bool { panic!("probe panic") }).await })
                .await
        });
        assert!(joined.unwrap_err().is_panic());
    }
    assert_eq!(rt.block_on(probe(&path, is_dir(&path))), Ok(true));
    assert!(!is_not_responding(&path));
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// Folders `0..n` in a new "disk" folder that counts as an external volume.
#[cfg(unix)]
fn disk(
    dir: &TestDir,
    name: &str,
    n: usize,
) -> (
    PathBuf,
    Vec<PathBuf>,
    crate::external_volume::test_hooks::Mounted,
) {
    use crate::external_volume::test_hooks::{Access, mount};
    let disk = dir.path().join(name);
    let folders: Vec<_> = (0..n).map(|i| disk.join(i.to_string())).collect();
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let mounted = mount(&disk, Access::Allowed);
    (disk, folders, mounted)
}

/// 2026-12-29: one check a minute of every worktree on a disk behind an unanswered prompt filled macOS's queue. However
/// many folders of the disk are asked for at once, only a few reads wait in it, and a person's retry still gets through.
#[cfg(unix)]
#[test]
fn a_blocked_volume_holds_few_reads_and_leaves_room_for_a_person() {
    let rt = runtime();
    let dir = TestDir::new();
    let (blocked, folders, _mounted) = disk(&dir, "disk", 24);
    let stuck = stick(&blocked);
    let burst: Vec<_> = folders[..20]
        .iter()
        .map(|folder| {
            let folder = folder.clone();
            rt.spawn(async move { probe(&folder, is_dir(&folder)).await })
        })
        .collect();
    assert!(stuck.wait_entered(VOLUME_PROBES, Duration::from_secs(10)));
    for answer in burst {
        let answer = rt.block_on(answer).unwrap();
        assert!(answer.is_err(), "{answer:?}");
    }
    assert_eq!(stuck.entered(), VOLUME_PROBES, "reads waiting in the disk");

    // A person's retry of yet another folder is still tried, and other folders are answered at once.
    let person = folders[20].clone();
    let retry = rt.spawn(async move { probe_workspace(&person, || Ok(())).await });
    assert!(stuck.wait_entered(VOLUME_PROBES + 1, Duration::from_secs(3)));
    let asked = Instant::now();
    let answer = rt.block_on(probe(&folders[21], is_dir(&folders[21])));
    assert!(
        matches!(answer, Err(FsGateError::NotResponding { cached: true, .. })),
        "{answer:?}"
    );
    assert!(asked.elapsed() < Duration::from_secs(1));
    assert!(is_not_responding(&folders[22]));
    assert!(rt.block_on(retry).unwrap().is_err());

    stuck.release();
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_not_responding(&folders[22]) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        rt.block_on(probe(&folders[21], is_dir(&folders[21]))),
        Ok(true)
    );
}

/// Two stuck reads are enough to stop asking the rest of the disk, long before its limit is reached. Another disk and the
/// startup disk go on.
#[cfg(unix)]
#[test]
fn two_stuck_folders_speak_for_their_volume_only() {
    let rt = runtime();
    let dir = TestDir::new();
    let (blocked, folders, _mounted) = disk(&dir, "disk", 3);
    let (_, others, _other_mounted) = disk(&dir, "other", 1);
    let own = dir.path().join("own");
    std::fs::create_dir_all(&own).unwrap();
    let stuck = stick(&blocked);
    let first = rt.block_on(probe(&folders[0], is_dir(&folders[0])));
    assert!(first.is_err(), "{first:?}");
    assert!(
        !is_not_responding(&folders[2]),
        "one folder can be the only problem"
    );
    let second = rt.block_on(probe(&folders[1], is_dir(&folders[1])));
    assert!(second.is_err(), "{second:?}");
    let third = rt.block_on(probe(&folders[2], is_dir(&folders[2])));
    assert!(
        matches!(third, Err(FsGateError::NotResponding { cached: true, .. })),
        "{third:?}"
    );
    assert_eq!(stuck.entered(), 2, "the third folder was not read");
    assert_eq!(rt.block_on(probe(&others[0], is_dir(&others[0]))), Ok(true));
    assert_eq!(rt.block_on(probe(&own, is_dir(&own))), Ok(true));
}

/// A disk that was unplugged and came back while old reads still hang: a person's successful read of any of its folders
/// opens it again for everyone.
#[cfg(unix)]
#[test]
fn a_persons_read_reopens_the_volume_while_old_reads_still_hang() {
    let rt = runtime();
    let dir = TestDir::new();
    let (_, folders, _mounted) = disk(&dir, "disk", VOLUME_PROBES + 2);
    let hung: Vec<_> = folders[..VOLUME_PROBES].iter().map(|f| stick(f)).collect();
    let burst: Vec<_> = folders[..VOLUME_PROBES]
        .iter()
        .map(|folder| {
            let folder = folder.clone();
            rt.spawn(async move { probe(&folder, is_dir(&folder)).await })
        })
        .collect();
    for answer in burst {
        assert!(rt.block_on(answer).unwrap().is_err());
    }
    let (person, other) = (&folders[VOLUME_PROBES], &folders[VOLUME_PROBES + 1]);
    assert!(rt.block_on(probe(other, is_dir(other))).is_err());
    let read = person.clone();
    let read = rt.block_on(probe_workspace(person, move || {
        std::fs::read_dir(read).map(|_| ())
    }));
    assert!(matches!(read, Ok(Ok(()))), "{read:?}");
    assert_eq!(rt.block_on(probe(other, is_dir(other))), Ok(true));
    assert!(
        hung.iter().all(|folder| folder.parked() == 1),
        "they still hang"
    );
}

/// A disk that was unplugged and mounted again is another volume. A check of a folder whose old reads still hang must not
/// make them count against it.
#[cfg(unix)]
#[test]
fn reads_that_hung_before_a_remount_do_not_count_against_the_new_mount() {
    let rt = runtime();
    let dir = TestDir::new();
    let (disk_path, folders, mounted) = disk(&dir, "disk", VOLUME_RETRY_BELOW + 1);
    let (hung, healthy) = folders.split_at(VOLUME_RETRY_BELOW);
    let mut release = Vec::new();
    let old: Vec<_> = hung
        .iter()
        .map(|folder| {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            release.push(go);
            let folder = folder.clone();
            rt.spawn(async move { probe(&folder, move || wait.recv().is_ok()).await })
        })
        .collect();
    for read in old {
        assert!(rt.block_on(read).unwrap().is_err());
    }
    let healthy = &healthy[0];
    assert!(
        rt.block_on(probe(healthy, is_dir(healthy))).is_err(),
        "the old mount is refused"
    );

    drop(mounted);
    let _mounted = crate::external_volume::test_hooks::mount(
        &disk_path,
        crate::external_volume::test_hooks::Access::Allowed,
    );
    for folder in hung {
        let again = rt.block_on(probe(folder, is_dir(folder)));
        assert!(again.is_err(), "its own old read still hangs: {again:?}");
    }
    assert_eq!(rt.block_on(probe(healthy, is_dir(healthy))), Ok(true));
    drop(release);
}

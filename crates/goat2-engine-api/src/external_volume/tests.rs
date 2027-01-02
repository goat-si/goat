use std::cell::RefCell;

use super::test_hooks::{Access, mount};
use super::*;

fn volume(at: &str, id: i32) -> Volume {
    Volume {
        mount: at.into(),
        id: [id, 0],
        kind: VolumeKind::Removable,
    }
}

/// [locate] with `links`, and every path it asked about.
fn walk(path: &str, mounts: &[Volume], links: &[(&str, &str)]) -> (Option<PathBuf>, Vec<PathBuf>) {
    let asked = RefCell::new(Vec::new());
    let found = locate(Path::new(path), mounts, |at| {
        asked.borrow_mut().push(at.to_path_buf());
        links
            .iter()
            .find(|(from, _)| Path::new(from) == at)
            .map(|(_, to)| PathBuf::from(to))
    });
    (found.map(|v| v.mount), asked.into_inner())
}

#[test]
fn a_link_into_a_volume_is_followed_only_to_its_mount_point() {
    let mounts = [volume("/Volumes/SSD", 1), volume("/Volumes/Other", 2)];
    let links = [("/Users/a/.goat2/worktrees", "/Volumes/SSD/goat/worktrees")];
    let (found, asked) = walk("/Users/a/.goat2/worktrees/p/w", &mounts, &links);
    assert_eq!(found, Some("/Volumes/SSD".into()));
    assert!(
        asked.iter().all(|at| !at.starts_with("/Volumes/SSD")),
        "the volume was asked: {asked:?}"
    );
    assert_eq!(walk("/Users/a/repo", &mounts, &links).0, None);
    assert_eq!(
        walk("/volumes/ssd/repo", &mounts, &links),
        (Some("/Volumes/SSD".into()), vec!["/volumes".into()])
    );
}

#[test]
fn names_of_the_startup_disk_are_not_external() {
    let mounts = [volume("/Volumes/SSD", 1)];
    let links = [("/Volumes/Macintosh HD", "/"), ("/loop", "/loop")];
    assert_eq!(
        walk("/Volumes/Macintosh HD/Users/a", &mounts, &links).0,
        None
    );
    assert_eq!(walk("/Volumes/Gone/repo", &mounts, &links).0, None);
    assert_eq!(walk("/loop/x", &mounts, &links).0, None);
    // A link that leads back out and in again, a relative link and a parent step.
    let links = [("/Users/a/out", "../../Volumes/SSD/x")];
    assert_eq!(
        walk("/Volumes/Macintosh HD/../../Users/a/out", &mounts, &links).0,
        Some("/Volumes/SSD".into())
    );
    assert_eq!(volume_of(Path::new("relative/x")), None);
}

#[test]
fn a_volume_mounted_inside_another_is_told_apart() {
    let mounts = [volume("/Volumes/SSD", 1), volume("/Volumes/SSD/share", 2)];
    let found = |path| walk(path, &mounts, &[]).0;
    assert_eq!(
        found("/Volumes/SSD/share/x"),
        Some("/Volumes/SSD/share".into())
    );
    assert_eq!(found("/Volumes/SSD/other"), Some("/Volumes/SSD".into()));
    // The data volume's other name of the same place.
    let mounts = [volume("/Users/a/mnt", 1)];
    assert_eq!(
        walk("/System/Volumes/Data/Users/a/mnt/x", &mounts, &[]).0,
        Some("/Users/a/mnt".into())
    );
}

#[test]
fn only_the_systems_own_mounts_are_left_out() {
    let kind = |at: &str, local, removable| external(Path::new(at), local, removable);
    for own in [
        "/",
        "/dev",
        "/System/Volumes/Data",
        "/System/Volumes/Preboot",
        "/System/Developer",
        "/private/var/run/com.apple.security.cryptexd/mnt/x",
        "/Library/Developer/CoreSimulator/Volumes/iOS_26",
    ] {
        for removable in [false, true] {
            assert_eq!(kind(own, true, removable), None, "{own}");
        }
    }
    assert_eq!(
        kind("/Volumes/SSD", true, true),
        Some(VolumeKind::Removable)
    );
    assert_eq!(
        kind("/Users/a/usb", true, true),
        Some(VolumeKind::Removable)
    );
    assert_eq!(
        kind("/Volumes/Data2", true, false),
        Some(VolumeKind::Internal)
    );
    assert_eq!(
        kind("/Volumes/nas", false, false),
        Some(VolumeKind::Network)
    );
    // An automounted home share lies below the data volume.
    assert_eq!(
        kind("/System/Volumes/Data/home", false, false),
        Some(VolumeKind::Network)
    );
}

#[test]
fn a_marked_folder_is_found_through_a_real_link() {
    let base = std::env::temp_dir().join(format!("goat2-volume-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (disk, data) = (base.join("disk"), base.join("data"));
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::os::unix::fs::symlink(&disk, data.join("worktrees")).unwrap();
    let inside = data.join("worktrees/p/w");
    assert_eq!(volume_of(&inside), None);
    {
        let _mounted = mount(&disk, Access::Allowed);
        assert!(volume_of(&inside).is_some());
        assert_eq!(volume_of(&data), None);
        assert!(background_may_read(&inside));
    }
    assert_eq!(volume_of(&inside), None, "unmounted again");
    for refused in [Access::Unknown, Access::Denied] {
        let _mounted = mount(&disk, refused);
        assert!(!background_may_read(&inside), "{refused:?}");
        assert!(
            background_may_read(&data),
            "the startup disk is always read"
        );
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn background_work_reads_only_what_macos_already_allows() {
    use Access::{Allowed, Denied, Unknown};
    let on = |volumes, full_disk, read| decide(Answer { volumes, full_disk }, read);
    assert!(on(Allowed, Unknown, false));
    assert!(
        !on(Unknown, Unknown, false),
        "never asked: reading would ask"
    );
    assert!(
        on(Unknown, Unknown, true),
        "a volume that needs no permission"
    );
    assert!(!on(Denied, Unknown, true), "taken back in System Settings");
    assert!(on(Denied, Allowed, false), "Full Disk Access covers it");
    assert!(on(Unknown, Allowed, false));
}

#[test]
fn a_late_answer_holds_nobody_twice_and_counts_afterwards() {
    let asked = Asked::default();
    let allowed = Answer {
        volumes: Access::Allowed,
        ..Answer::NONE
    };
    let (go, wait) = mpsc::channel::<()>();
    let first = asked.ask(VolumeKind::Removable, move || {
        let _ = wait.recv();
        allowed
    });
    assert_eq!(first, Answer::NONE);
    // The first question is still open here, so an answer at all means that nobody waited for it.
    let second = asked.ask(VolumeKind::Removable, || panic!("asked twice at once"));
    assert_eq!(second, Answer::NONE);
    go.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while lock(&asked.0)[&VolumeKind::Removable].asking && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let third = asked.ask(VolumeKind::Removable, || panic!("the answer is fresh"));
    assert_eq!(third, allowed);
}

#[test]
fn a_persons_read_counts_for_its_volume_only() {
    let base = std::env::temp_dir().join(format!("goat2-volume-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (one, two) = (base.join("one"), base.join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let _mounted = (mount(&one, Access::Unknown), mount(&two, Access::Unknown));
    assert!(!background_may_read(&one));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let folder = one.clone();
    let read = crate::fs_gate::probe_workspace(&one, move || std::fs::read_dir(folder).map(|_| ()));
    rt.block_on(read).unwrap().unwrap();
    assert!(background_may_read(&one));
    assert!(!background_may_read(&two), "another disk would still ask");
    let _ = std::fs::remove_dir_all(&base);
}

/// The real system calls: they answer in time and name no external volume for the home folder of a normal Mac.
#[cfg(target_os = "macos")]
#[test]
fn macos_answers_without_a_prompt() {
    assert!(system_mounts().iter().all(|v| v.mount != Path::new("/")));
    assert_eq!(volume_of(Path::new("/usr/bin/true")), None);
    let asked = Instant::now();
    let _ = Asked::default().ask(VolumeKind::Removable, || preflight(VolumeKind::Removable));
    assert!(asked.elapsed() < Duration::from_secs(2));
}

/// macOS has no permission for a second internal disk, so it can never say "allowed" and nothing would ever run there.
#[test]
fn an_internal_disk_needs_no_permission() {
    let base = std::env::temp_dir().join(format!("goat2-volume-internal-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let _mounted = test_hooks::mount_kind(&base, Access::Denied, VolumeKind::Internal);
    assert!(volume_of(&base).is_some(), "it still has its own limit");
    assert!(background_may_read(&base));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_question_that_panics_can_be_asked_again() {
    let asked = Asked::default();
    let answer = asked.ask(VolumeKind::Network, || panic!("the check broke (expected)"));
    assert_eq!(answer, Answer::NONE);
    let deadline = Instant::now() + Duration::from_secs(10);
    while lock(&asked.0)[&VolumeKind::Network].asking && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!lock(&asked.0)[&VolumeKind::Network].asking);
}

#[test]
fn startup_disk_cache_avoids_repeated_readlinks_and_preserves_symlink_security() {
    // The temp folder of macOS is behind a link, and a link is read again for every path.
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let base = temp.join(format!("goat2-volume-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (disk, startup, sibling) = (
        base.join("disk"),
        base.join("startup/project/a"),
        base.join("startup/project/b"),
    );
    std::fs::create_dir_all(&disk).unwrap();
    std::fs::create_dir_all(&startup).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();

    let _mounted = mount(&disk, Access::Denied);
    let snapshot = external_mounts_snapshot();

    let calls = RefCell::new(Vec::<PathBuf>::new());
    let counted_probe = |at: &Path| {
        calls.borrow_mut().push(at.to_path_buf());
        real_read_link(at)
    };
    // A cache of its own: a test that mounts something meanwhile starts the one of the whole program over.
    let cache = RwLock::default();
    let look = |path: &Path| volume_of_with_snapshot(path, &snapshot, &cache, counted_probe);

    // First lookup populates both the full-path cache and confirmed non-symlink prefixes.
    assert_eq!(look(&startup), None);
    assert!(
        !calls.borrow().is_empty(),
        "cold startup lookup should inspect components once"
    );
    calls.borrow_mut().clear();

    // Repeated lookup of the same startup-disk path hits the path cache with zero readlink syscalls.
    assert_eq!(look(&startup), None);
    assert!(
        calls.borrow().is_empty(),
        "warm startup lookup must not invoke readlink again: {:?}",
        calls.borrow()
    );

    // Sibling path reuses cached confirmed non-symlink ancestors and probes only its own leaf.
    assert_eq!(look(&sibling), None);
    assert_eq!(
        calls.borrow().as_slice(),
        std::slice::from_ref(&sibling),
        "sibling path should probe only the uncached leaf component"
    );
    calls.borrow_mut().clear();

    // A previously non-existent path is NOT cached as startup-disk, so creating a symlink into the
    // external volume afterwards is caught immediately (fail-closed, never probing inside the volume).
    let delayed_link = base.join("startup/project/worktree_link");
    let inside_delayed = delayed_link.join("nested/repo");
    assert_eq!(look(&inside_delayed), None);
    std::os::unix::fs::symlink(&disk, &delayed_link).unwrap();
    calls.borrow_mut().clear();
    let found = look(&inside_delayed);
    assert!(
        found.is_some(),
        "newly created symlink to external volume must be detected immediately"
    );
    let canonical_disk = plain(&std::fs::canonicalize(&disk).unwrap_or_else(|_| disk.clone()));
    assert!(
        calls
            .borrow()
            .iter()
            .all(|at| !at.starts_with(&canonical_disk)),
        "must never call readlink inside the external mount: {:?}",
        calls.borrow()
    );
    assert!(
        !background_may_read(&inside_delayed),
        "fail-closed TCC guard must still block background reads through symlink"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn mount_cache_reuses_within_ttl_and_bumps_generation_on_change() {
    // A counter of its own: a test that mounts something meanwhile raises the one of the whole program.
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    let mut cache = MountCache::new(&GENERATION);
    let fetches = RefCell::new(0usize);
    let v1 = volume("/Volumes/SSD", 1);
    let v2 = volume("/Volumes/NAS", 2);

    let call = |cache: &mut MountCache, ttl: Duration, vols: Option<Vec<Volume>>| {
        #[cfg(target_os = "macos")]
        {
            cache.snapshot_with_ttl(ttl, |_| {
                *fetches.borrow_mut() += 1;
                vols
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            cache.snapshot_with_ttl(ttl, || {
                *fetches.borrow_mut() += 1;
                vols
            })
        }
    };

    let s1 = call(&mut cache, Duration::from_secs(60), Some(vec![v1.clone()]));
    assert_eq!(*fetches.borrow(), 1);
    assert_eq!(s1.entries.len(), 1);

    // Within TTL: does not re-fetch and keeps the same generation.
    let s2 = call(&mut cache, Duration::from_secs(60), Some(vec![v2.clone()]));
    assert_eq!(*fetches.borrow(), 1);
    assert_eq!(s2.generation, s1.generation);
    assert_eq!(s2.entries.len(), 1);
    assert_eq!(s2.entries[0].volume, v1);

    // After TTL with unchanged mounts: re-fetches, keeps generation stable.
    let s3 = call(&mut cache, Duration::ZERO, Some(vec![v1.clone()]));
    assert_eq!(*fetches.borrow(), 2);
    assert_eq!(s3.generation, s1.generation);

    // Transient syscall error (`None`) keeps prior entries fail-closed instead of caching empty.
    let s_err = call(&mut cache, Duration::ZERO, None);
    assert_eq!(*fetches.borrow(), 3);
    assert_eq!(s_err.entries.len(), 1);
    assert_eq!(s_err.entries[0].volume, v1);

    // After TTL with changed mounts: updates entries and bumps generation.
    let s4 = call(&mut cache, Duration::ZERO, Some(vec![v1, v2.clone()]));
    assert_eq!(*fetches.borrow(), 4);
    assert!(s4.generation > s3.generation);
    assert_eq!(s4.entries.len(), 2);
    assert_eq!(s4.entries[1].volume, v2);
}

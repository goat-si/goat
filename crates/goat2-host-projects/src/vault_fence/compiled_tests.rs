use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

fn counting() -> (Arc<CompiledProfiles>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let compile: Compile = Arc::new(move |_: &Path, policy: &[u8]| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(policy.to_vec())
    });
    (CompiledProfiles::new(compile), count)
}

fn wait(profiles: &CompiledProfiles) {
    // discipline-allow: test-wall-clock only bounds a wait for a thread of this test
    let deadline = Instant::now() + Duration::from_secs(10);
    while profiles.is_working() {
        // discipline-allow: test-wall-clock the bound of that wait
        assert!(Instant::now() < deadline, "still compiling");
        // discipline-allow: test-fixed-sleep pause between two looks, with a deadline
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn key(number: usize) -> Key {
    Sha256::digest(number.to_be_bytes()).into()
}

fn finish(profiles: &CompiledProfiles, key: Key, profile: &[u8]) {
    drop(Done {
        all: profiles,
        key,
        profile: Some(profile.into()),
    });
}

#[test]
fn a_profile_is_kept_and_made_again_when_it_is_old() {
    let (profiles, _) = counting();
    let start = Instant::now();
    assert_eq!(profiles.look_up(key(1), start), (None, true));
    assert_eq!(
        profiles.look_up(key(1), start),
        (None, false),
        "one at a time"
    );
    finish(&profiles, key(1), b"first");
    let first = Some(Arc::from(*b"first"));
    let later = start + FRESH - Duration::from_secs(1);
    assert_eq!(profiles.look_up(key(1), later), (first.clone(), false));
    // The old one serves until there is a new one.
    assert_eq!(profiles.look_up(key(1), start + FRESH), (first, true));
    finish(&profiles, key(1), b"second");
    let second = Some(Arc::from(*b"second"));
    assert_eq!(profiles.look_up(key(1), start + FRESH), (second, false));
}

#[test]
fn few_run_at_once_and_the_one_unused_for_longest_goes() {
    let (profiles, _) = counting();
    let start = Instant::now();
    for number in 0..MOST_AT_ONCE {
        assert!(profiles.look_up(key(number), start).1);
    }
    assert!(!profiles.look_up(key(MOST_AT_ONCE), start).1);
    for number in 0..MOST {
        let now = start + Duration::from_millis(number as u64);
        profiles.look_up(key(number), now);
        finish(&profiles, key(number), b"x");
    }
    let now = start + Duration::from_secs(1);
    assert!(profiles.look_up(key(0), now).0.is_some(), "used again");
    assert!(profiles.look_up(key(MOST), now).1);
    assert_eq!(profiles.entries().len(), MOST);
    assert!(!profiles.entries().contains_key(&key(1)));
    assert!(profiles.entries().contains_key(&key(0)));
}

/// A failure is not asked for again with every start.
#[test]
fn a_launcher_that_cannot_compile_is_left_alone_for_a_while() {
    let compile: Compile = Arc::new(|_: &Path, _: &[u8]| panic!("said the test"));
    let profiles = CompiledProfiles::new(compile);
    let start = Instant::now();
    assert!(profiles.look_up(key(1), start).1);
    profiles.compile_in_the_background(Path::new("/launcher"), Vec::new(), key(1));
    wait(&profiles);
    assert_eq!(profiles.look_up(key(1), start), (None, false));
    assert!(profiles.look_up(key(1), start + FRESH).1);
}

#[cfg(target_os = "macos")]
#[test]
fn starts_in_different_work_folders_share_a_profile() {
    use goat2_engine_api::vault_fence::{FenceDecision, FenceScope, HostFence};

    let host = super::super::tests::Host::new();
    let (profiles, count) = counting();
    let compile = profiles.compile.clone();
    let fence = super::super::VaultFence::new(super::super::FenceConfig {
        compile,
        ..host.config()
    });
    let private = host.data.join("checkpoints/a.git");
    std::fs::create_dir_all(&private).unwrap();
    let decide = |name: &str, private_folders: &[&Path]| {
        let folder = host.home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let scope = FenceScope::Work {
            folder: &folder,
            private_folders,
        };
        assert!(matches!(fence.decide(scope), FenceDecision::Fenced(_)));
        wait(&fence.compiled);
    };
    decide("one", &[]);
    decide("two", &[]);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    decide("one", &[&private]);
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

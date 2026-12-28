use super::*;
use crate::pen::dial_policy::DialPolicy;
use crate::pen::direct_hints::{DirectHintStore, DirectHintStoreConfig};
use crate::pen::wire::ChannelTag;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A wall clock the test moves.
#[derive(Clone)]
struct Wall(Arc<AtomicU64>);

impl Wall {
    fn new() -> Self {
        Self(Arc::new(AtomicU64::new(1_000_000)))
    }
    fn advance(&self, d: Duration) {
        self.0.fetch_add(d.as_secs(), Ordering::SeqCst);
    }
    fn rewind(&self, d: Duration) {
        self.0.fetch_sub(d.as_secs(), Ordering::SeqCst);
    }
    fn clock(&self) -> WallClock {
        let me = self.clone();
        Arc::new(move || UNIX_EPOCH + Duration::from_secs(me.0.load(Ordering::SeqCst)))
    }
    /// The app started again on the file in `dir`.
    fn app(&self, dir: &tempfile::TempDir) -> StandbyBackoff {
        let b = StandbyBackoff::new(self.clock());
        b.attach(Arc::new(StandbyFile::new(
            dir.path().join(STANDBY_OFFLINE_FILE),
        )));
        b
    }
}

const SEC: Duration = Duration::from_secs(1);

/// One dial that a standby relay answers 4404.
fn offline(b: &StandbyBackoff, peer: &str) {
    let d = b.dial(peer);
    assert!(d.start(true));
    d.offline();
}

#[test]
fn the_wait_doubles_from_a_minute_to_an_hour_across_restarts() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    for want in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
        offline(&wall.app(&dir), "p");
        assert_eq!(wall.app(&dir).wait_left("p").as_secs(), want);
        wall.advance(Duration::from_secs(want) - SEC);
        assert!(!wall.app(&dir).dial("p").start(true), "{want} s hold");
        assert!(wall.app(&dir).dial("other").start(true));
        wall.advance(SEC);
    }
}

#[test]
fn a_primary_outage_shortens_the_wait_and_does_not_grow_it() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    offline(&wall.app(&dir), "p");
    let b = wall.app(&dir);
    assert!(!b.dial("p").start(false));
    wall.advance(STANDBY_OUTAGE_WAIT);
    assert!(!b.dial("p").start(true));
    let d = b.dial("p");
    assert!(d.start(false));
    d.offline();
    assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT);
}

#[test]
fn a_reached_machine_leaves_no_file_and_a_dial_under_way_cannot_bring_it_back() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    let b = wall.app(&dir);
    let (first, late) = (b.dial("p"), b.dial("p"));
    assert!(first.start(true) && late.start(true));
    first.offline();
    late.offline();
    assert_eq!(b.wait_left("p"), STANDBY_FIRST_WAIT, "counted once");
    b.dial("p").reached();
    assert!(!dir.path().join(STANDBY_OFFLINE_FILE).exists());
    late.offline();
    assert_eq!(b.wait_left("p"), Duration::ZERO);
    assert_eq!(wall.app(&dir).wait_left("p"), Duration::ZERO);
}

#[test]
fn a_clock_set_back_holds_a_machine_for_at_most_one_wait_even_across_restarts() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    offline(&wall.app(&dir), "p");
    wall.rewind(Duration::from_secs(5 * 24 * 3600));
    // a restart every 20 s, each of which reads the file again
    for _ in 0..3 {
        assert!(!wall.app(&dir).dial("p").start(true));
        wall.advance(20 * SEC);
    }
    assert!(wall.app(&dir).dial("p").start(true));
}

#[test]
fn a_damaged_or_exaggerated_file_is_bounded() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    let path = dir.path().join(STANDBY_OFFLINE_FILE);
    std::fs::write(&path, "{\"peers\":[{\"peer\"").unwrap();
    assert!(wall.app(&dir).dial("p").start(true));
    let far = format!(
        r#"{{"peers":[{{"peer":"p","waitSecs":{0},"nextAllowedUnixSecs":{0}}}]}}"#,
        u64::MAX
    );
    std::fs::write(&path, far).unwrap();
    assert_eq!(wall.app(&dir).wait_left("p"), STANDBY_MAX_WAIT);

    let b = wall.app(&dir);
    for i in 0..=STANDBY_MAX_PEERS {
        offline(&b, &i.to_string());
        wall.advance(Duration::from_secs(u64::from(i == 0)));
    }
    assert_eq!(
        StandbyFile::new(path).load().len(),
        STANDBY_MAX_PEERS,
        "the file stays bounded"
    );
    assert!(!b.dial(&STANDBY_MAX_PEERS.to_string()).start(true));
}

#[cfg(unix)]
#[test]
fn the_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    let path = dir.path().join(STANDBY_OFFLINE_FILE);
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    offline(&wall.app(&dir), "p");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_change_that_could_not_be_saved_holds_here_and_is_saved_with_the_next_use() {
    #[derive(Default)]
    struct Flaky {
        full: AtomicBool,
        saved: Mutex<Vec<StandbyEntry>>,
    }
    impl StandbyStore for Flaky {
        fn load(&self) -> Vec<StandbyEntry> {
            self.saved.lock().unwrap().clone()
        }
        fn save(&self, entries: &[StandbyEntry]) -> bool {
            if self.full.load(Ordering::SeqCst) {
                return false;
            }
            *self.saved.lock().unwrap() = entries.to_vec();
            true
        }
    }
    let (wall, store) = (Wall::new(), Arc::new(Flaky::default()));
    let b = StandbyBackoff::new(wall.clock());
    b.attach(store.clone());
    store.full.store(true, Ordering::SeqCst);
    offline(&b, "p");
    assert!(!b.dial("p").start(true));
    assert!(store.load().is_empty());
    store.full.store(false, Ordering::SeqCst);
    assert!(b.dial("q").start(true));
    assert_eq!(store.load().len(), 1);
    // and so is a removal
    store.full.store(true, Ordering::SeqCst);
    b.clear("p");
    assert_eq!(store.load().len(), 1);
    store.full.store(false, Ordering::SeqCst);
    assert!(b.dial("p").start(true));
    assert!(store.load().is_empty());
}

#[test]
fn a_machine_reached_before_the_file_was_read_stays_forgotten() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    offline(&wall.app(&dir), "p");
    offline(&wall.app(&dir), "q");
    let b = StandbyBackoff::new(wall.clock());
    b.clear("p");
    b.attach(Arc::new(StandbyFile::new(
        dir.path().join(STANDBY_OFFLINE_FILE),
    )));
    assert!(b.dial("p").start(true));
    assert!(!b.dial("q").start(true));
    let next = wall.app(&dir);
    assert_eq!(next.wait_left("p"), Duration::ZERO);
    assert_eq!(next.wait_left("q"), STANDBY_FIRST_WAIT);

    // A sign-out in the same moment leaves nothing in the file either.
    let b = StandbyBackoff::new(wall.clock());
    b.clear_all();
    b.attach(Arc::new(StandbyFile::new(
        dir.path().join(STANDBY_OFFLINE_FILE),
    )));
    assert!(b.dial("q").start(true));
    assert!(!dir.path().join(STANDBY_OFFLINE_FILE).exists());
}

#[test]
fn a_dial_under_way_when_the_file_is_read_goes_on_under_the_saved_wait() {
    let (wall, dir) = (Wall::new(), tempfile::tempdir().unwrap());
    for wait in [60, 120] {
        offline(&wall.app(&dir), "p");
        wall.advance(Duration::from_secs(wait));
    }
    offline(&wall.app(&dir), "p");
    let b = StandbyBackoff::new(wall.clock());
    b.expect_store();
    let early = b.dial("p");
    assert!(!early.loaded().is_canceled());
    assert!(early.start(true), "nothing is known yet");
    b.attach(Arc::new(StandbyFile::new(
        dir.path().join(STANDBY_OFFLINE_FILE),
    )));
    assert!(b.dial("p").loaded().is_canceled());
    assert!(!b.dial("p").start(true));
    early.offline();
    assert_eq!(b.wait_left("p"), 4 * STANDBY_FIRST_WAIT, "not started over");
}

/// The apps open the direct address file before they dial. That alone keeps the waits between runs.
#[test]
fn opening_the_direct_address_file_loads_the_waits_and_forgetting_a_machine_drops_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let peer = "a-machine-of-this-test-only";
    let entry = StandbyEntry {
        peer: peer.into(),
        wait_secs: 3600,
        next_allowed_unix_secs: u64::MAX,
    };
    assert!(StandbyFile::new(dir.path().join(STANDBY_OFFLINE_FILE)).save(&[entry]));
    let store = DirectHintStore::open(DirectHintStoreConfig {
        path: Some(dir.path().join("direct-addrs.json")),
        channel: ChannelTag::Release,
        allow_loopback: false,
        now_ms: Arc::new(|| 1_000),
    });
    assert!(store.wait_loaded(Duration::from_secs(10)));
    let standby = DialPolicy::process().standby();
    assert!(!standby.dial(peer).start(true));
    store.forget(peer).unwrap();
    assert_eq!(standby.wait_left(peer), Duration::ZERO);
}

//! The unlinked probe against a machine that is online in Pen but runs no GOAT: it slows down to one probe a minute,
//! and anything that suggests GOAT may run there now brings it back.

use super::*;

const TEN_MINUTES: Duration = Duration::from_secs(600);
const AT_ONCE: Duration = Duration::from_secs(1);

struct Probed {
    opens: AtomicU64,
    /// The status it answers, or nothing listens.
    status: Mutex<Option<PeerHostStatus>>,
}

impl PeerTransport for Probed {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        self.opens.fetch_add(1, Ordering::SeqCst);
        ScriptedStatusTransport {
            device: "device-a".into(),
            calls: Mutex::default(),
            fallback_outcome: self.status.lock().unwrap().clone(),
        }
        .open(target)
    }
}

impl Probed {
    /// Probes opened while the paused clock runs `d` forward.
    async fn during(&self, d: Duration) -> u64 {
        let before = self.opens.load(Ordering::SeqCst);
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(d).await;
        self.opens.load(Ordering::SeqCst) - before
    }
}

fn mesh() -> (Arc<PenLinks>, Arc<Probed>) {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let probed = Arc::new(Probed {
        opens: AtomicU64::new(0),
        status: Mutex::new(None),
    });
    let pen = PenLinks::with_transport(
        probed.clone(),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.sync(&[member(A)]);
    (pen, probed)
}

#[tokio::test(start_paused = true)]
async fn a_machine_without_goat_is_probed_once_a_minute_until_something_changes() {
    let (pen, probed) = mesh();
    let _observer = pen.acquire_observer();
    let first = probed.during(TEN_MINUTES).await;
    println!("machine without GOAT, observed for 10 minutes: {first} probes");
    assert!((9..=13).contains(&first), "{first} probes in 10 minutes");

    let second = pen.acquire_observer();
    assert_eq!(probed.during(AT_ONCE).await, 1, "a new observer");
    assert!(probed.during(TEN_MINUTES).await <= 13);
    drop(second);
    assert_eq!(probed.during(AT_ONCE).await, 0, "an observer that left");

    let mut offline = member(A);
    offline.online = false;
    pen.sync(&[offline]);
    assert_eq!(probed.during(TEN_MINUTES).await, 0, "offline");
    pen.sync(&[member(A)]);
    assert_eq!(probed.during(AT_ONCE).await, 1, "back online");
    assert!(probed.during(TEN_MINUTES).await <= 13);

    // Its GOAT started and opened a stream to us: the next sweep asks it.
    pen.note_inbound_stream(A);
    assert_eq!(probed.during(DEFAULT_UNLINKED_PROBE_INTERVAL).await, 1);
    pen.stop();
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_answers_again_keeps_the_ordinary_probe_rate() {
    let (pen, probed) = mesh();
    let _observer = pen.acquire_observer();
    assert!(probed.during(TEN_MINUTES).await <= 13);
    *probed.status.lock().unwrap() = Some(sample_peer_status("device-a", T));
    // Its next probe comes within the longest wait, and from then on it is probed as before.
    probed.during(Duration::from_secs(76)).await;
    assert_eq!(state_of(&pen, "device-a"), MachineState::Online);
    let probes = probed.during(TEN_MINUTES).await;
    assert!((38..=41).contains(&probes), "{probes} probes");
    pen.stop();
}

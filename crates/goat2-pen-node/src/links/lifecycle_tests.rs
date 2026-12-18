//! The links' lifecycle rules on a real daemon core (no network): the task tracker aborts what is left when its drain
//! is dropped and admits nothing after it closed; no new uplink starts once P2-A marked the D7a state, even before it
//! stopped the driver; a failed relay save changes nothing and an identical retry saves; a `state.lock` held by
//! another process never keeps the mesh writer from the fail-closed transition.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::uplink::AcceptQueue;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::STATE_LOCK;
use goat2_pen_store::mesh_file::MeshFile;

use super::plan::LEARNED_RELAYS_FILE;
use super::{LinkOptions, Links, LinksLane};
use crate::runtime::{Core, Daemon, Options};

const WAIT: Duration = Duration::from_secs(10);

/// Waits (bounded) until `f` holds, yielding to the runtime between looks.
async fn until(what: &str, f: impl Fn() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !f() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}: not reached in time"));
}

fn dead_url() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", l.local_addr().unwrap())
}

struct Node {
    dir: tempfile::TempDir,
    home: Home,
    core: Arc<Core>,
    links: Arc<Links>,
    _daemon: Daemon,
}

/// A daemon core on a scratch home with the links installed and the uplinks started (no control socket, no tasks).
fn node(relays: &[String], fallback: Option<Vec<String>>) -> Node {
    node_with(relays, fallback, |_| {})
}

fn node_with(
    relays: &[String],
    fallback: Option<Vec<String>>,
    f: impl FnOnce(&mut LinkOptions),
) -> Node {
    let dir = tempfile::Builder::new()
        .prefix("p2c-unit-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut c = Config::default();
    c.set_relays(relays);
    home.save_config(&c).unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    let mut o = Options::new(home.clone());
    o.log = Arc::new(|_| {});
    o.zero_relay_anonymous = false;
    let mut d = Daemon::new(o).unwrap();
    let mut lo = LinkOptions::new(ChannelTag::Release, false);
    lo.fallback_relays = fallback;
    f(&mut lo);
    let lane = LinksLane::new(lo);
    d.install(&lane).unwrap();
    let core = Arc::clone(d.core());
    core.start_uplinks();
    Node {
        dir,
        home,
        core,
        links: Arc::clone(lane.links()),
        _daemon: d,
    }
}

#[tokio::test]
async fn a_dropped_drain_aborts_the_tasks_left_and_nothing_starts_after_it_closed() {
    let links = Links::new(
        LinkOptions::new(ChannelTag::Release, false),
        AcceptQueue::new(),
    );
    assert!(links.spawn(std::future::pending()));
    assert_eq!(links.running_tasks(), 1);
    let l = Arc::clone(&links);
    let drain = tokio::spawn(async move { l.drain().await });
    until("tracker closed", || !links.spawn(async {})).await;
    assert_eq!(
        links.running_tasks(),
        1,
        "the pending task still runs while the drain waits"
    );
    drain.abort();
    assert!(drain.await.unwrap_err().is_cancelled());
    until("aborted", || links.running_tasks() == 0).await;

    // a drain that is not dropped returns once the last task ended
    let links = Links::new(
        LinkOptions::new(ChannelTag::Release, false),
        AcceptQueue::new(),
    );
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    assert!(links.spawn(async move {
        let _ = rx.await;
    }));
    let l = Arc::clone(&links);
    let drain = tokio::spawn(async move { l.drain().await });
    until("tracker closed", || !links.spawn(async {})).await;
    assert!(!drain.is_finished());
    tx.send(()).unwrap();
    tokio::time::timeout(WAIT, drain).await.unwrap().unwrap();
    assert_eq!(links.running_tasks(), 0);
}

#[tokio::test]
async fn no_uplink_starts_once_the_node_is_marked_failed_closed_before_the_driver_stopped() {
    let (a, b) = (dead_url(), dead_url());
    let list = Some(vec![a.clone(), b.clone()]);
    // control: an admitting node opens the fallback uplink
    let open = node(std::slice::from_ref(&a), list.clone());
    assert_eq!(open.links.running_tasks(), 1);
    open.links.set_fallback(&open.core, true);
    assert_eq!(open.links.running_tasks(), 2);

    let n = node(std::slice::from_ref(&a), list);
    assert_eq!(n.links.running_tasks(), 1);
    // P2-A's first step of the transition, before it takes the lifecycle lock to stop the driver
    assert!(n.core.close_admission("test").is_some());
    n.links.set_fallback(&n.core, true);
    n.links.note_member_relay(&b);
    n.links.redial_uplinks(&n.core);
    assert_eq!(n.links.running_tasks(), 1, "no new uplink");
    assert_eq!(n.links.lock().slots.len(), 1);
    assert!(n.links.learned().is_empty());
    assert!(!n.home.path(LEARNED_RELAYS_FILE).exists());
    let err = n
        .links
        .set_relays(&n.core, &[a.clone(), b.clone()])
        .await
        .unwrap_err();
    assert_eq!(err, "this node failed closed: test");
    assert_eq!(n.home.load_config().unwrap().relay_list(), vec![a]);
}

#[tokio::test]
async fn a_failed_relay_save_changes_nothing_and_the_same_change_retried_is_saved() {
    let n = node(&[], None);
    let pen = n.dir.path().join("pen");
    let url = dead_url();
    std::fs::set_permissions(&pen, std::fs::Permissions::from_mode(0o500)).unwrap();
    let err = n
        .links
        .set_relays(&n.core, std::slice::from_ref(&url))
        .await;
    std::fs::set_permissions(&pen, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(err.is_err(), "the save into a read-only home fails");
    assert!(
        n.core.config().relay_list().is_empty(),
        "the held config is unchanged"
    );
    assert!(n.links.lock().slots.is_empty(), "no uplink started");
    n.links
        .set_relays(&n.core, std::slice::from_ref(&url))
        .await
        .unwrap();
    assert_eq!(
        n.home.load_config().unwrap().relay_list(),
        vec![url.clone()]
    );
    assert_eq!(n.core.config().relay_list(), vec![url]);
    assert_eq!(n.links.lock().slots.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_state_lock_never_keeps_the_fail_closed_transition_waiting() {
    let n = node(&[], None);
    let held = goat2_pen_store::lock::wait_lock(&n.home.path(STATE_LOCK)).unwrap();
    let (links, core, url) = (Arc::clone(&n.links), Arc::clone(&n.core), dead_url());
    let change = tokio::spawn(async move { links.set_relays(&core, &[url]).await });
    // the change waits for state.lock without holding the mesh writer: the transition completes
    let core = Arc::clone(&n.core);
    tokio::time::timeout(
        WAIT,
        tokio::task::spawn_blocking(move || core.enter_fail_closed("test")),
    )
    .await
    .expect("the fail-closed transition did not wait for state.lock")
    .unwrap();
    let r = tokio::time::timeout(WAIT, change).await.unwrap().unwrap();
    assert_eq!(r.unwrap_err(), "this node failed closed: test");
    drop(held);
    assert!(n.home.load_config().unwrap().relay_list().is_empty());
    assert!(n.core.config().relay_list().is_empty());
}

#[tokio::test]
async fn an_uplink_in_backoff_never_dials_again_once_the_node_is_marked_failed_closed() {
    use goat2_pen_net::clock::{ManualClock, fixed_jitter};
    use goat2_pen_net::socket::NetEnv;
    use std::sync::atomic::{AtomicUsize, Ordering};
    // a relay address that takes each connection and drops it: every dial fails before the upgrade
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let connects = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&connects);
    let acceptor = tokio::spawn(async move {
        while let Ok((c, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(c);
        }
    });
    let clock = ManualClock::new();
    let mut net = NetEnv::system().with_clock(Arc::clone(&clock) as _);
    net.jitter = fixed_jitter(1000);
    let n = node_with(std::slice::from_ref(&url), None, |o| o.net = net);
    until("first connect", || connects.load(Ordering::SeqCst) == 1).await;
    // the failed dial waits out its first backoff step (500 ms, top of the jitter window) on the injected clock
    tokio::time::timeout(WAIT, clock.wait_for_next_sleep(Duration::from_millis(500)))
        .await
        .expect("the uplink waits out its backoff");
    // P2-A's first step of the transition; the driver is not stopped yet
    assert!(n.core.close_admission("test").is_some());
    clock.advance(Duration::from_secs(1));
    until("the uplink task ended", || n.links.running_tasks() == 0).await;
    assert_eq!(
        connects.load(Ordering::SeqCst),
        1,
        "no dial after the D7a mark"
    );
    acceptor.abort();
}

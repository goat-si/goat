//! Nothing starts behind the fence while GOAT installs a program, and no install begins while something runs there.

use std::time::Duration;

use goat2_engine_api::vault_fence::{
    FenceDecision, FenceFailure, FenceScope, HostFence, hold_for_install,
};

use super::super::{SessionFence, SessionRefusal};
use super::sessions::start;
use super::{Host, session};

#[test]
fn nothing_starts_behind_the_fence_during_an_install() {
    let host = Host::new();
    let fence = host.fence();
    fence.prepare();
    let hold = fence.hold_for_install().unwrap();
    // A second install can run beside it, and its end does not let agents start.
    let second = fence.hold_for_install().unwrap();
    let copy = hold.clone();
    drop((hold, second));
    // The fence of a setting that went off and on belongs to the same process.
    for fence in [&fence, &host.fence()] {
        fence.prepare();
        match fence.decide(FenceScope::Startup) {
            FenceDecision::Refuse(error) => assert_eq!(error.failure, FenceFailure::InstallRuns),
            other => panic!("{other:?}"),
        }
        match fence.for_session(&session("t1")) {
            SessionFence::Refuse(SessionRefusal::Fence(error)) => {
                assert!(error.to_string().contains("installing"), "{error}");
            }
            other => panic!("{other:?}"),
        }
    }
    drop(copy);
    let _session = start(&fence, "t1");
}

/// The install begins between the policy of a session and its entry in the list.
#[test]
fn an_install_and_a_session_never_both_begin() {
    let host = Host::new();
    let fence = host.fence();
    fence.prepare();
    let (other, (held, is_held)) = (fence.clone(), std::sync::mpsc::channel());
    *host.running.before_next.lock().unwrap() = Some(Box::new(move || {
        held.send(other.hold_for_install()).unwrap();
    }));
    let refused = fence.for_session(&session("t1"));
    assert!(matches!(refused, SessionFence::Refuse(_)), "{refused:?}");
    let hold = is_held.recv().unwrap();
    assert!(hold.is_some() && !fence.is_fenced("t1"));
}

#[test]
fn an_install_that_panics_lets_agents_start_again() {
    let host = Host::new();
    let fence = host.fence();
    fence.prepare();
    let hold = fence.hold_for_install().unwrap();
    let ended = std::thread::spawn(move || {
        let _hold = hold;
        panic!("the installer's task");
    });
    assert!(ended.join().is_err());
    let _session = start(&fence, "t1");
}

#[tokio::test]
async fn an_install_waits_for_a_moment_and_not_for_a_session() {
    let host = Host::new();
    let fence = host.fence();
    let (_, state) = start(&fence, "t1");
    assert!(fence.hold_for_install().is_none());
    let limit = Duration::from_millis(120);
    assert!(hold_for_install(&*fence, limit).await.is_none());
    let ends = async {
        tokio::task::yield_now().await;
        drop(state);
    };
    let waits = hold_for_install(&*fence, Duration::from_secs(60));
    let (hold, ()) = tokio::join!(waits, ends);
    assert!(hold.is_some());
}

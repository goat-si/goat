//! Which `4401` closes revoke an environment: only the node's authenticated "unlisted".

use crate::rpc::multiplexer::RpcMultiplexer;
use crate::rpc::types::{RpcError, WS_CLOSE_REVOKED};

fn attached() -> (RpcMultiplexer, u64) {
    let mut mux = RpcMultiplexer::with_defaults();
    let epoch = mux.attach_socket("env", "sock-1").unwrap().attachment_epoch;
    (mux, epoch)
}

#[test]
fn a_passing_4401_lets_the_next_socket_attach() {
    for refusal in [None, Some("unregistered"), Some("a later reason"), Some("")] {
        let (mut mux, epoch) = attached();
        let report = mux
            .on_socket_closed_with_refusal("env", "sock-1", epoch, Some(WS_CLOSE_REVOKED), refusal)
            .unwrap();
        assert!(report.was_active, "{refusal:?}");
        assert!(!report.revoked, "{refusal:?}");
        assert!(!mux.is_revoked("env"), "{refusal:?}");
        let next = mux.attach_socket("env", "sock-2");
        assert!(next.is_ok(), "{refusal:?}: {next:?}");
    }
}

#[test]
fn a_close_code_alone_never_revokes() {
    let (mut mux, epoch) = attached();
    let report = mux
        .on_socket_closed("env", "sock-1", epoch, Some(WS_CLOSE_REVOKED))
        .unwrap();
    assert!(!report.revoked);
    assert!(mux.attach_socket("env", "sock-2").is_ok());
}

#[test]
fn an_unlisted_4401_revokes_until_it_is_cleared() {
    let (mut mux, epoch) = attached();
    let report = mux
        .on_socket_closed_with_refusal(
            "env",
            "sock-1",
            epoch,
            Some(WS_CLOSE_REVOKED),
            Some("unlisted"),
        )
        .unwrap();
    assert!(report.revoked);
    assert!(matches!(
        mux.attach_socket("env", "sock-2"),
        Err(RpcError::Revoked { .. })
    ));
    assert!(mux.attach_socket("other", "sock-3").is_ok());
    assert!(mux.clear_revocation("env").unwrap());
    assert!(mux.attach_socket("env", "sock-2").is_ok());
}

#[test]
fn unlisted_revokes_only_with_4401_on_the_live_attachment() {
    let (mut mux, epoch) = attached();
    let stale = mux
        .on_socket_closed_with_refusal(
            "env",
            "sock-1",
            epoch + 1,
            Some(WS_CLOSE_REVOKED),
            Some("unlisted"),
        )
        .unwrap();
    assert!(!stale.was_active && !stale.revoked);
    let other_code = mux
        .on_socket_closed_with_refusal("env", "sock-1", epoch, Some(4403), Some("unlisted"))
        .unwrap();
    assert!(other_code.was_active && !other_code.revoked);
    assert!(mux.attach_socket("env", "sock-2").is_ok());
}

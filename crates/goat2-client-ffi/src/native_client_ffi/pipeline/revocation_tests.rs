//! A Pen close through the native client: only the node's "unlisted" `4401` stops later sockets.

use std::sync::Arc;

use super::MegazordInner;
use crate::native_client_ffi::pen_bridge::InternalPenSocketBridge;
use crate::native_client_ffi::types::default_native_client_config;
use crate::pen_transport_ffi::{PenCloseEvent, PenPathKind, PenSocketListener};

/// Opens a managed socket, closes it with `4401` and `refusal`, and dials again.
fn redial_after_4401(refusal: Option<&str>) -> (Vec<String>, bool) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("conversations.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        path.to_string_lossy().into_owned(),
    ))
    .expect("inner");
    let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env".into(), 10_000);
    bridge
        .on_open("sock-1".into(), 1, PenPathKind::Relay)
        .expect("on_open");
    let attached = inner.rpc.snapshot().expect("snapshot").attached_sockets;
    assert_eq!(attached.len(), 1, "the first socket attached");
    bridge
        .on_close(PenCloseEvent {
            socket_id: "sock-1".into(),
            generation: 1,
            code: 4401,
            reason: "closed".into(),
            clean: true,
            refusal_reason: refusal.map(Into::into),
            error: None,
        })
        .expect("on_close");
    let snapshot = inner.rpc.snapshot().expect("snapshot");
    assert!(snapshot.attached_sockets.is_empty(), "the socket detached");
    let next = inner.attach_socket_internal("env", "sock-2", 20_000);
    (snapshot.revoked_environments, next.is_ok())
}

#[test]
fn a_host_that_restarts_is_reachable_again_without_a_new_process() {
    for refusal in [None, Some("unregistered")] {
        let (revoked, attached) = redial_after_4401(refusal);
        assert!(revoked.is_empty(), "{refusal:?} revoked {revoked:?}");
        assert!(attached, "{refusal:?} kept the next socket out");
    }
}

#[test]
fn a_host_that_no_longer_lists_this_device_stays_revoked() {
    let (revoked, attached) = redial_after_4401(Some("unlisted"));
    assert_eq!(revoked, ["env"]);
    assert!(!attached);
}

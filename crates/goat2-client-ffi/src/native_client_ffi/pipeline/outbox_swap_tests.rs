//! A socket that takes over from an attached one gives the message in flight its attempt back, without a call of the app.

use std::sync::Arc;

use super::MegazordInner;
use crate::composer_outbox_ffi::{FfiOutboxEnqueueRequest, FfiOutboxEntryKind};
use crate::native_client_ffi::pen_bridge::InternalPenSocketBridge;
use crate::native_client_ffi::types::default_native_client_config;
use crate::pen_transport_ffi::{PenPathKind, PenSocketListener};

const ENV: &str = "env";

/// Opens a socket the way an app does: over a managed Pen socket, or by attaching one of its own.
fn open(inner: &Arc<MegazordInner>, managed: bool, socket_id: &str, now_ms: u64) -> u64 {
    if managed {
        InternalPenSocketBridge::new(Arc::downgrade(inner), ENV.into(), now_ms)
            .on_open(socket_id.into(), 1, PenPathKind::Relay)
            .expect("on_open");
    } else {
        inner
            .attach_socket_internal(ENV, socket_id, now_ms)
            .expect("attach");
    }
    let attached = inner.rpc.snapshot().expect("snapshot").attached_sockets;
    assert_eq!(attached.len(), 1);
    attached[0].attachment_epoch
}

/// The attempts of a message that was in flight when the second socket attached.
fn attempts_after(managed: bool, closed_before: bool) -> u32 {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("conversations.sqlite");
    let inner = MegazordInner::new(default_native_client_config(
        path.to_string_lossy().into_owned(),
    ))
    .expect("inner");
    let epoch = open(&inner, managed, "sock-1", 10_000);
    inner
        .composer_outbox
        .enqueue_outbox_entry(
            FfiOutboxEnqueueRequest {
                entry_id: "e1".into(),
                client_request_id: "req-e1".into(),
                environment_id: ENV.into(),
                scope_id: "thr-1".into(),
                kind: FfiOutboxEntryKind::ThreadMessage,
                payload_json: "{\"text\":\"hi\"}".into(),
                attachment_paths: Vec::new(),
                tombstone_epoch: None,
            },
            10_100,
        )
        .expect("enqueue");
    let send = |epoch, now_ms| {
        inner
            .composer_outbox
            .take_ready_for_dispatch(ENV.into(), epoch, now_ms, 10)
            .expect("dispatch")
    };
    assert_eq!(send(epoch, 10_200)[0].attempt_count, 1);
    if closed_before {
        inner
            .on_socket_closed_internal(ENV, "sock-1", epoch, Some(1006), "lost".into(), 10_300)
            .expect("closed");
    }
    let next = open(&inner, managed, "sock-2", 11_000);
    assert!(next > epoch);
    let again = send(next, 11_100);
    assert_eq!(again[0].client_request_id, "req-e1");
    again[0].attempt_count
}

#[test]
fn a_clean_swap_costs_no_attempt_through_both_attach_paths() {
    for managed in [true, false] {
        assert_eq!(attempts_after(managed, false), 1, "managed: {managed}");
    }
}

#[test]
fn a_reconnect_after_a_lost_socket_still_counts() {
    for managed in [true, false] {
        assert_eq!(attempts_after(managed, true), 2, "managed: {managed}");
    }
}

//! Isolated-process integration test for persistent `PenDirectHintCache` wiring through
//! `NativeClientHandle`, `PenTransportManager`, and `PenHttpMedia`.
//!
//! Runs in its own test binary so process-global `pen_direct_hint_cache_open` ownership never
//! leaks into `--lib` unit tests.

use std::sync::Arc;

use goat2_client_ffi::native_client_ffi::{
    FfiNativeClientError, NativeClientHandle, default_native_client_config,
};
use goat2_client_ffi::pen_http_media_ffi::{PenHttpMedia, default_pen_http_media_config};
use goat2_client_ffi::{
    PenChannel, PenDirectHintCache, PenTransportError, PenTransportManager,
    default_pen_transport_config, pen_new_identity,
};

#[test]
fn native_client_direct_hints_path_wires_pen_transport_and_pen_http_media_and_survives_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conv_path = dir.path().join("conversations.sqlite");
    let hints_path = dir.path().join("goat-pen-direct-addrs.json");
    let hints_str = hints_path.to_string_lossy().into_owned();

    // 1. Before any direct_hints_path is opened, PenHttpMedia::new starts without a hint cache.
    let media_before = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
    assert!(!media_before.has_direct_hint_cache());
    media_before.shutdown();

    // 2. Invalid config fails before latching process-wide direct hint owner or PenHttpMedia.
    let mut bad_cap_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    bad_cap_cfg.direct_hints_path = Some(hints_str.clone());
    bad_cap_cfg.pen_transport.max_active_sockets = 0;
    assert!(matches!(
        NativeClientHandle::new(bad_cap_cfg),
        Err(FfiNativeClientError::InvalidConfig { .. })
    ));
    let media_still_none = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
    assert!(!media_still_none.has_direct_hint_cache());
    media_still_none.shutdown();

    // 3. Valid direct_hints_path wires the EXACT SAME Arc<PenDirectHintCache> into both
    //    PenTransportManager and PenHttpMedia (matching channel only) and persists learned IPs.
    let mut wired_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    wired_cfg.direct_hints_path = Some(hints_str.clone());
    let handle = NativeClientHandle::new(wired_cfg).expect("wired native client handle");
    assert!(handle.pen_transport().stats().direct_hint_cache);

    let pen_cache = handle
        .pen_transport()
        .direct_hint_cache()
        .expect("pen transport must expose shared PenDirectHintCache");
    let media_release = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
    assert!(media_release.has_direct_hint_cache());
    let media_cache = media_release
        .direct_hint_cache()
        .expect("PenHttpMedia::new must inherit shared PenDirectHintCache");
    assert!(
        Arc::ptr_eq(&pen_cache, &media_cache),
        "PenTransportManager and PenHttpMedia must share the exact same PenDirectHintCache"
    );
    let media_dev = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Dev));
    assert!(
        !media_dev.has_direct_hint_cache(),
        "Release hint cache must not leak into Dev PenHttpMedia"
    );
    media_dev.shutdown();

    // Record a learned LAN direct IP through the shared cache and verify on-disk persistence.
    let node = pen_new_identity().expect("node id");
    let phone = pen_new_identity().expect("phone id");
    let tok = pen_cache.dial_token(node.node_id.clone());
    let resv = pen_cache.observe_shared(
        tok.clone(),
        node.node_id.clone(),
        node.noise_pub_b64.clone(),
        phone.noise_pub_b64.clone(),
        "relay".into(),
        String::new(),
        false,
    );
    assert!(!resv.is_empty());
    pen_cache.complete_shared(
        resv,
        tok,
        node.node_id.clone(),
        node.noise_pub_b64.clone(),
        phone.noise_pub_b64.clone(),
        true,
        "ws://10.0.0.42:7000".into(),
        String::new(),
    );
    // Flush the background store writer barrier on an unrelated node id so the file is
    // synchronously published to disk without disturbing `node`'s learned hints.
    pen_cache
        .forget_stored_before("barrier-flush-node".into(), 0)
        .expect("flush direct hint store barrier");
    assert!(
        std::fs::read_to_string(&hints_path)
            .expect("hints file persisted")
            .contains("ws://10.0.0.42:7000")
    );

    media_release.shutdown();
    drop(media_release);
    drop(media_cache);
    drop(pen_cache);
    let _ = handle.shutdown(1_000);
    drop(handle);

    // 4. Cold-start reload directly from disk proves learned LAN IPs survive process restart.
    let reloaded = PenDirectHintCache::open_loopback_for_test(hints_path);
    assert!(reloaded.wait_loaded(10_000));
    let reload_tok = reloaded.dial_token(node.node_id.clone());
    let disk_hints_json =
        reloaded.shared_hints(reload_tok, node.node_id.clone(), node.noise_pub_b64.clone());
    assert!(
        disk_hints_json.contains("10.0.0.42:7000"),
        "learned LAN direct IP must reload from disk across cold start: {disk_hints_json}"
    );

    // 5. Re-opening NativeClientHandle via pen_transport.direct_hints_path reuses the shared cache
    //    in both PenTransportManager and a freshly constructed PenHttpMedia.
    let mut restart_cfg = default_native_client_config(conv_path.to_string_lossy().into_owned());
    restart_cfg.pen_transport.direct_hints_path = Some(hints_str.clone());
    let restarted = NativeClientHandle::new(restart_cfg).expect("restarted native client handle");
    assert!(restarted.pen_transport().stats().direct_hint_cache);
    let restarted_cache = restarted
        .pen_transport()
        .direct_hint_cache()
        .expect("restarted cache");
    let tok2 = restarted_cache.dial_token(node.node_id.clone());
    let hints_json =
        restarted_cache.shared_hints(tok2, node.node_id.clone(), node.noise_pub_b64.clone());
    assert!(
        hints_json.contains("10.0.0.42:7000"),
        "learned LAN direct IP must survive handle restart: {hints_json}"
    );
    let media_restarted = PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release));
    assert!(Arc::ptr_eq(
        &restarted_cache,
        &media_restarted.direct_hint_cache().expect("media cache")
    ));
    media_restarted.shutdown();
    let _ = restarted.shutdown(2_000);
    drop(restarted);

    // 6. Direct PenTransportManager::new honors direct_hints_path and rejects a second file.
    let mut direct_pen_cfg = default_pen_transport_config();
    direct_pen_cfg.direct_hints_path = Some(hints_str);
    let direct_mgr = PenTransportManager::new(direct_pen_cfg).expect("direct pen manager");
    assert!(direct_mgr.stats().direct_hint_cache);
    direct_mgr.shutdown();

    let mut other_pen_cfg = default_pen_transport_config();
    other_pen_cfg.direct_hints_path = Some(
        dir.path()
            .join("second.json")
            .to_string_lossy()
            .into_owned(),
    );
    assert!(matches!(
        PenTransportManager::new(other_pen_cfg),
        Err(PenTransportError::InvalidArgument { .. })
    ));
}

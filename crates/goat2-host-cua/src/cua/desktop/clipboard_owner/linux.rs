//! Linux clipboard change counters (Wayland data-control + X11 XFixes).
//!
//! Never reads clipboard contents: only counts selection-owner change notifications so same-cell
//! clipboard ownership works on Linux X11, XWayland, and Wayland compositors exposing
//! `ext_data_control_manager_v1` or `zwlr_data_control_manager_v1`. Every unavailable, headless,
//! or disconnected path fails closed with `None`.

#[cfg(any(target_os = "linux", all(unix, test)))]
#[path = "linux/wayland.rs"]
pub(super) mod wayland_wire;

#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::{wayland_wire, x11 as x11_fixes};

    const SYNC_TIMEOUT: Duration = Duration::from_millis(250);

    enum ActiveWatcher {
        Wayland(wayland_wire::WaylandSyncClient),
        X11(x11_fixes::X11SyncClient),
    }

    impl ActiveWatcher {
        fn sync_count(&self) -> Option<i64> {
            match self {
                Self::Wayland(w) => w.sync_count(SYNC_TIMEOUT),
                Self::X11(x) => x.sync_count(SYNC_TIMEOUT),
            }
        }
    }

    struct WatcherState {
        watcher: Option<ActiveWatcher>,
        next_epoch: i64,
        last_failed_at: Option<Instant>,
    }

    static WATCHER: OnceLock<Mutex<WatcherState>> = OnceLock::new();
    const RETRY_COOLDOWN: Duration = Duration::from_secs(2);
    const EPOCH_STEP: i64 = 1_000_000;

    fn wayland_socket_path() -> Option<PathBuf> {
        let display = std::env::var("WAYLAND_DISPLAY").ok()?;
        let display = display.trim();
        if display.is_empty() {
            return None;
        }
        let path = PathBuf::from(display);
        if path.is_absolute() {
            Some(path)
        } else {
            let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
            if runtime.trim().is_empty() {
                return None;
            }
            Some(PathBuf::from(runtime).join(display))
        }
    }

    fn start_wayland_watcher(initial: i64) -> Option<ActiveWatcher> {
        let socket = wayland_socket_path()?;
        let stream = UnixStream::connect(socket).ok()?;
        let bound = wayland_wire::handshake_and_bind(stream)?;
        wayland_wire::WaylandSyncClient::spawn(bound, initial).map(ActiveWatcher::Wayland)
    }

    pub(in crate::cua::desktop::clipboard_owner) fn system_change_count() -> Option<i64> {
        let state = WATCHER.get_or_init(|| {
            Mutex::new(WatcherState {
                watcher: None,
                next_epoch: 1,
                last_failed_at: None,
            })
        });
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = guard.watcher.as_ref() {
            if let Some(count) = active.sync_count() {
                return Some(count);
            }
            guard.watcher = None;
            guard.next_epoch = guard.next_epoch.saturating_add(EPOCH_STEP);
        }
        if guard
            .last_failed_at
            .is_some_and(|at| at.elapsed() < RETRY_COOLDOWN)
        {
            return None;
        }
        let initial = guard.next_epoch;
        let started = start_wayland_watcher(initial)
            .or_else(|| x11_fixes::start(initial).map(ActiveWatcher::X11));
        match started {
            Some(active) => {
                if let Some(value) = active.sync_count() {
                    guard.watcher = Some(active);
                    guard.last_failed_at = None;
                    Some(value)
                } else {
                    guard.next_epoch = guard.next_epoch.saturating_add(EPOCH_STEP);
                    guard.last_failed_at = Some(Instant::now());
                    None
                }
            }
            None => {
                guard.last_failed_at = Some(Instant::now());
                None
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn system_change_count() -> Option<i64> {
    platform::system_change_count()
}

#[cfg(all(unix, test))]
mod tests {
    use super::wayland_wire::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::time::Duration;

    fn send(stream: &mut UnixStream, obj: u32, op: u16, payload: &[u8]) {
        let msg = encode_msg(obj, op, payload).unwrap();
        stream.write_all(&msg).unwrap();
    }

    #[test]
    fn wayland_data_control_counts_selection_events_without_calling_receive() {
        let (client_sock, mut server_sock) =
            goat2_engine_api::spawn_guard::unix_stream_pair().unwrap();
        let server = std::thread::spawn(move || {
            // 1. Expect wl_display.get_registry + wl_display.sync
            let (obj1, op1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj1, op1), (WL_DISPLAY_ID, 1));
            let (obj2, op2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj2, op2), (WL_DISPLAY_ID, 0));

            // 2. Advertise wl_seat and ext_data_control_manager_v1, then sync done.
            let mut seat_global = Vec::new();
            seat_global.extend_from_slice(&10u32.to_ne_bytes());
            seat_global.extend_from_slice(&encode_wl_string("wl_seat"));
            seat_global.extend_from_slice(&7u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &seat_global);

            let mut mgr_global = Vec::new();
            mgr_global.extend_from_slice(&11u32.to_ne_bytes());
            mgr_global.extend_from_slice(&encode_wl_string("ext_data_control_manager_v1"));
            mgr_global.extend_from_slice(&1u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &mgr_global);

            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());

            // 3. Expect bind seat, bind mgr, get_data_device, sync
            let (b1, bop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((b1, bop1), (WL_REGISTRY_ID, 0));
            let (b2, bop2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((b2, bop2), (WL_REGISTRY_ID, 0));
            let (d1, dop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((d1, dop1), (DATA_CONTROL_MGR_ID, 1));
            let (s1, sop1, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((s1, sop1), (WL_DISPLAY_ID, 0));

            send(
                &mut server_sock,
                WL_SYNC_AFTER_BIND_ID,
                0,
                &0u32.to_ne_bytes(),
            );

            // 4. Emit two clipboard selection changes + an unused data_offer (must be destroyed, never received).
            let offer_id: u32 = 0xff00_0001;
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                0,
                &offer_id.to_ne_bytes(),
            );
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &offer_id.to_ne_bytes(),
            );
            let (destroy_obj, destroy_op, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!(destroy_obj, offer_id);
            assert_eq!(
                destroy_op, 1,
                "client must destroy offer (opcode 1) and never call receive (opcode 0)"
            );

            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &0u32.to_ne_bytes(),
            );
            send(&mut server_sock, DATA_CONTROL_DEV_ID, 2, &[]);
        });

        let bound = handshake_and_bind(client_sock).expect("handshake succeeds");
        let writer = Arc::new(std::sync::Mutex::new(bound.try_clone().unwrap()));
        let inflight = Arc::new(std::sync::Mutex::new(None));
        let counter = Arc::new(AtomicI64::new(100));
        let alive = Arc::new(AtomicBool::new(true));
        run_event_loop(bound, writer, inflight, counter.clone(), alive.clone());
        server.join().unwrap();

        assert_eq!(counter.load(Ordering::Acquire), 102);
        assert!(
            !alive.load(Ordering::Acquire),
            "finished event must fail closed"
        );
    }

    #[test]
    fn wayland_sync_flushes_pending_selection_before_returning_count() {
        let (client_sock, mut server_sock) =
            goat2_engine_api::spawn_guard::unix_stream_pair().unwrap();
        let server = std::thread::spawn(move || {
            let _ = read_next_event(&mut server_sock).unwrap();
            let _ = read_next_event(&mut server_sock).unwrap();
            let mut seat_global = Vec::new();
            seat_global.extend_from_slice(&10u32.to_ne_bytes());
            seat_global.extend_from_slice(&encode_wl_string("wl_seat"));
            seat_global.extend_from_slice(&7u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &seat_global);
            let mut mgr_global = Vec::new();
            mgr_global.extend_from_slice(&11u32.to_ne_bytes());
            mgr_global.extend_from_slice(&encode_wl_string("ext_data_control_manager_v1"));
            mgr_global.extend_from_slice(&1u32.to_ne_bytes());
            send(&mut server_sock, WL_REGISTRY_ID, 0, &mgr_global);
            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());
            for _ in 0..4 {
                let _ = read_next_event(&mut server_sock).unwrap();
            }
            send(
                &mut server_sock,
                WL_SYNC_AFTER_BIND_ID,
                0,
                &0u32.to_ne_bytes(),
            );

            // Wait for sync request #1, emit a pending external selection right BEFORE answering done.
            let (obj, op, payload) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj, op), (WL_DISPLAY_ID, 0));
            let cb_id = read_u32(&payload, 0).unwrap();
            send(
                &mut server_sock,
                DATA_CONTROL_DEV_ID,
                1,
                &0u32.to_ne_bytes(),
            );
            send(&mut server_sock, cb_id, 0, &0u32.to_ne_bytes());

            // Wait for sync request #2, then send finished without done -> must fail closed (None).
            let (obj2, op2, _) = read_next_event(&mut server_sock).unwrap();
            assert_eq!((obj2, op2), (WL_DISPLAY_ID, 0));
            send(&mut server_sock, DATA_CONTROL_DEV_ID, 2, &[]);
        });

        let bound = handshake_and_bind(client_sock).expect("handshake succeeds");
        let client = WaylandSyncClient::spawn(bound, 50).expect("spawn watcher");
        // Must observe the pending selection event (51), never the stale 50.
        assert_eq!(client.sync_count(Duration::from_secs(1)), Some(51));
        // Compositor finished -> must fail closed as None.
        assert_eq!(client.sync_count(Duration::from_secs(1)), None);
        server.join().unwrap();
    }

    #[test]
    fn wayland_handshake_fails_closed_when_data_control_global_missing() {
        let (client_sock, mut server_sock) =
            goat2_engine_api::spawn_guard::unix_stream_pair().unwrap();
        let server = std::thread::spawn(move || {
            let _ = read_next_event(&mut server_sock);
            let _ = read_next_event(&mut server_sock);
            send(&mut server_sock, WL_SYNC_CB_ID, 0, &0u32.to_ne_bytes());
            std::thread::sleep(Duration::from_millis(10));
        });
        assert!(handshake_and_bind(client_sock).is_none());
        server.join().unwrap();
    }
}

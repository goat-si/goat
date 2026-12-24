//! Minimal Wayland `ext_data_control_manager_v1` / `zwlr_data_control_manager_v1` wire client.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) const WL_DISPLAY_ID: u32 = 1;
pub(super) const WL_REGISTRY_ID: u32 = 2;
pub(super) const WL_SYNC_CB_ID: u32 = 3;
pub(super) const WL_SEAT_ID: u32 = 4;
pub(super) const DATA_CONTROL_MGR_ID: u32 = 5;
pub(super) const DATA_CONTROL_DEV_ID: u32 = 6;
pub(super) const WL_SYNC_AFTER_BIND_ID: u32 = 7;

pub(super) fn encode_msg(object_id: u32, opcode: u16, payload: &[u8]) -> Option<Vec<u8>> {
    let total = 8usize.checked_add(payload.len())?;
    if total > u16::MAX as usize || !total.is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&object_id.to_ne_bytes());
    let size_op = ((total as u32) << 16) | u32::from(opcode);
    out.extend_from_slice(&size_op.to_ne_bytes());
    out.extend_from_slice(payload);
    Some(out)
}

pub(super) fn encode_wl_string(text: &str) -> Vec<u8> {
    let len_with_nul = text.len() + 1;
    let padded = (len_with_nul + 3) & !3;
    let mut out = Vec::with_capacity(4 + padded);
    out.extend_from_slice(&(len_with_nul as u32).to_ne_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out.resize(4 + padded, 0);
    out
}

pub(super) fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_ne_bytes(arr))
}

pub(super) fn read_wl_string(bytes: &[u8], offset: usize) -> Option<(String, usize)> {
    let len = read_u32(bytes, offset)? as usize;
    if len == 0 {
        return None;
    }
    let start = offset + 4;
    let end = start.checked_add(len)?;
    let raw = bytes.get(start..end)?;
    let text = std::str::from_utf8(raw.strip_suffix(&[0]).unwrap_or(raw))
        .ok()?
        .to_owned();
    let padded = (len + 3) & !3;
    Some((text, start.checked_add(padded)?))
}

pub(super) fn read_next_event(stream: &mut UnixStream) -> io::Result<(u32, u16, Vec<u8>)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let object_id = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]);
    let size_op = u32::from_ne_bytes([header[4], header[5], header[6], header[7]]);
    let total = (size_op >> 16) as usize;
    let opcode = (size_op & 0xffff) as u16;
    if total < 8 || !total.is_multiple_of(4) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed wayland message header",
        ));
    }
    let mut payload = vec![0u8; total - 8];
    if !payload.is_empty() {
        stream.read_exact(&mut payload)?;
    }
    Ok((object_id, opcode, payload))
}

fn send_msg(
    stream: &mut UnixStream,
    object_id: u32,
    opcode: u16,
    payload: &[u8],
) -> io::Result<()> {
    let Some(buf) = encode_msg(object_id, opcode, payload) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "wayland message too large",
        ));
    };
    stream.write_all(&buf)
}

/// Performs the `wl_display` -> `wl_registry` -> `ext_data_control_manager_v1` /
/// `zwlr_data_control_manager_v1` handshake over an already-connected Wayland socket,
/// returning the bound stream once the initial selection state has been delivered.
pub(super) fn handshake_and_bind(mut stream: UnixStream) -> Option<UnixStream> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;

    // wl_display.get_registry(id = WL_REGISTRY_ID) [opcode 1]
    send_msg(&mut stream, WL_DISPLAY_ID, 1, &WL_REGISTRY_ID.to_ne_bytes()).ok()?;
    // wl_display.sync(callback = WL_SYNC_CB_ID) [opcode 0]
    send_msg(&mut stream, WL_DISPLAY_ID, 0, &WL_SYNC_CB_ID.to_ne_bytes()).ok()?;

    let mut seat: Option<(u32, u32)> = None;
    let mut ext_mgr: Option<(u32, u32)> = None;
    let mut wlr_mgr: Option<(u32, u32)> = None;

    loop {
        let (obj, op, payload) = read_next_event(&mut stream).ok()?;
        if obj == WL_DISPLAY_ID && op == 0 {
            return None;
        }
        if obj == WL_REGISTRY_ID && op == 0 {
            let name = read_u32(&payload, 0)?;
            let (iface, next) = read_wl_string(&payload, 4)?;
            let version = read_u32(&payload, next)?;
            match iface.as_str() {
                "wl_seat" if seat.is_none() => seat = Some((name, version.min(1))),
                "ext_data_control_manager_v1" if ext_mgr.is_none() => {
                    ext_mgr = Some((name, version.min(1)));
                }
                "zwlr_data_control_manager_v1" if wlr_mgr.is_none() => {
                    wlr_mgr = Some((name, version.min(2)));
                }
                _ => {}
            }
        } else if obj == WL_SYNC_CB_ID && op == 0 {
            break;
        }
    }

    let (seat_name, seat_ver) = seat?;
    let (mgr_iface, mgr_name, mgr_ver) = if let Some((n, v)) = ext_mgr {
        ("ext_data_control_manager_v1", n, v)
    } else if let Some((n, v)) = wlr_mgr {
        ("zwlr_data_control_manager_v1", n, v)
    } else {
        return None;
    };

    // wl_registry.bind(name, interface, version, id) [opcode 0]
    let bind_payload = |name: u32, iface: &str, ver: u32, new_id: u32| {
        let mut p = Vec::new();
        p.extend_from_slice(&name.to_ne_bytes());
        p.extend_from_slice(&encode_wl_string(iface));
        p.extend_from_slice(&ver.to_ne_bytes());
        p.extend_from_slice(&new_id.to_ne_bytes());
        p
    };
    send_msg(
        &mut stream,
        WL_REGISTRY_ID,
        0,
        &bind_payload(seat_name, "wl_seat", seat_ver, WL_SEAT_ID),
    )
    .ok()?;
    send_msg(
        &mut stream,
        WL_REGISTRY_ID,
        0,
        &bind_payload(mgr_name, mgr_iface, mgr_ver, DATA_CONTROL_MGR_ID),
    )
    .ok()?;
    // *_data_control_manager_v1.get_data_device(id = DATA_CONTROL_DEV_ID, seat = WL_SEAT_ID) [opcode 1]
    let mut dev_payload = Vec::with_capacity(8);
    dev_payload.extend_from_slice(&DATA_CONTROL_DEV_ID.to_ne_bytes());
    dev_payload.extend_from_slice(&WL_SEAT_ID.to_ne_bytes());
    send_msg(&mut stream, DATA_CONTROL_MGR_ID, 1, &dev_payload).ok()?;
    // Flush initial selection offer via sync roundtrip before reporting ready.
    send_msg(
        &mut stream,
        WL_DISPLAY_ID,
        0,
        &WL_SYNC_AFTER_BIND_ID.to_ne_bytes(),
    )
    .ok()?;

    loop {
        let (obj, op, payload) = read_next_event(&mut stream).ok()?;
        if obj == WL_DISPLAY_ID && op == 0 {
            return None;
        }
        if obj == DATA_CONTROL_DEV_ID {
            if op == 0 {
                // data_offer(id): immediately destroy unused offer so server IDs never leak.
                if let Some(offer_id) = read_u32(&payload, 0) {
                    let _ = send_msg(&mut stream, offer_id, 1, &[]);
                }
            } else if op == 2 {
                // finished
                return None;
            }
        } else if obj == WL_SYNC_AFTER_BIND_ID && op == 0 {
            break;
        }
    }

    // Clear timeout for long-lived blocking event read.
    stream.set_read_timeout(None).ok()?;
    Some(stream)
}

pub(super) type SyncWaiter = Arc<Mutex<Option<(u32, mpsc::SyncSender<Option<i64>>)>>>;

/// Handle to a running Wayland data-control watcher that performs a synchronous
/// `wl_display.sync` round-trip before returning the clipboard selection counter so no
/// pending compositor selection event can be missed.
pub(super) struct WaylandSyncClient {
    write_stream: Arc<Mutex<UnixStream>>,
    inflight: SyncWaiter,
    sync_lock: Mutex<()>,
    next_cb_id: AtomicU32,
    alive: Arc<AtomicBool>,
}

impl WaylandSyncClient {
    pub(super) fn spawn(bound: UnixStream, initial: i64) -> Option<Self> {
        let writer = bound.try_clone().ok()?;
        let write_stream = Arc::new(Mutex::new(writer));
        let inflight: SyncWaiter = Arc::new(Mutex::new(None));
        let counter = Arc::new(AtomicI64::new(initial));
        let alive = Arc::new(AtomicBool::new(true));

        let loop_writer = write_stream.clone();
        let loop_inflight = inflight.clone();
        let loop_alive = alive.clone();
        std::thread::Builder::new()
            .name("cua-clipboard-wayland".into())
            .spawn(move || {
                run_event_loop(bound, loop_writer, loop_inflight, counter, loop_alive);
            })
            .ok()?;

        Some(Self {
            write_stream,
            inflight,
            sync_lock: Mutex::new(()),
            next_cb_id: AtomicU32::new(100),
            alive,
        })
    }

    pub(super) fn sync_count(&self, timeout: Duration) -> Option<i64> {
        if !self.alive.load(Ordering::Acquire) {
            return None;
        }
        let _serial = self.sync_lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.alive.load(Ordering::Acquire) {
            return None;
        }
        let cb_id = self
            .next_cb_id
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some(if cur >= 0x00FF_FF00 { 100 } else { cur + 1 })
            })
            .unwrap_or(100);
        let (tx, rx) = mpsc::sync_channel::<Option<i64>>(1);
        {
            let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some((cb_id, tx));
        }
        let write_ok = {
            let mut stream = self.write_stream.lock().unwrap_or_else(|e| e.into_inner());
            send_msg(&mut stream, WL_DISPLAY_ID, 0, &cb_id.to_ne_bytes()).is_ok()
        };
        if !write_ok {
            let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
            self.alive.store(false, Ordering::Release);
            self.shutdown_stream();
            return None;
        }
        match rx.recv_timeout(timeout) {
            Ok(Some(val)) => Some(val),
            _ => {
                let mut slot = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                *slot = None;
                self.alive.store(false, Ordering::Release);
                self.shutdown_stream();
                None
            }
        }
    }

    fn shutdown_stream(&self) {
        let stream = self.write_stream.lock().unwrap_or_else(|e| e.into_inner());
        let _ = stream.shutdown(Shutdown::Both);
    }
}

impl Drop for WaylandSyncClient {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.shutdown_stream();
    }
}

/// Reads selection events from a bound Wayland data-control stream, incrementing `counter` on
/// every clipboard `selection` event (opcode 1), destroying unused `data_offer` objects
/// without ever calling `receive`, and answering `wl_callback::done` sync barriers with the
/// up-to-date counter. Sets `alive = false` when the compositor finishes or drops.
pub(super) fn run_event_loop(
    mut stream: UnixStream,
    write_stream: Arc<Mutex<UnixStream>>,
    inflight: SyncWaiter,
    counter: Arc<AtomicI64>,
    alive: Arc<AtomicBool>,
) {
    while let Ok((obj, op, payload)) = read_next_event(&mut stream) {
        if obj == WL_DISPLAY_ID && op == 0 {
            break;
        }
        if obj == DATA_CONTROL_DEV_ID {
            match op {
                0 => {
                    // data_offer(id): destroy offer without reading its MIME payload.
                    if let Some(offer_id) = read_u32(&payload, 0) {
                        let mut writer = write_stream.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = send_msg(&mut writer, offer_id, 1, &[]);
                    }
                }
                1 => {
                    // selection(id): clipboard owner changed (or cleared when id == 0).
                    counter.fetch_add(1, Ordering::AcqRel);
                }
                2 => {
                    // finished: data control device invalidated.
                    break;
                }
                _ => {}
            }
        } else if op == 0 {
            let mut slot = inflight.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_ref().is_some_and(|(cb_id, _)| *cb_id == obj)
                && let Some((_, tx)) = slot.take()
            {
                let _ = tx.send(Some(counter.load(Ordering::Acquire)));
            }
        }
    }
    alive.store(false, Ordering::Release);
    if let Some((_, tx)) = inflight.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.send(None);
    }
}

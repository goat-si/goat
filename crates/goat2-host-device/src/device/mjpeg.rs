//! MJPEG still-frame repeater and WebRTC peer lifecycle registry.
//!
//! Port of GOAT 1 `mjpegStillFrame.ts` and `deviceWebRtcPeers.ts` (`916b5ccc1b2`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axum::body::Bytes;
use serde::Deserialize;
use serde_json::json;
#[cfg(test)]
use tokio::sync::mpsc;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;

pub const STILL_FRAME_DELAY: Duration = Duration::from_millis(100);
pub const SIGNAL_MAX_BYTES: usize = 64 * 1024;
pub const MAX_PEERS_PER_SESSION: usize = 16;

const HEADER_END: &[u8] = b"\r\n\r\n";
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_PART_BYTES: usize = 16 * 1024 * 1024;

/// Tracks `multipart/x-mixed-replace` part framing (`--boundary\r\nContent-Length: N\r\n\r\n<body\r\n>`)
/// and retains the last complete part at a part boundary (<= 16 MiB).
pub struct MjpegPartTracker {
    pieces: Vec<Bytes>,
    size: usize,
    part_end: Option<usize>,
    tracking: bool,
    still: Option<Vec<Bytes>>,
}

impl Default for MjpegPartTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl MjpegPartTracker {
    pub fn new() -> Self {
        Self {
            pieces: Vec::new(),
            size: 0,
            part_end: None,
            tracking: true,
            still: None,
        }
    }

    pub fn has_still(&self) -> bool {
        self.still.is_some()
    }

    pub fn take_still(&mut self) -> Option<Vec<Bytes>> {
        self.still.take()
    }

    pub fn feed(&mut self, chunk: Bytes) {
        if !self.tracking {
            return;
        }
        let mut rest = chunk;
        let mut completed_part: Option<Vec<Bytes>> = None;

        while !rest.is_empty() {
            if self.part_end.is_none() {
                let mut buf = Vec::new();
                let head: &[u8] = if self.size == 0 {
                    let take = rest.len().min(MAX_HEADER_BYTES + HEADER_END.len());
                    &rest[..take]
                } else {
                    buf.reserve(self.size + rest.len().min(MAX_HEADER_BYTES + HEADER_END.len()));
                    for p in &self.pieces {
                        buf.extend_from_slice(p);
                    }
                    let take = rest.len().min(MAX_HEADER_BYTES + HEADER_END.len());
                    buf.extend_from_slice(&rest[..take]);
                    &buf
                };
                let header_end = find_subslice(head, HEADER_END);
                match header_end {
                    None if head.len() <= MAX_HEADER_BYTES => {
                        self.pieces.push(rest.clone());
                        self.size += rest.len();
                        break;
                    }
                    Some(idx) if idx <= MAX_HEADER_BYTES => {
                        let header_str = String::from_utf8_lossy(&head[..idx]);
                        let Some(content_len) = parse_part_length(&header_str) else {
                            self.tracking = false;
                            break;
                        };
                        let Some(total) = idx
                            .checked_add(HEADER_END.len())
                            .and_then(|v| v.checked_add(content_len))
                            .and_then(|v| v.checked_add(2))
                        else {
                            self.tracking = false;
                            break;
                        };
                        self.part_end = Some(total);
                    }
                    _ => {
                        self.tracking = false;
                        break;
                    }
                }
            }

            let Some(part_end) = self.part_end else {
                self.tracking = false;
                break;
            };
            let needed = part_end.saturating_sub(self.size);
            let take = rest.len().min(needed);
            self.pieces.push(rest.slice(..take));
            self.size += take;
            rest = rest.slice(take..);

            if self.size < part_end {
                break;
            }
            if !ends_with_crlf(&self.pieces) {
                self.tracking = false;
                break;
            }
            completed_part = Some(std::mem::take(&mut self.pieces));
            self.size = 0;
            self.part_end = None;
        }

        if !self.tracking {
            self.pieces.clear();
            self.still = None;
            return;
        }
        if self.size == 0 {
            if let Some(part) = completed_part {
                self.still = Some(part);
            }
        } else {
            self.still = None;
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_part_length(headers: &str) -> Option<usize> {
    let trimmed = headers.trim_start_matches(['\r', '\n']);
    if !trimmed.starts_with("--") {
        return None;
    }
    for line in trimmed.split("\r\n") {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let len: usize = value.trim().parse().ok()?;
            return (len <= MAX_PART_BYTES).then_some(len);
        }
    }
    None
}

fn ends_with_crlf(pieces: &[Bytes]) -> bool {
    let mut last_two = [0u8; 2];
    let mut count = 0usize;
    for piece in pieces.iter().rev() {
        for &b in piece.iter().rev() {
            if count == 0 {
                last_two[1] = b;
            } else {
                last_two[0] = b;
                return last_two == [b'\r', b'\n'];
            }
            count += 1;
        }
    }
    false
}

/// Re-emit the latest complete MJPEG part once after `delay` of upstream silence.
#[cfg(test)]
pub fn repeat_still_frame_channel(
    mut upstream_rx: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    mut stop_rx: watch::Receiver<bool>,
    delay: Duration,
) -> mpsc::Receiver<Result<Vec<u8>, std::io::Error>> {
    let (out_tx, out_rx) = mpsc::channel(8);
    tokio::spawn(async move {
        let mut tracker = MjpegPartTracker::new();
        loop {
            if *stop_rx.borrow() {
                break;
            }
            if tracker.has_still() {
                tokio::select! {
                    () = out_tx.closed() => break,
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    next = upstream_rx.recv() => {
                        match next {
                            Some(Ok(chunk)) => {
                                tracker.feed(Bytes::copy_from_slice(&chunk));
                                if out_tx.send(Ok(chunk)).await.is_err() { break; }
                            }
                            Some(Err(err)) => {
                                let _ = out_tx.send(Err(err)).await;
                                break;
                            }
                            None => break,
                        }
                    }
                    () = tokio::time::sleep(delay) => {
                        if let Some(parts) = tracker.take_still() {
                            for piece in parts {
                                if out_tx.send(Ok(piece.to_vec())).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            } else {
                tokio::select! {
                    () = out_tx.closed() => break,
                    changed = stop_rx.changed() => {
                        if changed.is_err() || *stop_rx.borrow() { break; }
                    }
                    next = upstream_rx.recv() => {
                        match next {
                            Some(Ok(chunk)) => {
                                tracker.feed(Bytes::copy_from_slice(&chunk));
                                if out_tx.send(Ok(chunk)).await.is_err() { break; }
                            }
                            Some(Err(err)) => {
                                let _ = out_tx.send(Err(err)).await;
                                break;
                            }
                            None => break,
                        }
                    }
                }
            }
        }
    });
    out_rx
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignalBody {
    session_id: String,
}

/// Extract `sessionId` from a WebRTC offer/close JSON body.
pub fn signal_session_id(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<SignalBody>(body)
        .ok()
        .map(|s| s.session_id)
}

struct PeerWatcher {
    owner: String,
    handle: JoinHandle<()>,
    _hub_lease: Option<super::HubLeaseGuard>,
    _emu_viewer: Option<super::serve_emu_idle::ServeEmuViewerGuard>,
}

#[derive(Default)]
struct RegistryInner {
    watchers: HashMap<String, PeerWatcher>,
    slots: HashMap<String, usize>,
    locks: HashMap<String, Arc<AsyncMutex<()>>>,
}

/// Bounds concurrent WebRTC peers per owner (max 16) and closes upstream peers on revocation.
#[derive(Clone)]
pub struct WebRtcPeerRegistry {
    inner: Arc<StdMutex<RegistryInner>>,
    max_peer_lifetime: Duration,
}

impl Default for WebRtcPeerRegistry {
    fn default() -> Self {
        Self::with_max_lifetime(Duration::from_secs(4 * 3600))
    }
}

impl WebRtcPeerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_lifetime(max_peer_lifetime: Duration) -> Self {
        Self {
            inner: Arc::new(StdMutex::new(RegistryInner::default())),
            max_peer_lifetime,
        }
    }

    pub fn reserve(&self, owner: &str) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let count = guard.slots.get(owner).copied().unwrap_or(0);
        if count >= MAX_PEERS_PER_SESSION {
            return false;
        }
        guard.slots.insert(owner.to_owned(), count + 1);
        true
    }

    pub fn release(&self, owner: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        adjust_slot(&mut guard.slots, owner, -1);
    }

    pub fn peer_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn opened(
        &self,
        owner: String,
        key: String,
        close_url: String,
        session_id: String,
        mut stop_rx: watch::Receiver<bool>,
        http: reqwest::Client,
        hub_lease: Option<super::HubLeaseGuard>,
        emu_viewer: Option<super::serve_emu_idle::ServeEmuViewerGuard>,
    ) {
        let inner = self.inner.clone();
        let owner_for_task = owner.clone();
        let key_for_task = key.clone();
        let max_peer_lifetime = self.max_peer_lifetime;
        // Install the watcher before its task can remove it, even for a zero lifetime.
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let handle = tokio::spawn(async move {
            tokio::select! {
            _ = tokio::time::sleep(max_peer_lifetime) => {},
            _ = async {
                loop {
                    if *stop_rx.borrow() || stop_rx.changed().await.is_err() {
                        break;
                    }
                }
            } => {},
            }
            // Release hub lease, emulator viewer guard, and owner slot immediately upon
            // revocation/expiry instead of holding them across up to ~56s of HTTP close retries.
            {
                let mut guard = inner.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(watcher) = guard.watchers.remove(&key_for_task) {
                    adjust_slot(&mut guard.slots, &owner_for_task, -1);
                    drop(guard);
                    drop(watcher);
                } else {
                    drop(guard);
                }
            }
            for attempt in 0..5u32 {
                let res = tokio::time::timeout(
                    Duration::from_secs(5),
                    http.post(&close_url)
                        .json(&json!({ "sessionId": session_id }))
                        .send(),
                )
                .await;
                match res {
                    Ok(Ok(resp))
                        if resp.status().is_success()
                            || resp.status() == reqwest::StatusCode::NOT_FOUND
                            || resp.status() == reqwest::StatusCode::GONE =>
                    {
                        break;
                    }
                    Ok(Err(err)) if err.is_connect() => {
                        // Hub already exited or refused connection; no reason to stall retries.
                        break;
                    }
                    _ => {}
                }
                let backoff = Duration::from_secs((1u64 << attempt.min(5)).min(60));
                tokio::time::sleep(backoff).await;
            }
            let mut guard = inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard
                .locks
                .get(&key_for_task)
                .is_some_and(|l| Arc::strong_count(l) == 1)
            {
                guard.locks.remove(&key_for_task);
            }
        });

        if let Some(prev) = guard.watchers.insert(
            key,
            PeerWatcher {
                owner,
                handle,
                _hub_lease: hub_lease,
                _emu_viewer: emu_viewer,
            },
        ) {
            prev.handle.abort();
            adjust_slot(&mut guard.slots, &prev.owner, -1);
        }
    }

    pub fn closed(&self, key: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(watcher) = guard.watchers.remove(key) {
            watcher.handle.abort();
            adjust_slot(&mut guard.slots, &watcher.owner, -1);
        }
    }

    /// Whether a live peer watcher exists for this exact owner/hub/device/session key.
    pub fn has_watcher(&self, key: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .watchers
            .contains_key(key)
    }

    /// Prune an idle per-peer lock entry after the request's lock guard has been dropped.
    pub fn prune_lock(&self, key: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.watchers.contains_key(key)
            && guard
                .locks
                .get(key)
                .is_some_and(|l| Arc::strong_count(l) == 1)
        {
            guard.locks.remove(key);
        }
    }

    /// Per-peer signalling locks currently held in the map (opened peers keep theirs until closed).
    #[cfg(test)]
    pub fn lock_count(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .locks
            .len()
    }

    #[cfg(test)]
    pub fn active_slots(&self, owner: &str) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slots
            .get(owner)
            .copied()
            .unwrap_or(0)
    }
}

fn adjust_slot(slots: &mut HashMap<String, usize>, owner: &str, delta: isize) {
    let current = slots.get(owner).copied().unwrap_or(0) as isize;
    let next = current + delta;
    if next > 0 {
        slots.insert(owner.to_owned(), next as usize);
    } else {
        slots.remove(owner);
    }
}

#[cfg(test)]
mod rea_tests {
    use super::*;

    #[test]
    fn mjpeg_part_tracker_accepts_rfc2046_leading_crlf_before_boundary() {
        let mut tracker = MjpegPartTracker::new();
        let part = Bytes::from_static(
            b"\r\n--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 4\r\n\r\n\xff\xd8\xff\xd9\r\n",
        );
        tracker.feed(part);
        assert!(
            tracker.has_still(),
            "leading CRLF before --boundary must retain still frame"
        );
    }
}

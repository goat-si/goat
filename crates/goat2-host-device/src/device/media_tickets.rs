//! In-memory HMAC-SHA256 keyed media and input ticket store.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::watch;

use crate::http_guard::constant_time_eq;

type HmacSha256 = Hmac<Sha256>;

const MEDIA_TICKET_TTL: Duration = Duration::from_secs(10 * 60);
const MEDIA_TICKET_ENTROPY_BYTES: usize = 32;
const MEDIA_TICKET_ENCODED_LEN: usize = 43;
const MEDIA_TICKET_DOMAIN: &[u8] = b"goat2-device-media-ticket-v1:";
pub(crate) const MAX_MEDIA_TICKETS: usize = 1024;

/// Response returned by `POST /api/device-hub/ticket`.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MintedMediaTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
    pub expires_at_ms: u64,
}

/// What a ticket is presented for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketUse {
    /// Open or drive media: the ticket must be unexpired.
    Admit,
    /// Close a WebRTC peer the ticket opened. An expired ticket whose streams still run is accepted too (same owner),
    /// so a client can end a stream that outlived its ticket; it never admits anything new.
    CloseOwn,
}

#[derive(Clone)]
pub struct VerifiedMediaAuth {
    pub owner: String,
    pub stop_rx: watch::Receiver<bool>,
    /// Admitted by an expired ticket (`TicketUse::CloseOwn`): it may only close a WebRTC peer this ticket still holds.
    pub close_only: bool,
}

struct MediaTicketRecord {
    digest: [u8; 32],
    session_id: String,
    origin: Option<String>,
    scope_id: Option<String>,
    single_use: bool,
    consumed: bool,
    expires_at: Instant,
    stop_tx: Arc<watch::Sender<bool>>,
    expiry_task: Option<tokio::task::AbortHandle>,
}

impl Drop for MediaTicketRecord {
    /// Whatever removes a record (revoke, revoke_all, eviction, pruning, its own expiry task) also cancels its timer,
    /// so mint/revoke cycles never pile up sleeping tasks.
    fn drop(&mut self) {
        if let Some(task) = self.expiry_task.take() {
            task.abort();
        }
    }
}

impl MediaTicketRecord {
    /// Expiry and single-use consumption refuse new requests only. The record stays while a stream it admitted
    /// still holds its stop channel, so `revoke` / `revoke_all` can still end that stream (GOAT 1 ends live media
    /// on session invalidation, never on ticket expiry: `SessionSocketLifetime.ts` `watch`).
    fn retained_at(&self, now: Instant) -> bool {
        (now <= self.expires_at && !(self.single_use && self.consumed))
            || self.stop_tx.receiver_count() > 0
    }
}

struct MediaTicketStoreInner {
    hmac_key: [u8; 32],
    ttl: Duration,
    tickets: StdMutex<HashMap<[u8; 32], MediaTicketRecord>>,
}

/// In-memory HMAC-SHA256 keyed media ticket store (10m default TTL, origin-bound, optionally
/// single-use and scope-bound, revocable). An expired or consumed single-use ticket admits no
/// new request; streams it already admitted run until revocation (`revoke`, `revoke_all`) or their own end.
#[derive(Clone)]
pub struct MediaTicketStore {
    inner: Arc<MediaTicketStoreInner>,
}

impl Default for MediaTicketStore {
    fn default() -> Self {
        Self::new(MEDIA_TICKET_TTL)
    }
}

impl MediaTicketStore {
    pub fn new(ttl: Duration) -> Self {
        let mut hmac_key = [0u8; 32];
        rand::rng().fill_bytes(&mut hmac_key);
        Self {
            inner: Arc::new(MediaTicketStoreInner {
                hmac_key,
                ttl,
                tickets: StdMutex::new(HashMap::new()),
            }),
        }
    }

    pub fn mint(&self, origin: Option<String>) -> Result<MintedMediaTicket, StatusCode> {
        self.mint_at(origin, Instant::now())
    }

    pub fn mint_at(
        &self,
        origin: Option<String>,
        now: Instant,
    ) -> Result<MintedMediaTicket, StatusCode> {
        self.mint_with_options_at(origin, self.inner.ttl, false, None, now)
    }

    pub fn mint_with_options(
        &self,
        origin: Option<String>,
        ttl: Duration,
        single_use: bool,
        scope_id: Option<String>,
    ) -> Result<MintedMediaTicket, StatusCode> {
        self.mint_with_options_at(origin, ttl, single_use, scope_id, Instant::now())
    }

    pub fn mint_with_options_at(
        &self,
        origin: Option<String>,
        ttl: Duration,
        single_use: bool,
        scope_id: Option<String>,
        now: Instant,
    ) -> Result<MintedMediaTicket, StatusCode> {
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        tickets.retain(|_, rec| rec.retained_at(now));
        if tickets.len() >= MAX_MEDIA_TICKETS {
            let excess = tickets.len() + 1 - MAX_MEDIA_TICKETS;
            evict_expired_streams(&mut tickets, now, excess);
        }
        if tickets.len() >= MAX_MEDIA_TICKETS {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }

        let mut entropy = [0u8; MEDIA_TICKET_ENTROPY_BYTES];
        rand::rng().fill_bytes(&mut entropy);
        let raw_ticket = URL_SAFE_NO_PAD.encode(entropy);
        let digest = self.digest(raw_ticket.as_bytes());
        let stop_tx = Arc::new(watch::channel(false).0);
        let session_id = uuid::Uuid::new_v4().simple().to_string();
        let expires_at = now + ttl;
        let expiry_task = tokio::runtime::Handle::try_current().ok().map(|handle| {
            let inner = Arc::downgrade(&self.inner);
            let stop_tx = stop_tx.clone();
            handle
                .spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(expires_at)).await;
                    // Streams admitted before expiry keep running; the record goes once the last of them has ended.
                    stop_tx.closed().await;
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    let mut guard = inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
                    if guard.get(&digest).is_some_and(|rec| {
                        Arc::ptr_eq(&rec.stop_tx, &stop_tx) && !rec.retained_at(Instant::now())
                    }) {
                        // Dropping the record aborts this task; take it out of the map first, then let it go.
                        let removed = guard.remove(&digest);
                        drop(guard);
                        drop(removed);
                    }
                })
                .abort_handle()
        });
        tickets.insert(
            digest,
            MediaTicketRecord {
                digest,
                session_id,
                origin,
                scope_id,
                single_use,
                consumed: false,
                expires_at,
                stop_tx,
                expiry_task,
            },
        );
        drop(tickets);
        let expires_at_ms = SystemTime::now()
            .checked_add(ttl)
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64);
        Ok(MintedMediaTicket {
            ticket: raw_ticket,
            expires_in_secs: ttl.as_secs(),
            expires_at_ms,
        })
    }

    pub fn verify(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
    ) -> Option<VerifiedMediaAuth> {
        self.verify_at(raw_ticket, presented_origin, require_origin, Instant::now())
    }

    pub fn verify_at(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
        now: Instant,
    ) -> Option<VerifiedMediaAuth> {
        self.verify_for(
            raw_ticket,
            presented_origin,
            require_origin,
            now,
            TicketUse::Admit,
        )
    }

    pub fn verify_for(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
        now: Instant,
        ticket_use: TicketUse,
    ) -> Option<VerifiedMediaAuth> {
        self.verify_for_scoped(
            raw_ticket,
            presented_origin,
            require_origin,
            now,
            ticket_use,
            None,
        )
    }

    pub fn verify_for_scoped(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
        now: Instant,
        ticket_use: TicketUse,
        expected_scope: Option<&str>,
    ) -> Option<VerifiedMediaAuth> {
        if raw_ticket.len() != MEDIA_TICKET_ENCODED_LEN
            || !raw_ticket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        let candidate = self.digest(raw_ticket.as_bytes());
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        let close_only = match tickets
            .get(&candidate)
            .filter(|rec| now > rec.expires_at)
            .map(|rec| rec.retained_at(now))
        {
            Some(true) if ticket_use == TicketUse::CloseOwn => true,
            Some(retained) => {
                // Expired: refuse without signalling the streams this ticket already admitted.
                if !retained {
                    tickets.remove(&candidate);
                }
                return None;
            }
            None => false,
        };
        let rec = tickets.get_mut(&candidate)?;
        if !constant_time_eq(&rec.digest, &candidate) {
            return None;
        }
        if rec.single_use && rec.consumed && ticket_use == TicketUse::Admit {
            if !rec.retained_at(now) {
                tickets.remove(&candidate);
            }
            return None;
        }
        if let Some(ref bound) = rec.scope_id
            && !expected_scope.is_some_and(|s| s.eq_ignore_ascii_case(bound))
        {
            return None;
        }
        if let Some(ref expected_origin) = rec.origin {
            match presented_origin {
                Some(raw_origin) => {
                    let actual = crate::http_guard::parse_canonical_origin(raw_origin).ok()?;
                    if !constant_time_eq(expected_origin.as_bytes(), actual.as_bytes()) {
                        return None;
                    }
                }
                None if require_origin => return None,
                None => {}
            }
        }
        let stop_rx = rec.stop_tx.subscribe();
        if rec.single_use && ticket_use == TicketUse::Admit {
            rec.consumed = true;
        }
        Some(VerifiedMediaAuth {
            owner: format!("ticket:{}", rec.session_id),
            stop_rx,
            close_only,
        })
    }

    pub fn revoke(&self, raw_ticket: &str) -> bool {
        let candidate = self.digest(raw_ticket.as_bytes());
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(rec) = tickets.remove(&candidate) {
            let _ = rec.stop_tx.send(true);
            return true;
        }
        false
    }

    pub fn revoke_all(&self) {
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        for (_, rec) in tickets.drain() {
            let _ = rec.stop_tx.send(true);
        }
    }

    /// Expire a ticket now (tests arm expiry only after their streams proved they run).
    #[cfg(test)]
    pub(crate) fn expire_now(&self, raw_ticket: &str) {
        let candidate = self.digest(raw_ticket.as_bytes());
        let past = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(Instant::now);
        if let Some(rec) = self
            .inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&candidate)
        {
            rec.expires_at = past;
        }
    }

    /// Stop receivers still held for a ticket's streams (`None` once the record is gone).
    #[cfg(test)]
    pub(crate) fn stream_holds(&self, raw_ticket: &str) -> Option<usize> {
        let candidate = self.digest(raw_ticket.as_bytes());
        self.inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&candidate)
            .map(|rec| rec.stop_tx.receiver_count())
    }

    /// Ticket records held, live or expired-but-still-streaming.
    #[cfg(test)]
    pub(crate) fn ticket_count(&self) -> usize {
        self.inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    fn digest(&self, raw: &[u8]) -> [u8; 32] {
        let mut key_block = [0u8; 64];
        key_block[..self.inner.hmac_key.len()].copy_from_slice(&self.inner.hmac_key);
        let mut mac = HmacSha256::new(&key_block.into());
        mac.update(MEDIA_TICKET_DOMAIN);
        mac.update(raw);
        mac.finalize().into_bytes().into()
    }
}

/// At the ticket cap, end the streams of the longest-expired tickets first, so streams a lost client left running
/// (a WebRTC peer it never closed) can never block new tickets.
fn evict_expired_streams(
    tickets: &mut HashMap<[u8; 32], MediaTicketRecord>,
    now: Instant,
    count: usize,
) {
    let mut expired: Vec<([u8; 32], Instant)> = tickets
        .iter()
        .filter(|(_, rec)| now > rec.expires_at)
        .map(|(digest, rec)| (*digest, rec.expires_at))
        .collect();
    expired.sort_by_key(|(_, expires_at)| *expires_at);
    for (digest, _) in expired.into_iter().take(count) {
        if let Some(rec) = tickets.remove(&digest) {
            let _ = rec.stop_tx.send(true);
        }
    }
}

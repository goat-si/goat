//! The phone's direct-address cache, owned by Go (`pen/mobile` `direct_addrs_share.go` through the
//! native `GoatPenDirectHints` bridge), as the Rust transport uses it.
//!
//! Go keeps every hint, its file and every decision; with a store installed the Rust transport holds
//! no hints. Per dial it takes a token (the node's generation in Go) and a snapshot of the node's
//! hints, races them, reports how the dial ended, and asks the node for its candidates only under the
//! reservation Go hands back, then completes it. Rust's own per-node admission generation
//! (`DirectAddrCache::current_epoch`, captured synchronously in `open_socket` and raised by
//! `forget_direct_addrs` / `clear_direct_addrs`) is checked after every store call, so an open
//! accepted before an unpair never uses or reports hints taken afterwards.
//!
//! Every store call runs on the Tokio blocking pool under `catch_unwind`, never with a manager lock
//! held and never on the caller's (UI/JS/module) thread, each bounded: a slow or failing store only
//! costs the dial its cached hints.

use goat2_mobile_transport::pen::client::{
    CachedHints, PenDialOptions, WinningPathKind, fetch_direct_answer,
};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use goat2_mobile_transport::pen::pathrace::{
    DirectAddrCache, RelayWinnerCache, shared_direct_candidate,
};
use goat2_mobile_transport::pen::wire::allowed_relays;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

/// Bound on `dial_token` (Go reads a counter under its lock; it never waits for the cache file).
const TOKEN_WAIT: Duration = Duration::from_millis(250);
/// Bound on `hints`: Go waits for its cache file only while the file is still being read (300 ms).
const HINTS_WAIT: Duration = Duration::from_millis(400);
/// Bound on `observe` / `complete` (memory work in Go plus a background file write).
const REPORT_WAIT: Duration = Duration::from_secs(2);
/// Most cached direct candidates or relays a snapshot may carry.
const MAX_SNAPSHOT_ITEMS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenHintStoreError {
    #[error("pen hint store failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for PenHintStoreError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        // The foreign error text is not carried: the store's failure only costs a dial its hints.
        Self::Failed {
            reason: "unexpected native error".into(),
        }
    }
}

/// Native-only bridge to the Go-owned direct-address cache, implemented by Swift and Kotlin
/// (`GoatPenDirectHintStore`) over `penbridge.RustDirect*`. Called only from the transport's
/// blocking worker threads. Lists are newline-separated.
#[uniffi::export(foreign)]
pub trait PenDirectHintStore: Send + Sync {
    /// The node's generation as a dial starts; never waits for storage.
    fn dial_token(&self, node_id: String) -> Result<String, PenHintStoreError>;
    /// JSON `{"direct":[bare ip:port],"relays":[...]}` the node told this phone with that key.
    fn hints(
        &self,
        token: String,
        node_id: String,
        noise_pub_b64: String,
    ) -> Result<String, PenHintStoreError>;
    /// How the dial with phone key `phone_pub_b64` ended (`winner` "direct", "relay" or "";
    /// `refused` for the node's own 4401 other than "unregistered"); returns a refresh reservation
    /// or "". A refusal forgets only what that phone key learned.
    #[allow(
        clippy::too_many_arguments,
        reason = "one flat call per gomobile-bound penbridge.RustObserveDirectDial"
    )]
    fn observe(
        &self,
        token: String,
        node_id: String,
        noise_pub_b64: String,
        phone_pub_b64: String,
        winner: String,
        raced: String,
        refused: bool,
    ) -> Result<String, PenHintStoreError>;
    /// Ends a reservation, with the node's authenticated answer (learned through `phone_pub_b64`)
    /// when `answered`.
    #[allow(
        clippy::too_many_arguments,
        reason = "one flat call per gomobile-bound penbridge.RustCompleteDirectAsk"
    )]
    fn complete(
        &self,
        reservation: String,
        token: String,
        node_id: String,
        noise_pub_b64: String,
        phone_pub_b64: String,
        answered: bool,
        direct: String,
        relays: String,
    ) -> Result<(), PenHintStoreError>;
}

/// Runs one store call on the blocking pool, bounded by `wait`; `None` on timeout, error or panic.
async fn call_store<T, F>(store: &Arc<dyn PenDirectHintStore>, wait: Duration, f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce(&dyn PenDirectHintStore) -> Result<T, PenHintStoreError> + Send + 'static,
{
    let store = Arc::clone(store);
    let task = tokio::task::spawn_blocking(move || {
        std::panic::catch_unwind(AssertUnwindSafe(|| f(store.as_ref())))
    });
    match tokio::time::timeout(wait, task).await {
        Ok(Ok(Ok(Ok(value)))) => Some(value),
        _ => None,
    }
}

/// Parses a `hints` answer strictly: candidates must be canonical bare endpoints this transport
/// dials, relays must be https/wss origins (the dial applies the channel allowlist).
fn parse_snapshot(raw: &str, allow_loopback: bool) -> CachedHints {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Snapshot {
        direct: Vec<String>,
        relays: Vec<String>,
    }
    let Ok(snapshot) = serde_json::from_str::<Snapshot>(raw) else {
        return CachedHints::default();
    };
    let direct = snapshot
        .direct
        .into_iter()
        .filter(|a| shared_direct_candidate(a, allow_loopback).is_some())
        .take(MAX_SNAPSHOT_ITEMS)
        .collect();
    let relays = snapshot
        .relays
        .into_iter()
        .filter(|r| r.starts_with("https://") || r.starts_with("wss://"))
        .take(MAX_SNAPSHOT_ITEMS)
        .collect();
    CachedHints { direct, relays }
}

/// One dial's view of the Go-owned cache.
pub(crate) struct SharedDial {
    store: Arc<dyn PenDirectHintStore>,
    /// Go's token, absent when it could not be taken or Rust's admission generation moved: such a
    /// dial uses no cached hints and reports nothing (it never forgets or stores unfenced).
    token: Option<String>,
    node_id: String,
    key_b64: String,
    phone_b64: String,
    admitted: (u64, u64),
    pub(crate) hints: CachedHints,
}

impl SharedDial {
    pub(crate) async fn begin(
        store: Arc<dyn PenDirectHintStore>,
        admission: &DirectAddrCache,
        admitted: (u64, u64),
        opts: &PenDialOptions,
        identity: &PenIdentity,
    ) -> Self {
        let mut dial = Self {
            store,
            token: None,
            node_id: opts.node_id.clone(),
            key_b64: encode_b64url(&opts.remote_noise_pub),
            phone_b64: encode_b64url(identity.noise_pub()),
            admitted,
            hints: CachedHints::default(),
        };
        let node = dial.node_id.clone();
        let token = call_store(&dial.store, TOKEN_WAIT, move |s| s.dial_token(node)).await;
        if !dial.still_admitted(admission) {
            return dial;
        }
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return dial;
        };
        let (t, node, key) = (token.clone(), dial.node_id.clone(), dial.key_b64.clone());
        let raw = call_store(&dial.store, HINTS_WAIT, move |s| s.hints(t, node, key)).await;
        if !dial.still_admitted(admission) {
            return dial;
        }
        dial.token = Some(token);
        if let Some(raw) = raw {
            dial.hints = parse_snapshot(&raw, opts.allow_loopback_direct);
        }
        dial
    }

    fn still_admitted(&self, admission: &DirectAddrCache) -> bool {
        admission.current_epoch(&self.node_id) == self.admitted
    }

    /// The node refused this phone (4401 other than "unregistered"): Go forgets it under the token.
    pub(crate) async fn report_refusal(self, admission: Arc<DirectAddrCache>) {
        let Some(token) = self.token.clone() else {
            return;
        };
        if !self.still_admitted(&admission) {
            return;
        }
        let (node, key, phone) = (
            self.node_id.clone(),
            self.key_b64.clone(),
            self.phone_b64.clone(),
        );
        let _ = call_store(&self.store, REPORT_WAIT, move |s| {
            s.observe(token, node, key, phone, String::new(), String::new(), true)
        })
        .await;
    }

    /// A session opened over `path` after racing `raced`: Go drops lost cached candidates and may
    /// reserve an ask, which this dial then makes and completes.
    pub(crate) async fn report_session(
        self,
        admission: Arc<DirectAddrCache>,
        opts: PenDialOptions,
        identity: PenIdentity,
        path: WinningPathKind,
        raced: Vec<String>,
        winners: RelayWinnerCache,
    ) {
        let Some(token) = self.token.clone() else {
            return;
        };
        let winner = match path {
            WinningPathKind::Direct => "direct",
            WinningPathKind::Relay => "relay",
        };
        if !self.still_admitted(&admission) {
            return;
        }
        let (t, node, key, phone, w) = (
            token.clone(),
            self.node_id.clone(),
            self.key_b64.clone(),
            self.phone_b64.clone(),
            winner.to_owned(),
        );
        let joined = raced.join("\n");
        let reservation = call_store(&self.store, REPORT_WAIT, move |s| {
            s.observe(t, node, key, phone, w, joined, false)
        })
        .await
        .unwrap_or_default();
        if reservation.is_empty() {
            return;
        }
        let answer = if self.still_admitted(&admission) {
            fetch_direct_answer(&opts, &identity, &self.hints, &winners).await
        } else {
            None
        };
        let answered = answer.is_some() && self.still_admitted(&admission);
        let (direct, relays) = answer.unwrap_or_default();
        let relays = if opts.enforce_relay_allowlist {
            allowed_relays(opts.channel, &relays)
        } else {
            relays
        };
        let (node, key, phone) = (
            self.node_id.clone(),
            self.key_b64.clone(),
            self.phone_b64.clone(),
        );
        let (direct, relays) = (direct.join("\n"), relays.join("\n"));
        let _ = call_store(&self.store, REPORT_WAIT, move |s| {
            s.complete(
                reservation,
                token,
                node,
                key,
                phone,
                answered,
                direct,
                relays,
            )
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_keeps_only_canonical_dialable_candidates_and_origin_relays() {
        let raw = r#"{"direct":["10.0.0.7:47021","ws://10.0.0.8:47021","[fd7a:115c:a1e0::1]:9","8.8.8.8:1","[::ffff:10.0.0.9]:1","127.0.0.1:5","10.0.0.010:1"],"relays":["https://relay.example","http://plain.example","wss://r.example"]}"#;
        let h = parse_snapshot(raw, false);
        assert_eq!(h.direct, vec!["10.0.0.7:47021", "[fd7a:115c:a1e0::1]:9"]);
        assert_eq!(h.relays, vec!["https://relay.example", "wss://r.example"]);
        assert_eq!(parse_snapshot(raw, true).direct.len(), 3);
        assert_eq!(
            parse_snapshot(r#"{"direct":null}"#, false),
            CachedHints::default()
        );
        assert_eq!(
            parse_snapshot(r#"{"direct":[],"relays":[],"extra":1}"#, false),
            CachedHints::default()
        );
    }
}

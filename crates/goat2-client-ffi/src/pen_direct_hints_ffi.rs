//! Process-wide file ownership and the direct hint protocol shared with Go.
//! Only a snapshot can wait on the loader. Reports update memory directly.

use super::{PenChannel, guard_ffi};
use goat2_mobile_transport::pen::client::{
    CachedHints, PenDialOptions, WinningPathKind, fetch_direct_answer,
};
use goat2_mobile_transport::pen::direct_hints::{DirectHintStore, DirectHintStoreConfig};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use goat2_mobile_transport::pen::pathrace::{DirectAddrCache, RelayWinnerCache};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HINTS_WAIT: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenHintStoreError {
    #[error("pen hint store failed: {reason}")]
    Failed { reason: String },
}

fn failed(reason: &str) -> PenHintStoreError {
    PenHintStoreError::Failed {
        reason: reason.into(),
    }
}

fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, PenHintStoreError> {
    guard_ffi(None, || Ok(f())).map_err(|_| failed("panic caught at FFI boundary"))
}

#[derive(uniffi::Object)]
pub struct PenDirectHintCache {
    store: Arc<DirectHintStore>,
}

#[uniffi::export]
pub fn pen_direct_hint_cache_open(
    path: String,
    channel: PenChannel,
) -> Result<Arc<PenDirectHintCache>, PenHintStoreError> {
    static OWNER: Mutex<Option<(String, Arc<PenDirectHintCache>)>> = Mutex::new(None);
    guarded(|| {
        if path.is_empty() {
            return Err(failed("empty direct hint file path"));
        }
        let mut owner = OWNER
            .lock()
            .map_err(|_| failed("direct hint owner unavailable"))?;
        if let Some((existing, cache)) = owner.as_ref() {
            return if existing == &path {
                Ok(cache.clone())
            } else {
                Err(failed("another direct hint file is already open"))
            };
        }
        let cache = PenDirectHintCache::open_file(path.clone().into(), channel, false);
        *owner = Some((path, cache.clone()));
        Ok(cache)
    })?
}

impl PenDirectHintCache {
    fn open_file(path: std::path::PathBuf, channel: PenChannel, allow_loopback: bool) -> Arc<Self> {
        let store = DirectHintStore::open(DirectHintStoreConfig {
            path: Some(path),
            channel: channel.into(),
            allow_loopback,
            now_ms: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64
            }),
        });
        Arc::new(Self { store })
    }

    /// Host integration tests only. Never expose a second writer or loopback through UniFFI.
    #[doc(hidden)]
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub fn open_loopback_for_test(path: std::path::PathBuf) -> Arc<Self> {
        Self::open_file(path, PenChannel::Release, true)
    }

    pub(super) fn admit(&self, node: &str) -> (&Self, String) {
        (self, self.store.dial_token(node))
    }
}

#[uniffi::export]
impl PenDirectHintCache {
    pub fn dial_token(&self, node_id: String) -> String {
        guarded(|| self.store.dial_token(&node_id)).unwrap_or_default()
    }
    pub fn shared_hints(&self, token: String, node_id: String, noise_pub_b64: String) -> String {
        guarded(|| self.store.shared_hints(&token, &node_id, &noise_pub_b64))
            .unwrap_or_else(|_| r#"{"direct":[],"relays":[]}"#.into())
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "flat dial report protocol shared with the Swift and Kotlin bridges"
    )]
    pub fn observe_shared(
        &self,
        token: String,
        node_id: String,
        noise_pub_b64: String,
        phone_pub_b64: String,
        winner: String,
        raced: String,
        refused: bool,
    ) -> String {
        guarded(|| {
            self.store.observe_shared(
                &token,
                &node_id,
                &noise_pub_b64,
                &phone_pub_b64,
                &winner,
                &raced,
                refused,
            )
        })
        .unwrap_or_default()
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "preserve the flat CompleteShared signature used by both native adapters"
    )]
    pub fn complete_shared(
        &self,
        reservation: String,
        token: String,
        node_id: String,
        noise_pub_b64: String,
        phone_pub_b64: String,
        answered: bool,
        direct: String,
        relays: String,
    ) {
        let _ = guarded(|| {
            self.store.complete_shared(
                &reservation,
                &token,
                &node_id,
                &noise_pub_b64,
                &phone_pub_b64,
                answered,
                &direct,
                &relays,
            )
        });
    }
    pub fn forget(&self, node_id: String) -> Result<(), PenHintStoreError> {
        self.forget_nodes(vec![node_id])
    }
    pub fn forget_stored_before(
        &self,
        node_id: String,
        at_ms: i64,
    ) -> Result<(), PenHintStoreError> {
        self.forget_nodes_stored_before(vec![node_id], at_ms)
    }
    pub fn clear(&self) -> Result<(), PenHintStoreError> {
        guarded(|| self.store.clear())?.map_err(|_| failed("could not clear direct hints"))
    }
    pub fn note_network_changed(&self) {
        let _ = guarded(|| self.store.note_network_changed());
    }
}

/// Not called by an app today, so not exported.
impl PenDirectHintCache {
    pub fn forget_nodes(&self, node_ids: Vec<String>) -> Result<(), PenHintStoreError> {
        guarded(|| self.store.forget_nodes(&node_ids))?
            .map_err(|_| failed("could not persist direct hint forget"))
    }
    pub fn forget_nodes_stored_before(
        &self,
        node_ids: Vec<String>,
        at_ms: i64,
    ) -> Result<(), PenHintStoreError> {
        guarded(|| {
            if at_ms < 0 {
                return Err(failed("negative cutoff"));
            }
            self.store
                .forget_nodes_stored_before(&node_ids, at_ms)
                .map_err(|_| failed("could not persist direct hint cutoff"))
        })?
    }
    /// Whether the cache file has been read, waiting at most `timeout_ms` (the native module resolves its launch
    /// marker on this; never call it on the main or JS thread with a nonzero timeout).
    pub fn wait_loaded(&self, timeout_ms: u32) -> bool {
        guarded(|| {
            self.store
                .wait_loaded(Duration::from_millis(u64::from(timeout_ms)))
        })
        .unwrap_or(false)
    }
}

/// Admission belongs to the manager. The store token independently fences
/// unpairs made through any other manager or the Go delegate.
pub(super) struct CachedDial {
    store: Arc<DirectHintStore>,
    token: String,
    node: String,
    key: String,
    phone: String,
    admitted: (u64, u64),
    pub(super) hints: CachedHints,
}
impl CachedDial {
    pub(super) fn begin(
        cache: &PenDirectHintCache,
        token: String,
        admitted: (u64, u64),
        opts: &PenDialOptions,
        id: &PenIdentity,
    ) -> Self {
        Self {
            store: cache.store.clone(),
            token,
            node: opts.node_id.clone(),
            key: encode_b64url(&opts.remote_noise_pub),
            phone: encode_b64url(id.noise_pub()),
            admitted,
            hints: CachedHints::default(),
        }
    }
    fn current(&self, admission: &DirectAddrCache) -> bool {
        admission.current_epoch(&self.node) == self.admitted
    }
    pub(super) async fn snapshot(&mut self, admission: &DirectAddrCache) {
        let store = self.store.clone();
        let (token, node, key) = (self.token.clone(), self.node.clone(), self.key.clone());
        let task = tokio::task::spawn_blocking(move || store.snapshot(&token, &node, &key));
        if let Ok(Ok((direct, relays))) = tokio::time::timeout(HINTS_WAIT, task).await
            && self.current(admission)
        {
            self.hints = CachedHints { direct, relays };
        }
    }
    pub(super) fn report_refusal(self, admission: &DirectAddrCache) {
        if self.current(admission) {
            self.store.observe_shared(
                &self.token,
                &self.node,
                &self.key,
                &self.phone,
                "",
                "",
                true,
            );
        }
    }
    pub(super) async fn report_session(
        self,
        admission: Arc<DirectAddrCache>,
        opts: PenDialOptions,
        id: PenIdentity,
        path: WinningPathKind,
        raced: Vec<String>,
        winners: RelayWinnerCache,
    ) {
        let winner = match path {
            WinningPathKind::Direct => "direct",
            WinningPathKind::Relay => "relay",
        };
        let raced = raced.join("\n");
        if !self.current(&admission) {
            return;
        }
        let reservation = self.store.observe_shared(
            &self.token,
            &self.node,
            &self.key,
            &self.phone,
            winner,
            &raced,
            false,
        );
        if reservation.is_empty() || !self.current(&admission) {
            return;
        }
        let answer = fetch_direct_answer(&opts, &id, &self.hints, &winners).await;
        let answered = answer.is_some();
        let (direct, relays) = answer.unwrap_or_default();
        let (direct, relays) = (direct.join("\n"), relays.join("\n"));
        if self.current(&admission) {
            self.store.complete_shared(
                &reservation,
                &self.token,
                &self.node,
                &self.key,
                &self.phone,
                answered,
                &direct,
                &relays,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mobile_transport::pen::wire::ChannelTag;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    // Gate the snapshot's clock so the admission change is deterministically
    // between token capture and the blocking task's return.
    #[tokio::test]
    async fn unpair_while_snapshot_is_pending_fences_hints_and_refusal() {
        let (entered, started) = tokio::sync::oneshot::channel();
        let entered = Mutex::new(Some(entered));
        let (release, gate) = mpsc::channel();
        let gate = Mutex::new(gate);
        let blocked = Arc::new(AtomicBool::new(false));
        let flag = blocked.clone();
        let store = DirectHintStore::open(DirectHintStoreConfig {
            path: None,
            channel: ChannelTag::Release,
            allow_loopback: true,
            now_ms: Arc::new(move || {
                if flag.swap(false, Ordering::SeqCst) {
                    entered.lock().unwrap().take().unwrap().send(()).unwrap();
                    gate.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }
                100000
            }),
        });
        let admission = Arc::new(DirectAddrCache::new());
        let node = "a".repeat(26);
        let key = encode_b64url(&[1; 32]);
        let token = store.dial_token(&node);
        let reservation = store.observe_shared(&token, &node, &key, "", "relay", "", false);
        store.complete_shared(
            &reservation,
            &token,
            &node,
            &key,
            "",
            true,
            "127.0.0.1:9",
            "",
        );
        let mut dial = CachedDial {
            store: store.clone(),
            token: token.clone(),
            node: node.clone(),
            key: key.clone(),
            phone: String::new(),
            admitted: admission.current_epoch(&node),
            hints: CachedHints::default(),
        };
        let fence = admission.clone();
        blocked.store(true, Ordering::SeqCst);
        let task = tokio::spawn(async move {
            dial.snapshot(&fence).await;
            assert_eq!(dial.hints, CachedHints::default());
            dial.report_refusal(&fence);
        });
        tokio::time::timeout(Duration::from_secs(10), started)
            .await
            .unwrap()
            .unwrap();
        admission.forget_node(&node);
        release.send(()).unwrap();
        task.await.unwrap();
        assert_eq!(store.snapshot(&token, &node, &key).0, ["127.0.0.1:9"]);
    }
}

//! `subscribe_providers` feed, flush coordination, and shared stamp-free wire frame cache.

use super::*;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProvidersFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    providers: &'a [goat2_contracts::ServerProviderEntry],
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    provider_handoff: bool,
}

const _: fn(&HostFrame) = |frame| {
    if let HostFrame::Providers {
        sub_id: _,
        machine: _,
        providers: _,
        provider_handoff: _,
    } = frame
    {}
};

/// A connection's providers subscriptions by subId: a flush asks the subscription's task to send
/// the list now if it has not sent the current one yet, and answers once it has.
pub(in crate::ws) type ProvidersFlush =
    Arc<std::sync::Mutex<HashMap<String, mpsc::UnboundedSender<oneshot::Sender<()>>>>>;

/// Every providers subscription the connection has now sends the current list (also when it did
/// not change: the web port waits for a providers frame after its refresh request) and this
/// returns once each has queued it; frames go out in queue order, so before anything sent next.
/// No timeout: a subscription task only queues a frame (never blocks), and one that ended or
/// was aborted (unsubscribed, replaced) drops its flush receiver, which ends its wait at once.
pub(in crate::ws) async fn flush_providers(subs: &ProvidersFlush) {
    let waits: Vec<oneshot::Receiver<()>> = subs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .filter_map(|flush| {
            let (done, wait) = oneshot::channel();
            flush.send(done).ok().map(|()| wait)
        })
        .collect();
    for wait in waits {
        let _ = wait.await;
    }
}

struct Sha256Writer(sha2::Sha256);

impl std::io::Write for Sha256Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest as _;
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Hashes `entries` with each `probe.checked_at` temporarily blanked via `std::mem::take`,
/// streaming JSON directly into SHA-256 without cloning the slice or allocating a JSON buffer.
fn hash_providers_stamp_free(entries: &mut [goat2_contracts::ServerProviderEntry]) -> [u8; 32] {
    use sha2::Digest as _;
    let mut saved: Vec<String> = Vec::with_capacity(entries.len());
    for entry in entries.iter_mut() {
        saved.push(std::mem::take(&mut entry.probe.checked_at));
    }
    let mut writer = Sha256Writer(sha2::Sha256::new());
    let _ = serde_json::to_writer(&mut writer, &*entries);
    for (entry, checked_at) in entries.iter_mut().zip(saved) {
        entry.probe.checked_at = checked_at;
    }
    writer.0.finalize().into()
}

/// Serializes `providers` with `probe.checkedAt` blanked into a 32-byte SHA-256 fingerprint so
/// each `subscribe_providers` task retains only 32 bytes instead of a full deep-cloned
/// `Vec<ServerProviderEntry>` to detect check-stamp-only probes.
#[cfg(test)]
pub(in crate::ws) fn providers_stamp_free_digest(
    providers: &[goat2_contracts::ServerProviderEntry],
) -> [u8; 32] {
    let mut normalized = providers.to_vec();
    hash_providers_stamp_free(&mut normalized)
}

struct CachedProvidersWire {
    entries: Vec<goat2_contracts::ServerProviderEntry>,
    norm_digest: [u8; 32],
    frame_plain: Option<SharedFrame>,
    frame_handoff: Option<SharedFrame>,
}

static PROVIDERS_WIRE: std::sync::LazyLock<std::sync::Mutex<Option<CachedProvidersWire>>> =
    std::sync::LazyLock::new(Default::default);

/// Returns `(stamp_free_digest, shared_frame)` for `(providers, provider_handoff)`, serializing
/// each distinct published provider list once across all connected subscriptions.
fn shared_providers_wire(
    providers: &[goat2_contracts::ServerProviderEntry],
    provider_handoff: bool,
) -> ([u8; 32], Option<SharedFrame>) {
    let mut guard = PROVIDERS_WIRE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cached) = guard.as_mut()
        && cached.entries.as_slice() == providers
    {
        let slot = if provider_handoff {
            &mut cached.frame_handoff
        } else {
            &mut cached.frame_plain
        };
        if slot.is_none() {
            *slot = SharedFrame::new(&ProvidersFrame {
                kind: "providers",
                sub_id: "",
                providers: &cached.entries,
                provider_handoff,
            });
        }
        return (cached.norm_digest, slot.clone());
    }
    let mut owned = providers.to_vec();
    let norm_digest = hash_providers_stamp_free(&mut owned);
    let frame = SharedFrame::new(&ProvidersFrame {
        kind: "providers",
        sub_id: "",
        providers: &owned,
        provider_handoff,
    });
    let mut cached = CachedProvidersWire {
        entries: owned,
        norm_digest,
        frame_plain: None,
        frame_handoff: None,
    };
    let slot = if provider_handoff {
        &mut cached.frame_handoff
    } else {
        &mut cached.frame_plain
    };
    *slot = frame;
    let out = slot.clone();
    *guard = Some(cached);
    (norm_digest, out)
}

/// `subscribe_providers`: the whole list once it exists, then again on every change and on
/// every flush (`refresh_providers`, before it answers). A change that only moved check stamps is
/// not sent (see [providers_stamp_free_digest]); the next list sent carries the newest stamps.
pub(in crate::ws) async fn providers(
    mut rx: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
    mut flush: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    provider_handoff: bool,
) {
    let full = tx.unbounded();
    let mut sent_digest: Option<[u8; 32]> = None;
    let mut send_current =
        |rx: &mut tokio::sync::watch::Receiver<crate::providers::ProviderList>, always: bool| {
            let borrowed = rx.borrow_and_update();
            let Some(providers) = borrowed.as_deref() else {
                return;
            };
            let (digest, shared) = shared_providers_wire(providers, provider_handoff);
            if !always && sent_digest == Some(digest) {
                return;
            }
            sent_digest = Some(digest);
            match shared {
                Some(frame) => send_shared(&full, &sub_id, &frame),
                None => send(
                    &full,
                    ProvidersFrame {
                        kind: "providers",
                        sub_id: &sub_id,
                        providers,
                        provider_handoff,
                    },
                ),
            }
        };
    send_current(&mut rx, true);
    loop {
        tokio::select! {
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                send_current(&mut rx, false);
            }
            Some(done) = flush.recv() => {
                send_current(&mut rx, true);
                let _ = done.send(());
            }
        }
    }
}

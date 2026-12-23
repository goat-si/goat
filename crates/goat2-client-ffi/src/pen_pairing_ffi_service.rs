//! [PenPairingService]'s internals behind its UniFFI exports: the panic guard, the pairing and room tables, the
//! lazy runtime and its shutdown, dial option checks and the account room event forwarder. The exports stay in
//! `pen_pairing_ffi.rs`: UniFFI hashes each export's `module_path!()` into its checksum.

use super::*;

/// An admission request whose assertion is zeroized when it drops, a panic's unwinding included.
pub(super) struct AdmitRequestGuard(pub(super) AccountAdmitRequest);

impl Drop for AdmitRequestGuard {
    fn drop(&mut self) {
        self.0.assertion_json.zeroize();
    }
}

pub(super) fn guard<T>(
    shutdown: Option<&AtomicBool>,
    f: impl FnOnce() -> Result<T, PenServiceError>,
) -> Result<T, PenServiceError> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        // A panic while the runtime is being shut down is the shutdown, not a fault to latch on.
        Err(_) if shutdown.is_some_and(|s| s.load(Ordering::Acquire)) => Err(shut_down()),
        Err(_) => Err(fault("panic caught at the FFI boundary")),
    }
}

// ---- The service ----

#[derive(Default)]
pub(super) struct Tables {
    runtime: Option<Runtime>,
    pub(super) shutdown: bool,
    pub(super) pairings: HashMap<String, Arc<ServicePair>>,
    pub(super) rooms: HashMap<String, Arc<AccountRoomSub>>,
}

pub(super) struct Inner {
    pub(super) config: PenPairingConfig,
    pub(super) tables: Mutex<Tables>,
    pub(super) winners: Arc<RelayWinnerCache>,
    /// Wakes every in-flight dial and blocking call at shutdown (with `canceled`).
    pub(super) cancel: Notify,
    pub(super) canceled: AtomicBool,
    pub(super) next_id: AtomicU64,
}

impl Inner {
    pub(super) fn tables(&self) -> MutexGuard<'_, Tables> {
        // Nothing panics while holding the lock, and every table stays consistent at each step.
        self.tables.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl PenPairingService {
    pub(super) fn channel(&self) -> ChannelTag {
        self.inner.config.channel.into()
    }

    pub(super) fn login_policy(&self) -> LoginPolicy {
        LoginPolicy {
            allow_loopback_http: self.inner.config.allow_loopback,
        }
    }

    pub(super) fn credential_policy(&self) -> RelayCredentialPolicy {
        RelayCredentialPolicy {
            channel: self.channel(),
            allow_loopback_http: self.inner.config.allow_loopback,
        }
    }

    pub(super) fn next_id(&self, prefix: &str) -> String {
        format!(
            "{prefix}-{}",
            self.inner.next_id.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    pub(super) fn guarded<T>(
        &self,
        f: impl FnOnce() -> Result<T, PenServiceError>,
    ) -> Result<T, PenServiceError> {
        // After shutdown every call fails the same way, whatever its arguments name.
        if self.inner.canceled.load(Ordering::Acquire) {
            return Err(shut_down());
        }
        guard(Some(&self.inner.canceled), f).map_err(|e| {
            // The shutdown empties the tables and ends the runtime, so what failed after it began failed because of it.
            if self.inner.canceled.load(Ordering::Acquire) {
                shut_down()
            } else {
                e
            }
        })
    }

    /// The runtime handle, made on first use; refused after shutdown.
    pub(super) fn handle(&self) -> Result<Handle, PenServiceError> {
        let mut t = self.inner.tables();
        if t.shutdown {
            return Err(shut_down());
        }
        if let Some(rt) = &t.runtime {
            return Ok(rt.handle().clone());
        }
        let rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("goat-pen-pairing")
            .enable_all()
            .build()
            .map_err(|_| fault("the runtime could not start"))?;
        let handle = rt.handle().clone();
        t.runtime = Some(rt);
        Ok(handle)
    }

    /// Run `fut` to its end on the service runtime from this (non-runtime) thread; shutdown ends it early.
    pub(super) fn block<T>(
        &self,
        fut: impl Future<Output = Result<T, PenServiceError>>,
    ) -> Result<T, PenServiceError> {
        if Handle::try_current().is_ok() {
            return Err(fault("called from inside an async runtime"));
        }
        let handle = self.handle()?;
        let inner = &self.inner;
        handle.block_on(async {
            let stop = inner.cancel.notified();
            tokio::pin!(stop);
            stop.as_mut().enable();
            if inner.canceled.load(Ordering::Acquire) {
                return Err(shut_down());
            }
            let ended = tokio::select! {
                biased;
                () = &mut stop => return Err(shut_down()),
                r = fut => r,
            };
            // The shutdown can begin after this poll looked at stop. The dying runtime then ends the request itself, as a
            // failure or as a "no", and neither is the service's answer.
            if inner.canceled.load(Ordering::Acquire) {
                return Err(shut_down());
            }
            ended
        })
    }

    pub(super) fn dial_options(
        &self,
        dial: &PenServiceDial,
        key: &str,
    ) -> Result<(PenDialOptions, PenIdentity), PenServiceError> {
        if !one_line(&dial.node_id) {
            return Err(invalid("node id"));
        }
        let remote = decode_key_32(&dial.remote_noise_pub_b64, "machine noise key")?;
        let identity = identity_from_key(key)?;
        if dial.relays.iter().any(|r| !one_line(r)) {
            return Err(invalid("relay"));
        }
        if dial.direct.len() > MAX_PEN_SERVICE_DIRECT as usize
            || dial.direct.iter().any(|d| !one_line(d))
        {
            return Err(invalid("direct address"));
        }
        if dial.relays.is_empty() && dial.direct.is_empty() {
            return Err(invalid("route (a relay or a direct address is required)"));
        }
        let timeout = timeout_of(dial.timeout_ms)?;
        let service = match dial.service.trim() {
            "" => "goat2".to_owned(),
            s if one_line(s) => s.to_owned(),
            _ => return Err(invalid("service")),
        };
        let config = &self.inner.config;
        Ok((
            PenDialOptions {
                channel: self.channel(),
                node_id: dial.node_id.trim().to_owned(),
                remote_noise_pub: *remote,
                relays: dial.relays.iter().map(|r| r.trim().to_owned()).collect(),
                direct: dial.direct.iter().map(|d| d.trim().to_owned()).collect(),
                service,
                ws_path: "/ws".to_owned(),
                pq_mode: PqMode::from(config.pq_mode),
                offer_rekey: true,
                ask_refusal: true,
                timeout,
                allow_loopback_direct: config.allow_loopback,
                enforce_relay_allowlist: config.enforce_relay_allowlist,
                fallback_relays: Vec::new(),
            },
            identity,
        ))
    }

    pub(super) fn pairing(&self, id: &str) -> Result<Arc<ServicePair>, PenServiceError> {
        self.inner
            .tables()
            .pairings
            .get(id)
            .cloned()
            .ok_or_else(|| PenServiceError::new(codes::PAIR_REQUEST, "pairing: unknown pairing"))
    }

    pub(super) fn room(&self, id: &str) -> Result<Arc<AccountRoomSub>, PenServiceError> {
        self.inner
            .tables()
            .rooms
            .get(id)
            .cloned()
            .ok_or_else(|| PenServiceError::new(codes::ACCOUNT_ROOM, "account room: unknown room"))
    }

    /// Release every stream and room and stop the runtime (idempotent). Nothing is called under the lock.
    pub(super) fn close_all(&self) {
        let (runtime, pairings, rooms) = {
            let mut t = self.inner.tables();
            t.shutdown = true;
            // Together with the flag above and before anything is taken, so a call that fails because of a step below sees
            // it, and no call stores a stream or room after it.
            self.inner.canceled.store(true, Ordering::Release);
            (
                t.runtime.take(),
                std::mem::take(&mut t.pairings),
                std::mem::take(&mut t.rooms),
            )
        };
        self.inner.cancel.notify_waiters();
        for pair in pairings.into_values() {
            pair.close();
        }
        for room in rooms.into_values() {
            room.stop();
        }
        if let Some(rt) = runtime {
            shutdown_runtime(rt);
        }
    }
}

/// Move the phone key out of a dial into a buffer zeroized on drop.
pub(super) fn take_dial_key(mut dial: PenServiceDial) -> (PenServiceDial, Zeroizing<String>) {
    let key = Zeroizing::new(std::mem::take(&mut dial.local_noise_key_b64));
    (dial, key)
}

fn shutdown_runtime(rt: Runtime) {
    // Never shut a runtime down from one of its own workers (Tokio panics), and never make the caller wait on it.
    let slot = Arc::new(Mutex::new(Some(rt)));
    let worker_slot = Arc::clone(&slot);
    if std::thread::Builder::new()
        .name("goat-pen-pairing-drop".into())
        .spawn(move || {
            if let Some(rt) = worker_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
            }
        })
        .is_err()
        && let Some(rt) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        if Handle::try_current().is_ok() {
            rt.shutdown_background();
        } else {
            rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
        }
    }
}

/// Forwards a room's events to the foreign sink under its room id; a failing or panicking sink is contained.
pub(super) struct RoomEvents {
    pub(super) room_id: String,
    pub(super) sink: Arc<dyn PenAccountRoomEvents>,
}

impl RoomEvents {
    fn call(&self, f: impl FnOnce(&dyn PenAccountRoomEvents, String)) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| f(&*self.sink, self.room_id.clone())));
    }
}

impl AccountRoomListener for RoomEvents {
    fn on_presence(&self, snapshot_json: String) {
        self.call(|s, id| s.on_presence(id, snapshot_json));
    }
    fn on_state(&self, state: String) {
        self.call(|s, id| s.on_state(id, state));
    }
    fn on_error(&self, message: String) {
        let message = safe_room_event_message(&message);
        self.call(|s, id| s.on_error(id, message));
    }
}

//! Secrets, client auth and memory state held once as `Inner.secrets` (PART_HOT W4 A2).

use super::*;

/// Secrets, client tokens, approval values and the memory service, held once as `Inner.secrets`
/// (PART_HOT W4 A2). The fields and their two locks (`memory_warned`, `secret_answers_in_flight`)
/// are private to this module; the rest of the crate goes through the accessors and methods below.
pub struct SecretsState {
    client_tokens: crate::auth::ClientTokenStore,
    approval_values: Arc<crate::secrets::approval_values::ApprovalValues>,
    /// P0-01.8: live sessions whose memory withdrawal is pending or failed ([memory_withdraw]).
    memory_withdrawals: memory_withdraw::MemoryWithdrawals,
    memory_warned: Mutex<HashSet<(ThreadId, u64)>>,
    /// Password-manager reference reader for external MCP server `SecretReference` slots and
    /// `AnswerSecretRequest` reference answers (`OnePasswordReader` by default, or test override).
    secret_reader: Arc<dyn crate::secrets::ReferenceReader>,
    provider_accounts: Arc<crate::secrets::ProviderAccounts>,
    /// Host-owned OS passkey backend (`default_passkey_backend()` by default, or test override).
    passkey_backend: Arc<dyn crate::secrets::PasskeyBackend>,
    /// Clock used by [Self::secret_requests] and secret request expiry checks.
    secret_clock: crate::secrets::Clock,
    /// Host-owned secure-input service (`<dataDir>/secrets`, Blocker S6 / docs/structure/71 I-3),
    /// initialized right after `Inner` is wrapped in `Arc` so its ledger holds only `Weak<Inner>`.
    secret_requests: OnceLock<Result<Arc<crate::secrets::SecretRequests>, String>>,
    /// Intake of sealed answers, set at start when its record of used requests opens.
    secret_intake: OnceLock<Arc<goat2_host_mesh::secret_intake::SecretIntake>>,
    /// Broadcast wakeup for waiting `handoff.create` callers (`Some(thread_id)` on resolution or
    /// run end; `None` on host shutdown).
    secret_events: broadcast::Sender<Option<ThreadId>>,
    /// In-flight `AnswerSecretRequest` counts by `(thread_id, request_id)` so a waiting
    /// `handoff.create` never reads `saved_ref` before `SecretRequests::answer` clears
    /// `unconfirmed`.
    secret_answers_in_flight: Mutex<HashMap<(ThreadId, RequestId), usize>>,
    /// Markdown-first memory store & Pen 2 memory sync service (Lane MS-H). Declared last so it
    /// drops where the flat `Inner.memory` field did, after `Inner.search`.
    memory: Arc<crate::memory::MemoryService>,
}

impl SecretsState {
    pub(super) fn new(
        client_tokens: crate::auth::ClientTokenStore,
        secret_reader: Arc<dyn crate::secrets::ReferenceReader>,
        provider_accounts: Arc<crate::secrets::ProviderAccounts>,
        passkey_backend: Arc<dyn crate::secrets::PasskeyBackend>,
        secret_clock: crate::secrets::Clock,
        secret_events: broadcast::Sender<Option<ThreadId>>,
        memory: Arc<crate::memory::MemoryService>,
    ) -> Self {
        Self {
            client_tokens,
            approval_values: Arc::new(crate::secrets::approval_values::ApprovalValues::default()),
            memory_withdrawals: Default::default(),
            memory_warned: Mutex::new(HashSet::new()),
            secret_reader,
            provider_accounts,
            passkey_backend,
            secret_clock,
            secret_requests: OnceLock::new(),
            secret_intake: OnceLock::new(),
            secret_events,
            secret_answers_in_flight: Mutex::new(HashMap::new()),
            memory,
        }
    }

    /// Bearer tokens of paired clients (`<dataDir>`).
    pub fn client_tokens(&self) -> &crate::auth::ClientTokenStore {
        &self.client_tokens
    }

    /// Approved secret values that every outgoing text is redacted against.
    pub fn approval_values(&self) -> &Arc<crate::secrets::approval_values::ApprovalValues> {
        &self.approval_values
    }

    /// Live sessions whose memory withdrawal is pending or failed.
    pub(super) fn memory_withdrawals(&self) -> &memory_withdraw::MemoryWithdrawals {
        &self.memory_withdrawals
    }

    /// Records that `(thread, process generation)` was warned about its memory use; true the first time.
    pub(super) fn note_memory_warned(&self, key: (ThreadId, u64)) -> bool {
        self.memory_warned.lock().expect("warned").insert(key)
    }

    pub(super) fn secret_reader(&self) -> &Arc<dyn crate::secrets::ReferenceReader> {
        &self.secret_reader
    }

    /// The 1Password accounts that a person edits in Settings.
    pub(super) fn provider_accounts(&self) -> &Arc<crate::secrets::ProviderAccounts> {
        &self.provider_accounts
    }

    pub(super) fn passkey_backend(&self) -> &Arc<dyn crate::secrets::PasskeyBackend> {
        &self.passkey_backend
    }

    pub(super) fn secret_clock(&self) -> &crate::secrets::Clock {
        &self.secret_clock
    }

    /// The once-initialized secure-input service; see [Host::secret_requests].
    pub(super) fn secret_requests(
        &self,
    ) -> &OnceLock<Result<Arc<crate::secrets::SecretRequests>, String>> {
        &self.secret_requests
    }

    pub(super) fn secret_intake(
        &self,
    ) -> &OnceLock<Arc<goat2_host_mesh::secret_intake::SecretIntake>> {
        &self.secret_intake
    }

    pub(super) fn secret_events(&self) -> &broadcast::Sender<Option<ThreadId>> {
        &self.secret_events
    }

    /// Counts one more in-flight answer for `key` ([Host::begin_secret_answer]).
    pub(super) fn begin_answer(&self, key: (ThreadId, RequestId)) {
        *self
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight")
            .entry(key)
            .or_insert(0) += 1;
    }

    /// Whether an answer for `key` is still confirming.
    pub(super) fn has_answer_in_flight(&self, key: &(ThreadId, RequestId)) -> bool {
        self.secret_answers_in_flight
            .lock()
            .expect("secret answers in flight")
            .get(key)
            .is_some_and(|count| *count > 0)
    }

    /// Counts one in-flight answer for `key` as done; the lock is released on return.
    pub(super) fn end_answer(&self, key: &(ThreadId, RequestId)) {
        let mut in_flight = self
            .secret_answers_in_flight
            .lock()
            .expect("secret answers in flight");
        if let Some(count) = in_flight.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                in_flight.remove(key);
            }
        }
        drop(in_flight);
    }

    /// The memory store and sync service.
    pub fn memory(&self) -> &Arc<crate::memory::MemoryService> {
        &self.memory
    }
}

impl Host {
    /// Intake of sealed answers. None until [Self::set_secret_intake], and on a host whose record did not open.
    pub fn secret_intake(&self) -> Option<&Arc<goat2_host_mesh::secret_intake::SecretIntake>> {
        self.inner.secrets.secret_intake().get()
    }

    /// Installs the intake once, and the deletion of what a removed device sent. False: it was already installed.
    pub fn set_secret_intake(
        &self,
        intake: Arc<goat2_host_mesh::secret_intake::SecretIntake>,
    ) -> bool {
        let host = self.downgrade();
        intake.set_remove_answer(Box::new(move |answer| {
            host.upgrade().is_some_and(|host| {
                host.discard_secret_answer(
                    &answer.thread_id.as_str().into(),
                    &answer.request_id.as_str().into(),
                )
            })
        }));
        self.track(&tokio::spawn(
            goat2_host_mesh::secret_intake::retry_removals(
                Arc::downgrade(&intake),
                goat2_host_ports::thread_rules::now_ms,
            ),
        ));
        self.inner.secrets.secret_intake().set(intake).is_ok()
    }

    /// True when no copy of the answer is left. An answer that is still being taken in may be stored after this, so it
    /// is not gone yet.
    fn discard_secret_answer(&self, thread_id: &ThreadId, request_id: &RequestId) -> bool {
        !self.has_in_flight_secret_answer(thread_id, request_id)
            && self
                .secret_requests()
                .is_some_and(|secrets| secrets.discard_answer(thread_id, request_id).is_ok())
    }
}

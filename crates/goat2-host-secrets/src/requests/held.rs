//! Answers that another machine sent from its Vault, once. They stay in memory and never reach the disk.
//!
//! Such a value belongs to the Vault of the other machine, so this one keeps no copy that outlives the task: it goes with
//! its one use, with the end of the asking run, after [HELD_LIFE], and with the process.

use std::sync::Weak;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::*;

/// As long as an offer for a sealed answer may be open.
pub const HELD_LIFE: Duration = Duration::from_secs(10 * 60);

struct Held {
    thread: ThreadId,
    until: Instant,
    value: Option<Zeroizing<Vec<u8>>>,
    /// Answers that are being stored right now.
    answering: u32,
    /// Nothing may be stored any more: the value was used, its time is over or the run ended.
    ended: bool,
}

impl Held {
    fn end(&mut self) {
        self.value = None;
        self.ended = true;
    }

    fn put(&mut self, value: &[u8]) -> Result<(), StoreError> {
        if self.ended {
            return Err(StoreError::Persist(std::io::ErrorKind::TimedOut.into()));
        }
        self.value = Some(Zeroizing::new(value.to_vec()));
        Ok(())
    }
}

/// The store of [SecretRequests]: names that are held live in memory, all others in the store below. A held name stays
/// known without its value after the end, so that a late write fails and never reaches the store below.
pub(super) struct HeldStore {
    below: Arc<dyn SecretStore>,
    held: Mutex<HashMap<String, Held>>,
}

impl HeldStore {
    pub(super) fn new(below: Arc<dyn SecretStore>) -> Arc<Self> {
        Arc::new(Self {
            below,
            held: Mutex::default(),
        })
    }

    fn held(&self) -> MutexGuard<'_, HashMap<String, Held>> {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        for item in held.values_mut().filter(|item| item.until <= now) {
            item.end();
        }
        held
    }

    /// The next value stored under this name stays in memory for at most this long.
    pub(super) fn hold(self: &Arc<Self>, name: &str, thread: &ThreadId, life: Duration) {
        let item = Held {
            thread: thread.clone(),
            until: Instant::now() + life,
            value: None,
            answering: 0,
            ended: false,
        };
        self.held().entry(name.to_owned()).or_insert(item).answering += 1;
        // Wipes the value also when nobody asks for it any more.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let store: Weak<Self> = Arc::downgrade(self);
            runtime.spawn(async move {
                tokio::time::sleep(life + Duration::from_millis(50)).await;
                if let Some(store) = store.upgrade() {
                    drop(store.held());
                }
            });
        }
    }

    /// Ends the time of a value now.
    #[cfg(test)]
    pub(super) fn run_out(&self, name: &str) {
        self.held().get_mut(name).unwrap().until = Instant::now();
    }

    pub(super) fn is_held(&self, name: &str) -> bool {
        self.held().contains_key(name)
    }

    /// The answer is stored, or it failed and nothing is left. After a failure the name is free for another answer.
    pub(super) fn answered(&self, name: &str, stored: bool) {
        let mut held = self.held();
        if let Some(item) = held.get_mut(name) {
            item.answering = item.answering.saturating_sub(1);
            if !stored && item.answering == 0 && item.value.is_none() {
                held.remove(name);
            }
        }
    }

    pub(super) fn forget_thread(&self, thread: &ThreadId) -> usize {
        let mut held = self.held();
        let mut ended = 0;
        for item in held.values_mut().filter(|item| item.thread == *thread) {
            ended += usize::from(item.value.is_some());
            item.end();
        }
        ended
    }
}

impl HeldStore {
    /// Removes a stored value and says whether there was one.
    fn take(&self, name: &str) -> bool {
        let mut held = self.held();
        let Some(item) = held.get_mut(name) else {
            return false;
        };
        let was_there = item.value.take().is_some();
        // A value taken back while it is being stored can be stored again by the same answer.
        if item.answering == 0 {
            item.end();
        }
        was_there
    }
}

impl SecretStore for HeldStore {
    fn directory(&self) -> Option<&Path> {
        self.below.directory()
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        if let Some(value) = self.held().get(name).and_then(|item| item.value.as_ref()) {
            return Ok(Some(value.to_vec()));
        }
        self.below.get(name)
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let mut held = self.held();
        let Some(item) = held.get_mut(name) else {
            return self.below.set(name, value);
        };
        // What an earlier answer left on disk is replaced.
        self.below.remove(name)?;
        item.put(value)
    }

    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let mut held = self.held();
        let Some(item) = held.get_mut(name) else {
            return self.below.create(name, value);
        };
        if item.value.is_some() || self.below.get(name)?.is_some() {
            return Err(StoreError::Persist(
                std::io::ErrorKind::AlreadyExists.into(),
            ));
        }
        item.put(value)
    }

    fn remove(&self, name: &str) -> Result<(), StoreError> {
        self.take(name);
        self.below.remove(name)
    }

    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        let was_held = self.take(name);
        Ok(self.below.remove_present(name)? || was_held)
    }

    fn consume_lock(&self) -> Arc<Mutex<()>> {
        self.below.consume_lock()
    }

    fn remove_stale_temporaries(&self, now_ms: i64) -> usize {
        self.below.remove_stale_temporaries(now_ms)
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        let mut names = self.below.names()?;
        let held = self.held();
        let live = held.iter().filter(|(_, item)| item.value.is_some());
        names.extend(live.map(|(name, _)| name.clone()));
        Ok(names)
    }
}

/// Holds a name while one answer is being stored, also when that answer is dropped while it waits.
pub(super) struct Answering<'a> {
    store: &'a HeldStore,
    name: &'a str,
    pub(super) stored: bool,
}

impl<'a> Answering<'a> {
    pub(super) fn new(store: &'a Arc<HeldStore>, name: &'a str, thread: &ThreadId) -> Self {
        store.hold(name, thread, HELD_LIFE);
        Self {
            store,
            name,
            stored: false,
        }
    }
}

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.store.answered(self.name, self.stored);
    }
}

impl SecretRequests {
    /// [Self::answer] with a value that another machine sent from its Vault. It must be for a page of one site, works
    /// only in the asking thread, and is never written to disk.
    pub async fn answer_from_other_vault(
        &self,
        input: SecretRequestAnswerInput,
    ) -> Result<(), SecretRequestError> {
        self.answer_as(input, true).await
    }

    /// Ends the values that other machines sent for this thread, at the end of its run.
    pub fn forget_from_other_vaults(&self, thread_id: &ThreadId) -> usize {
        let _guard = self.lock();
        self.held.forget_thread(thread_id)
    }

    /// The scope a use of this ref needs now.
    pub(super) async fn scope_of(
        &self,
        name: Option<&str>,
        thread_id: &ThreadId,
    ) -> Result<String, SecretRequestError> {
        let scope = if name.is_some_and(|name| self.held.is_held(name)) {
            self.ledger.other_vault_scope(thread_id).await
        } else {
            self.ledger.scope(thread_id).await
        };
        scope.map_err(|_| Reason::LoadFailed.into())
    }
}

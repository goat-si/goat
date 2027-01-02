//! Where a person's answers stay: in memory, for a short time, a few for each thread. They never reach the disk.

use std::sync::Weak;
use std::time::Duration;

use tokio::time::Instant;

use super::*;
use crate::store::{FileSecretStore, later};

/// How many answers of one thread may wait for their use.
pub const MAX_HELD_PER_THREAD: usize = 4;

struct Held {
    thread: ThreadId,
    until: Instant,
    value: Zeroizing<Vec<u8>>,
}

type HeldValues = Mutex<HashMap<String, Held>>;

/// The store of a host's [SecretRequests].
pub struct HeldStore {
    values: Arc<HeldValues>,
    /// The folder with the salt and other services' files. No answer goes there.
    files: FileSecretStore,
}

/// The values whose time is not over. The others are wiped.
fn live(values: &HeldValues) -> MutexGuard<'_, HashMap<String, Held>> {
    let mut values = values.lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    values.retain(|_, held| now < held.until);
    values
}

/// Deletes, unread, the answers that an older version left in `dir`, with their temporary copies:
/// `secret-request-<id>.bin` and `secret-request-<id>.bin.<uuid>.tmp`.
fn delete_earlier_answers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        tracing::warn!("the folder of older secret answers could not be listed");
        return;
    };
    for entry in entries.flatten() {
        let earlier_answer = entry
            .file_name()
            .to_str()
            .and_then(|name| name.split_once(".bin"))
            .is_some_and(|(name, _)| SecretRef::of_store_name(name).is_some());
        if earlier_answer && std::fs::remove_file(entry.path()).is_err() {
            tracing::warn!("a secret answer that an older version stored could not be deleted");
        }
    }
}

fn refused(kind: std::io::ErrorKind) -> StoreError {
    StoreError::Persist(kind.into())
}

impl HeldStore {
    /// `dir` is `<data_dir>/secrets`.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let dir = dir.into();
        let files = FileSecretStore::open(&dir)?;
        delete_earlier_answers(&dir);
        Ok(Self {
            values: Arc::default(),
            files,
        })
    }
}

#[cfg(test)]
impl HeldStore {
    /// How many values are in memory, without wiping the ones whose time is over.
    pub(super) fn kept(&self) -> usize {
        self.values.lock().unwrap().len()
    }
}

impl SecretStore for HeldStore {
    fn directory(&self) -> Option<&Path> {
        self.files.directory()
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(live(&self.values).get(name).map(|held| held.value.to_vec()))
    }

    /// Replaces a value that is still there, for the time it has left. A late write brings nothing back.
    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let mut values = live(&self.values);
        let held = values
            .get_mut(name)
            .ok_or_else(|| refused(std::io::ErrorKind::NotFound))?;
        held.value = Zeroizing::new(value.to_vec());
        Ok(())
    }

    fn create(&self, _name: &str, _value: &[u8]) -> Result<(), StoreError> {
        Err(refused(std::io::ErrorKind::Unsupported))
    }

    fn create_held(
        &self,
        name: &str,
        value: &[u8],
        thread: &ThreadId,
        life: Duration,
    ) -> Result<(), StoreError> {
        let mut values = live(&self.values);
        if values.contains_key(name) {
            return Err(refused(std::io::ErrorKind::AlreadyExists));
        }
        if values
            .values()
            .filter(|held| held.thread == *thread)
            .count()
            >= MAX_HELD_PER_THREAD
        {
            return Err(refused(std::io::ErrorKind::QuotaExceeded));
        }
        let held = Held {
            thread: thread.clone(),
            until: Instant::now() + life,
            value: Zeroizing::new(value.to_vec()),
        };
        values.insert(name.to_owned(), held);
        // Wipes the value also when nobody asks for it any more.
        let values: Weak<HeldValues> = Arc::downgrade(&self.values);
        later(life, move || {
            if let Some(values) = values.upgrade() {
                drop(live(&values));
            }
        });
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), StoreError> {
        self.remove_present(name).map(drop)
    }

    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        Ok(live(&self.values).remove(name).is_some())
    }

    fn consume_lock(&self) -> Arc<Mutex<()>> {
        self.files.consume_lock()
    }

    fn remove_stale_temporaries(&self, now_ms: i64) -> usize {
        // Again with every sweep: another program can hold a file open at the start.
        if let Some(dir) = self.files.directory() {
            delete_earlier_answers(dir);
        }
        self.files.remove_stale_temporaries(now_ms)
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        Ok(live(&self.values).keys().cloned().collect())
    }

    /// The salt. It names delivered files, so it outlives the process.
    fn get_or_create_random(&self, name: &str, bytes: usize) -> Result<Vec<u8>, StoreError> {
        self.files.get_or_create_random(name, bytes)
    }
}

impl StoredSecret {
    /// When the answer ends, whatever was done with it.
    pub(super) fn ends_at(&self) -> i64 {
        let life = if self.card_thread_id.is_some() || self.is_code == Some(true) {
            SHORT_ANSWER_TTL_MS
        } else if self.scope.starts_with(OTHER_VAULT_SCOPE) {
            OTHER_VAULT_TTL_MS
        } else {
            SECRET_REF_TTL_MS
        };
        self.saved_at + life
    }

    pub(super) fn life_left(&self, now: i64) -> Duration {
        Duration::from_millis(u64::try_from(self.ends_at() - now).unwrap_or_default())
    }

    pub(super) fn drop_old_security_code(&mut self, now: i64) {
        if now - self.saved_at >= SECURITY_CODE_TTL_MS {
            self.security_code.zeroize();
            self.security_code = None;
        }
    }
}

impl SecretRequests {
    /// [Self::answer] with a value that another machine sent from its Vault. It must be for a page of one site and works
    /// only in the asking thread, until its run ends.
    pub async fn answer_from_other_vault(
        &self,
        input: SecretRequestAnswerInput,
    ) -> Result<(), SecretRequestError> {
        self.answer_as(input, true).await
    }

    /// Ends the values that other machines sent for this thread, at the end of its run.
    pub fn forget_from_other_vaults(&self, thread_id: &ThreadId) -> usize {
        let _guard = self.lock();
        *self.ended_runs().entry(thread_id.clone()).or_default() += 1;
        let scope = other_vault_scope(thread_id);
        let names = self.store.names().unwrap_or_default();
        let theirs = names.iter().filter(|name| {
            let stored = self.stored(name).ok().flatten();
            stored.is_some_and(|stored| stored.scope == scope)
        });
        theirs.filter(|name| self.remove_logged(name)).count()
    }

    /// How often a run of a thread ended. An answer that began before the last end is not stored for the next run.
    pub(super) fn ended_runs(&self) -> MutexGuard<'_, HashMap<ThreadId, u64>> {
        self.ended_runs.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The stored envelope under `name`. `Ok(None)` when there is none or it is damaged.
    pub(super) fn stored(&self, name: &str) -> Result<Option<StoredSecret>, StoreError> {
        let bytes = self.store.get(name)?.map(Zeroizing::new);
        Ok(bytes.and_then(|bytes| serde_json::from_slice(&bytes).ok()))
    }

    /// The scope a use of this ref needs now. It never fits a secret of a message.
    pub(super) async fn scope_of(
        &self,
        name: Option<&str>,
        thread_id: &ThreadId,
    ) -> Result<String, SecretRequestError> {
        let stored = name.and_then(|name| self.stored(name).ok().flatten());
        let scope = if stored.is_some_and(|s| s.scope == other_vault_scope(thread_id)) {
            self.ledger.other_vault_scope(thread_id).await
        } else {
            self.ledger.scope(thread_id).await
        };
        scope.map_err(|_| Reason::LoadFailed.into())
    }

    /// [Self::scope_of] for a use that fills a page or an app. Only these may have a secret of a message: nothing else keeps
    /// it from being stored or sent elsewhere.
    pub(super) async fn fill_scope_of(
        &self,
        name: Option<&str>,
        thread_id: &ThreadId,
    ) -> Result<String, SecretRequestError> {
        // Fails for a thread that is gone.
        let scope = self.scope_of(name, thread_id).await?;
        let stored = name.and_then(|name| self.stored(name).ok().flatten());
        let own = message::message_scope(thread_id);
        let vault_fill = message::vault_fill_scope(thread_id);
        Ok(if stored.as_ref().is_some_and(|s| s.scope == own) {
            own
        } else if stored.is_some_and(|s| s.scope == vault_fill) {
            vault_fill
        } else {
            scope
        })
    }

    /// Wipes a card's security code after its minute, also when nothing asks for the card any more.
    pub(super) fn wipe_security_code_later(&self, name: &str) {
        let (store, lock, name) = (
            Arc::clone(&self.store),
            Arc::clone(&self.consume_lock),
            name.to_owned(),
        );
        later(
            Duration::from_millis(SECURITY_CODE_TTL_MS.unsigned_abs()),
            move || {
                let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                let bytes = store.get(&name).ok().flatten().map(Zeroizing::new);
                let stored = bytes.and_then(|b| serde_json::from_slice::<StoredSecret>(&b).ok());
                let Some(mut stored) = stored else { return };
                stored.security_code.zeroize();
                stored.security_code = None;
                let written = to_wiped_json(&stored).is_ok_and(|b| store.set(&name, &b).is_ok());
                if !written {
                    let _ = store.remove(&name);
                }
            },
        );
    }
}

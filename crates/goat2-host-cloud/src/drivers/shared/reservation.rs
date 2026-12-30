use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub(in crate::drivers) type SessionKey = (String, String);

pub(in crate::drivers) fn session_key(account: &str, session: &str) -> SessionKey {
    (account.to_owned(), session.to_owned())
}

/// The reserved sessions, each with what its driver attached. Its lock is never held across an await.
pub(in crate::drivers) struct ReservationTable<P = ()> {
    reserved: Mutex<HashMap<SessionKey, Option<P>>>,
}

impl<P> Default for ReservationTable<P> {
    fn default() -> Self {
        Self {
            reserved: Mutex::default(),
        }
    }
}

impl<P> ReservationTable<P> {
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionKey, Option<P>>> {
        self.reserved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// None while the session is reserved or busy. is_busy runs under the lock, so a step that records its turn and then
    /// lets go cannot slip between the two checks.
    pub(in crate::drivers) fn try_reserve_when(
        &'static self,
        account: &str,
        session: &str,
        is_busy: impl FnOnce(&SessionKey) -> bool,
    ) -> Option<Reserved<P>> {
        let key = session_key(account, session);
        let mut reserved = self.lock();
        match reserved.entry(key.clone()) {
            Entry::Occupied(_) => None,
            Entry::Vacant(free) => {
                if is_busy(&key) {
                    return None;
                }
                free.insert(None);
                Some(Reserved { table: self, key })
            }
        }
    }

    pub(in crate::drivers) fn reserve(
        &'static self,
        account: &str,
        session: &str,
    ) -> Option<Reserved<P>> {
        self.try_reserve_when(account, session, |_| false)
    }

    pub(in crate::drivers) fn is_reserved(&self, account: &str, session: &str) -> bool {
        self.lock().contains_key(&session_key(account, session))
    }

    pub(in crate::drivers) fn pending(&self, account: &str, session: &str) -> Option<P>
    where
        P: Clone,
    {
        self.lock()
            .get(&session_key(account, session))
            .and_then(Option::as_ref)
            .cloned()
    }
}

/// A session that gets one step at a time. Free again when dropped.
pub(in crate::drivers) struct Reserved<P: 'static = ()> {
    table: &'static ReservationTable<P>,
    key: SessionKey,
}

impl<P: 'static> Reserved<P> {
    pub(in crate::drivers) fn key(&self) -> &SessionKey {
        &self.key
    }

    pub(in crate::drivers) fn attach(&self, value: P) {
        if let Some(slot) = self.table.lock().get_mut(&self.key) {
            *slot = Some(value);
        }
    }
}

impl<P: 'static> Drop for Reserved<P> {
    fn drop(&mut self) {
        self.table.lock().remove(&self.key);
    }
}

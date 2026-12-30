//! Exact values that must be removed from approval text while their registrations live.
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, Weak};

use crate::requests::ZeroizingString;

#[derive(Default)]
pub struct ApprovalValues {
    publication: RwLock<()>,
    values: Mutex<HashMap<ZeroizingString, usize>>,
    /// Counts registrations, so work redacted before the publication guard can tell whether a
    /// value became live since.
    generation: AtomicU64,
    /// Publications in flight ([Self::publishing]), counted by the generation they started under.
    in_flight: Mutex<BTreeMap<u64, usize>>,
    published: Condvar,
}

/// A publication in flight, from before its redaction until it is published (its durable write
/// included). A registration returns only once every publication that started before it ended, so
/// nothing redacted without a value is published after that value's registration returned; the
/// publication guard itself is held only for the redaction, never across the write.
pub struct Publishing<'a> {
    owner: &'a ApprovalValues,
    generation: u64,
}

impl Drop for Publishing<'_> {
    fn drop(&mut self) {
        let mut in_flight = lock(&self.owner.in_flight);
        if let Some(count) = in_flight.get_mut(&self.generation) {
            *count -= 1;
            if *count == 0 {
                in_flight.remove(&self.generation);
            }
        }
        self.owner.published.notify_all();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Blocking waits leave the Tokio async workers ([tokio::task::block_in_place] on a multi-thread
/// runtime; as goat2_thread_store::off_async_workers).
fn off_async_workers<R>(work: impl FnOnce() -> R) -> R {
    use tokio::runtime::{Handle, RuntimeFlavor};
    if Handle::try_current().is_ok_and(|h| h.runtime_flavor() == RuntimeFlavor::MultiThread) {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

/// Dropping the registration removes one reference to the value. Debug never prints the value.
pub struct ApprovalValueRegistration {
    owner: Weak<ApprovalValues>,
    value: ZeroizingString,
}

/// A future issuer must return this type, so it cannot hand out a token before registration.
pub struct RegisteredScreenToken {
    value: ZeroizingString,
    _registration: ApprovalValueRegistration,
}

impl RegisteredScreenToken {
    pub fn expose(&self) -> &str {
        self.value.as_str()
    }
}

impl std::fmt::Debug for RegisteredScreenToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RegisteredScreenToken(<redacted>)")
    }
}

impl std::fmt::Debug for ApprovalValueRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApprovalValueRegistration(<redacted>)")
    }
}

impl ApprovalValues {
    pub fn register_screen_token(self: &Arc<Self>, value: String) -> Option<RegisteredScreenToken> {
        let registration = self.register(&value)?;
        Some(RegisteredScreenToken {
            value: ZeroizingString::new(value),
            _registration: registration,
        })
    }
    /// Empty values are rejected: an empty string is not a meaningful exact-match secret.
    pub fn register(self: &Arc<Self>, value: &str) -> Option<ApprovalValueRegistration> {
        if value.is_empty() {
            return None;
        }
        let live = {
            let _registration = self.publication.write().unwrap_or_else(|p| p.into_inner());
            let mut values = self.values.lock().unwrap_or_else(|p| p.into_inner());
            *values.entry(ZeroizingString::new(value)).or_default() += 1;
            self.generation.fetch_add(1, Ordering::SeqCst) + 1
        };
        // Publications that started before the value was live may carry it unredacted: they end
        // (written, synced, published) first. Later publications go on meanwhile.
        off_async_workers(|| {
            let mut in_flight = lock(&self.in_flight);
            while in_flight.range(..live).next().is_some() {
                in_flight = self
                    .published
                    .wait(in_flight)
                    .unwrap_or_else(|p| p.into_inner());
            }
        });
        Some(ApprovalValueRegistration {
            owner: Arc::downgrade(self),
            value: ZeroizingString::new(value),
        })
    }

    /// Start a publication ([Publishing]): hold it from before the redaction until the publish.
    pub fn publishing(&self) -> Publishing<'_> {
        let _publication = self.publication();
        let generation = self.generation();
        *lock(&self.in_flight).entry(generation).or_default() += 1;
        Publishing {
            owner: self,
            generation,
        }
    }

    /// Registrations so far. Read before redacting outside the publication guard and again under
    /// it: a change means a value became live in between.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// While this is held, a registration cannot become live during a publication.
    pub fn publication(&self) -> RwLockReadGuard<'_, ()> {
        self.publication.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether no live approval values are currently registered.
    pub fn is_empty(&self) -> bool {
        self.values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_empty()
    }

    /// Whether any live value occurs in `input` (no copy is made; [Self::redact] copies the text).
    pub fn occurs_in(&self, input: &str) -> bool {
        let values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        values.keys().any(|value| input.contains(value.as_str()))
    }

    /// Replace longest matching values in one pass; the replacement itself is never re-scanned.
    pub fn redact(&self, input: &str) -> String {
        let values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        // Nothing registered occurs: the text stays as it is (the loop below would copy it whole).
        // Tool output runs through here, up to megabytes per item.
        if !values.keys().any(|value| input.contains(value.as_str())) {
            return input.to_owned();
        }
        for marker in ["[REDACTED]", "[hidden]", "■", "●"] {
            let mut output = String::with_capacity(input.len());
            let mut rest = input;
            while let Some(c) = rest.chars().next() {
                if let Some(value) = values
                    .keys()
                    .filter(|value| rest.starts_with(value.as_str()))
                    .max_by_key(|value| value.len())
                {
                    output.push_str(marker);
                    rest = &rest[value.len()..];
                } else {
                    output.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
            // Markers or newly adjacent fragments can themselves contain a registered value.
            if !values.keys().any(|value| output.contains(value.as_str())) {
                return output;
            }
        }
        // In the unusual case that no marker is safe, discard this field without blocking approval.
        String::new()
    }
}

impl Drop for ApprovalValueRegistration {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            let _registration = owner.publication.write().unwrap_or_else(|p| p.into_inner());
            let mut values = owner.values.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(count) = values.get_mut(&self.value) {
                *count -= 1;
                if *count == 0 {
                    values.remove(&self.value);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_values_and_registration_lifetimes() {
        let registry = Arc::new(ApprovalValues::default());
        assert!(registry.register("").is_none());
        let short = registry.register("secret").unwrap();
        let long = registry.register("secret-long").unwrap();
        let duplicate = registry.register("secret").unwrap();
        assert_eq!(
            registry.redact("é secret-long / secret"),
            "é [REDACTED] / [REDACTED]"
        );
        drop(short);
        assert_eq!(registry.redact("secret"), "[REDACTED]");
        drop(duplicate);
        assert_eq!(registry.redact("secret-long secret"), "[REDACTED] secret");
        drop(long);
        assert_eq!(registry.redact("secret-long"), "secret-long");
        let _short = registry.register("E").unwrap();
        assert_eq!(registry.redact("E"), "[hidden]");
    }

    /// A registration is live for redaction at once, returns only after the publications that
    /// started before it ended, and holds up neither later publications nor their redaction.
    #[test]
    fn a_registration_waits_for_earlier_publications_only() {
        use std::time::{Duration, Instant};
        let registry = Arc::new(ApprovalValues::default());
        let earlier = registry.publishing();
        let other = Arc::clone(&registry);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let registration = other.register("LATE_CANARY").unwrap();
            done_tx.send(()).unwrap();
            registration
        });
        started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while registry.redact("LATE_CANARY") != "[REDACTED]" {
            assert!(Instant::now() < deadline, "the value never became live");
            std::thread::yield_now();
        }
        let later = registry.publishing();
        drop(registry.publication());
        assert!(
            done_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "the registration returned before an earlier publication ended"
        );
        drop(earlier);
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(later);
        drop(worker.join().unwrap());
    }

    #[test]
    fn registration_cannot_become_live_during_publication() {
        let registry = Arc::new(ApprovalValues::default());
        let publication = registry.publication();
        let other = Arc::clone(&registry);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let registration = other.register("RACE_CANARY").unwrap();
            done_tx.send(()).unwrap();
            registration
        });
        started_rx.recv().unwrap();
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
        assert_eq!(registry.redact("RACE_CANARY"), "RACE_CANARY");
        drop(publication);
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let registration = worker.join().unwrap();
        assert_eq!(registry.redact("RACE_CANARY"), "[REDACTED]");
        drop(registration);
    }

    #[test]
    fn screen_token_is_registered_before_exposure_and_removed_on_drop() {
        let registry = Arc::new(ApprovalValues::default());
        assert!(registry.register_screen_token(String::new()).is_none());
        let token = registry
            .register_screen_token("TOKEN_CANARY".into())
            .unwrap();
        assert_eq!(token.expose(), "TOKEN_CANARY");
        assert_eq!(registry.redact("use TOKEN_CANARY"), "use [REDACTED]");
        assert!(!format!("{token:?}").contains("TOKEN_CANARY"));
        drop(token);
        assert_eq!(registry.redact("TOKEN_CANARY"), "TOKEN_CANARY");
    }
}

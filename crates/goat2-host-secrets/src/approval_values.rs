//! Exact values that must be removed from approval text while their registrations live.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, Weak};

#[derive(Default)]
pub struct ApprovalValues {
    publication: RwLock<()>,
    values: Mutex<HashMap<String, usize>>,
    /// Counts registrations, so work redacted before the publication guard can tell whether a
    /// value became live since.
    generation: AtomicU64,
}

/// Dropping the registration removes one reference to the value. Debug never prints the value.
pub struct ApprovalValueRegistration {
    owner: Weak<ApprovalValues>,
    value: String,
}

/// A future issuer must return this type, so it cannot hand out a token before registration.
pub struct RegisteredScreenToken {
    value: String,
    _registration: ApprovalValueRegistration,
}

impl RegisteredScreenToken {
    pub fn expose(&self) -> &str {
        &self.value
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
            value,
            _registration: registration,
        })
    }
    /// Empty values are rejected: an empty string is not a meaningful exact-match secret.
    pub fn register(self: &Arc<Self>, value: &str) -> Option<ApprovalValueRegistration> {
        if value.is_empty() {
            return None;
        }
        let _registration = self.publication.write().unwrap_or_else(|p| p.into_inner());
        let mut values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        *values.entry(value.to_owned()).or_default() += 1;
        self.generation.fetch_add(1, Ordering::SeqCst);
        Some(ApprovalValueRegistration {
            owner: Arc::downgrade(self),
            value: value.to_owned(),
        })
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
            while !rest.is_empty() {
                if let Some(value) = values
                    .keys()
                    .filter(|value| rest.starts_with(value.as_str()))
                    .max_by_key(|value| value.len())
                {
                    output.push_str(marker);
                    rest = &rest[value.len()..];
                } else {
                    let c = rest.chars().next().expect("nonempty");
                    output.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
            // Markers or newly adjacent fragments can themselves contain a registered value.
            if !values.keys().any(|value| output.contains(value)) {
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

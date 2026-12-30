//! Which stored answers belong to a request.
//!
//! A ref is a random 128-bit id and names the stored value. The value carries its request's key, the keyed hash of thread
//! and request, so the request finds its answer again. Another answer to the same request gets another ref, and a ref that
//! was used or taken back never points at a later value.

use rand::RngCore as _;

use super::*;

/// A stored answer, without its value.
pub(super) struct StoredAnswer {
    pub name: String,
    /// The answer that stored it was recorded, so its ref can be used.
    pub confirmed: bool,
    pub in_flight: bool,
}

/// What is stored for one request.
#[derive(Default)]
pub(super) struct StoredAnswers {
    pub found: Vec<StoredAnswer>,
    /// A value could not be read now, so it may be this request's.
    pub unread: bool,
    /// A value is damaged, so nobody can tell whose it is. The sweep removes it.
    pub damaged: bool,
}

impl StoredAnswers {
    pub fn confirmed(&self) -> Option<SecretRef> {
        let answer = self.found.iter().find(|answer| answer.confirmed)?;
        SecretRef::of_store_name(&answer.name)
    }
}

impl SecretRef {
    pub(super) fn random() -> Self {
        let mut id = [0u8; 16];
        rand::rng().fill_bytes(&mut id);
        Self(format!("{SECRET_REF_PREFIX}{}", hex(&id)))
    }

    pub(super) fn of_store_name(name: &str) -> Option<Self> {
        let id = name.strip_prefix(STORE_NAME_PREFIX)?;
        let secret_ref = Self(format!("{SECRET_REF_PREFIX}{id}"));
        secret_ref.is_well_formed().then_some(secret_ref)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl SecretRequests {
    /// v1 `refFor` (:44-50): HMAC-SHA256 of thread and request id under the salt, 32 hex. Not a ref any more: it finds a
    /// request's answers and names the file its value is delivered in.
    pub(super) fn request_key(&self, thread_id: &ThreadId, request_id: &RequestId) -> String {
        let mut mac =
            <Hmac<sha2::Sha256> as hmac::digest::KeyInit>::new_from_slice(self.salt.as_bytes())
                .expect("HMAC takes any key");
        mac.update(thread_id.as_str().as_bytes());
        mac.update(b"\0");
        mac.update(request_id.as_str().as_bytes());
        hex(&mac.finalize().into_bytes()[..16])
    }

    /// Everything stored for this request. Call under the lock to act on it.
    pub(super) fn answers_to(&self, request_key: &str) -> StoredAnswers {
        let mut answers = StoredAnswers::default();
        let names = self.store.names().unwrap_or_else(|_| {
            answers.unread = true;
            Vec::new()
        });
        for name in names {
            if SecretRef::of_store_name(&name).is_none() {
                continue;
            }
            let bytes = match self.store.get(&name) {
                Ok(Some(bytes)) => Zeroizing::new(bytes),
                Ok(None) => continue,
                Err(_) => {
                    answers.unread = true;
                    continue;
                }
            };
            match serde_json::from_slice::<StoredSecret>(&bytes) {
                Ok(stored) if stored.request_key == request_key => {
                    answers.found.push(StoredAnswer {
                        confirmed: stored.unconfirmed.is_none(),
                        in_flight: stored.login_in_flight == Some(true),
                        name,
                    });
                }
                Ok(_) => {}
                Err(_) => answers.damaged = true,
            }
        }
        answers
    }

    /// v1 `savedRef` (:327-333): the ref minted when this request was saved, for the tool that
    /// asked.
    pub fn saved_ref(&self, thread_id: &ThreadId, request_id: &RequestId) -> Option<SecretRef> {
        // An answer still being recorded has no ref yet (final review 7).
        self.answers_to(&self.request_key(thread_id, request_id))
            .confirmed()
    }
}

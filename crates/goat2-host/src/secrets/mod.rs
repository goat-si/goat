//! The `secrets` host module (lane P3-V, PRD `secrets.md`): stage 1 secure input.
//!
//! A person answers a secure-input request in the composer dock; the value is stored on this
//! machine behind a one-use ref ([requests::SecretRequests]) and only the request's status reaches
//! the thread. Ported from GOAT v1 `apps/server/src/secrets/` and
//! `apps/server/src/auth/ServerSecretStore.ts` @ 916b5ccc1b2 (see `docs/PROVENANCE.md`).
//!
//! Values never reach the model, `goat.jsonl`, logs, screenshots or a phone: the thread side
//! ([requests::SecretRequestLedger]) only ever receives the value-free `SecretRequest`, value types
//! redact their `Debug`, and error texts are fixed strings. `tests.rs` checks this with marker
//! values.

pub mod authenticator;
pub mod one_password;
/// The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction).
pub use goat2_secret_redaction as redact;
pub mod requests;
pub mod store;

#[cfg(test)]
mod tests;

pub use one_password::OnePasswordReader;
pub use requests::{
    Clock, FillTarget, LedgerError, LedgerRequest, LoginDelivery, LoginItem, ReferenceReader,
    SECRET_REF_TTL_MS, SecretRef, SecretRequestError, SecretRequestLedger, SecretRequests,
    SecretValue, UseError, normalize_secret_origin, read_reference, system_clock,
};
pub use store::{FileSecretStore, SecretStore, StoreError};

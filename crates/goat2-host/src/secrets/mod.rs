//! The `secrets` host module (lane P3-V, PRD `secrets.md`): stage 1 secure input.
//!
//! A person answers a secure-input request in the composer dock; the value is stored on this
//! machine behind a one-use ref ([requests::SecretRequests]) and only the request's status reaches
//! the thread. Ported from GOAT v1 `apps/server/src/secrets/` and
//! `apps/server/src/auth/ServerSecretStore.ts` @ 916b5ccc1b2 (see `docs/PROVENANCE.md`).
//!
//! Values never reach the thread side ([requests::SecretRequestLedger] only ever receives the
//! value-free `SecretRequest`, so nothing reaches `goat.jsonl`), logs, `Debug` output or error
//! texts (fixed strings). `tests/secrets_canary.rs` checks exactly those with marker values
//! (including a card security code). The model, screenshot and phone surfaces are not wired to
//! this module yet; the canary covers each when it is.

pub mod authenticator;
pub mod one_password;
/// The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction).
pub use goat2_secret_redaction as redact;
pub mod approval_values;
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

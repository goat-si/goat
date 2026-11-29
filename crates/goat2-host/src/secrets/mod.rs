//! The `secrets` host module (lane P3-V, PRD `secrets.md`). This branch carries only the
//! redaction ruleset engine; the stage 1 secure-input service lands in its own slice.

/// The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction).
pub use goat2_secret_redaction as redact;

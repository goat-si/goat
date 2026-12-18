//! The login service's HTTP client (contract "Accounts", "Login service"): device flow, register, vouch, forget,
//! entitlement refresh, early access and account deletion.
//!
//! Ports: `pen/internal/login/client.go`.
//!
//! Owner: lane P2-G (account), part `local`.

mod errors;
pub use errors::{ConflictError, HTTPError, Sentinel, parse_conflict_error};

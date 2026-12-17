//! The saved `pq-require` marker: written as `require\n` (0600) by `--require-pq`; it counts only when it reads back
//! as `require` (trimmed), and only when `GOAT2_PEN_PQ` (`GOAT2_DEV_PEN_PQ` in a Dev build) is unset or empty: an
//! explicit value wins, off included. The policy values themselves belong to `goat2_pen_proto::pq` (lane P1-A).
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/cli/pqflag.go` (`SavePQRequire`, `SavedPQRequire`,
//! `ApplySavedPQRequire`).

use crate::dirs::{Home, env_name};
use crate::error::Result;

/// The marker's file name.
pub const PQ_REQUIRE_FILE: &str = "pq-require";

/// `ApplySavedPQRequire`'s rule as a pure function: the marker applies when the variable is empty and it is saved.
pub fn marker_applies(env_value: &str, saved: bool) -> bool {
    env_value.is_empty() && saved
}

impl Home {
    /// `SavePQRequire`.
    pub fn save_pq_require(&self) -> Result<()> {
        self.write_atomic(PQ_REQUIRE_FILE, b"require\n", 0o600)
    }

    /// `SavedPQRequire`.
    pub fn saved_pq_require(&self) -> bool {
        std::fs::read(self.path(PQ_REQUIRE_FILE))
            .is_ok_and(|b| String::from_utf8_lossy(&b).trim() == "require")
    }

    /// `ApplySavedPQRequire`'s decision for this process: whether the saved marker turns the policy to require.
    pub fn saved_pq_require_applies(&self) -> bool {
        let env = std::env::var_os(env_name(self.channel(), "PQ"));
        env.is_none_or(|v| v.is_empty()) && self.saved_pq_require()
    }
}

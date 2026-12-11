//! Refuses evaluate expressions that read or change browser cookies, Web Storage, IndexedDB,
//! Cache Storage, `navigator.credentials`, or `performance.getEntries*` — delegates directly to
//! `crate::screen::tabs::cookie_guard` so Desktop relay and Headless `direct_cdp` share one
//! single source of truth with zero drift.

/// Whether an expression is refused.
#[derive(Debug)]
pub(crate) struct EvaluateGuardVerdict {
    pub blocked: bool,
}

pub(crate) fn check_blocked_evaluate_expression(expression: &str) -> EvaluateGuardVerdict {
    EvaluateGuardVerdict {
        blocked: crate::screen::is_blocked_cookie_evaluate_expression(expression),
    }
}

#[cfg(test)]
#[path = "evaluate_guard_tests.rs"]
mod tests;

//! Rate-limit accounting for native forge requests: a 10% reserve and a fail-closed canary.
//!
//! Each credential scope starts unknown. The first request is the canary: it alone may go out
//! until its answer shows the provider's quota headers. A canary (or any later answer) without
//! well-formed quota headers marks the scope unverified for a cooldown, and every request in it is
//! refused until then. Only a canary moves a scope out of the unknown or unverified state, and an
//! answer to a request admitted before the scope's last canary or failed verification counts only
//! if it is itself a failed verification. A known quota admits background requests only while more
//! than 10% of the limit remains, so pollers never spend the share an interactive action needs.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use reqwest::header::HeaderMap;

use super::ForgeHttpError;

/// Default time an unverified scope stays refused before the next canary.
pub const DEFAULT_UNVERIFIED_COOLDOWN_MS: u64 = 60_000;
const MAX_SCOPES: usize = 1024;

/// The part of the limit kept back for interactive requests: 10%, rounded up, of a non-zero limit.
pub fn reserve_floor(limit: u64) -> u64 {
    limit.div_ceil(10)
}

/// One quota window as a provider last reported it. `reset_at_ms` is Unix epoch milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaSnapshot {
    pub limit: u64,
    pub remaining: u64,
    pub reset_at_ms: u64,
}

impl QuotaSnapshot {
    pub fn reserve(&self) -> u64 {
        reserve_floor(self.limit)
    }

    /// Background requests stop at the reserve; interactive ones may spend it down to zero.
    pub fn admits(&self, priority: QuotaPriority) -> bool {
        match priority {
            QuotaPriority::Background => self.remaining > self.reserve(),
            QuotaPriority::Interactive => self.remaining > 0,
        }
    }
}

/// Background (the default) is anything the person did not just ask for: polls, refreshes, prefetch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuotaPriority {
    #[default]
    Background,
    Interactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetKind {
    /// Unix epoch seconds (GitHub `x-ratelimit-reset`, GitLab `ratelimit-reset`).
    EpochSeconds,
    /// Seconds from the answer.
    DeltaSeconds,
}

/// Where a provider reports its quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuotaHeaders {
    limit: &'static str,
    remaining: &'static str,
    reset: &'static str,
    reset_kind: ResetKind,
}

impl QuotaHeaders {
    pub const GITHUB: Self = Self::new(
        "x-ratelimit-limit",
        "x-ratelimit-remaining",
        "x-ratelimit-reset",
        ResetKind::EpochSeconds,
    );
    pub const GITLAB: Self = Self::new(
        "ratelimit-limit",
        "ratelimit-remaining",
        "ratelimit-reset",
        ResetKind::EpochSeconds,
    );

    /// Header names must be lowercase.
    pub const fn new(
        limit: &'static str,
        remaining: &'static str,
        reset: &'static str,
        reset_kind: ResetKind,
    ) -> Self {
        Self {
            limit,
            remaining,
            reset,
            reset_kind,
        }
    }

    /// The quota in these headers, or `None` when any is missing, repeated, not a plain number, or
    /// inconsistent (a zero limit, more remaining than the limit).
    pub fn parse(&self, headers: &HeaderMap, now_ms: u64) -> Option<QuotaSnapshot> {
        let number = |name: &str| -> Option<u64> {
            let mut values = headers.get_all(name).iter();
            let value = values.next()?;
            if values.next().is_some() {
                return None;
            }
            let text = value.to_str().ok()?;
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            text.parse().ok()
        };
        let limit = number(self.limit)?;
        let remaining = number(self.remaining)?;
        let reset = number(self.reset)?;
        if limit == 0 || remaining > limit {
            return None;
        }
        let reset_at_ms = match self.reset_kind {
            ResetKind::EpochSeconds => reset.checked_mul(1000)?,
            ResetKind::DeltaSeconds => now_ms.checked_add(reset.checked_mul(1000)?)?,
        };
        Some(QuotaSnapshot {
            limit,
            remaining,
            reset_at_ms,
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum ScopeState {
    Unknown { canary_in_flight: bool },
    Known(QuotaSnapshot),
    Unverified { until_ms: u64 },
}

/// A scope's state and its generation: bumped by every canary and every failed verification, so
/// answers to requests admitted earlier cannot overwrite what came after them.
#[derive(Clone, Copy, Debug)]
struct Scope {
    state: ScopeState,
    generation: u64,
}

/// Per-credential quota accounting shared by every request of one provider backend.
pub struct QuotaGuard {
    headers: QuotaHeaders,
    cooldown_ms: u64,
    scopes: Mutex<HashMap<String, Scope>>,
}

impl std::fmt::Debug for QuotaGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuotaGuard")
            .field("headers", &self.headers)
            .field("cooldown_ms", &self.cooldown_ms)
            .finish_non_exhaustive()
    }
}

impl QuotaGuard {
    pub fn new(headers: QuotaHeaders) -> Arc<Self> {
        Self::with_cooldown(headers, DEFAULT_UNVERIFIED_COOLDOWN_MS)
    }

    pub fn with_cooldown(headers: QuotaHeaders, cooldown_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            headers,
            cooldown_ms,
            scopes: Mutex::new(HashMap::new()),
        })
    }

    pub fn headers(&self) -> QuotaHeaders {
        self.headers
    }

    /// The scope's last known quota (host diagnostics).
    pub fn snapshot(&self, scope: &str) -> Option<QuotaSnapshot> {
        match self.lock().get(scope).map(|scope| scope.state) {
            Some(ScopeState::Known(snapshot)) => Some(snapshot),
            _ => None,
        }
    }

    /// Admit one request attempt for `scope` at `now_ms`, or refuse it.
    pub fn admit(
        self: &Arc<Self>,
        scope: &str,
        priority: QuotaPriority,
        now_ms: u64,
    ) -> Result<QuotaPermit, ForgeHttpError> {
        let mut scopes = self.lock();
        if !scopes.contains_key(scope) && scopes.len() >= MAX_SCOPES {
            // Forget windows that already reset before refusing a new credential outright.
            scopes.retain(|_, scope| match scope.state {
                ScopeState::Known(s) => s.reset_at_ms > now_ms,
                ScopeState::Unverified { until_ms } => until_ms > now_ms,
                ScopeState::Unknown { canary_in_flight } => canary_in_flight,
            });
            if scopes.len() >= MAX_SCOPES {
                return Err(ForgeHttpError::QuotaPending);
            }
        }
        let entry = scopes.entry(scope.to_owned()).or_insert(Scope {
            state: ScopeState::Unknown {
                canary_in_flight: false,
            },
            generation: 0,
        });
        let canary = match entry.state {
            ScopeState::Known(snapshot) if snapshot.reset_at_ms > now_ms => {
                if !snapshot.admits(priority) {
                    return Err(ForgeHttpError::RateLimited {
                        retry_at: Some(snapshot.reset_at_ms),
                    });
                }
                entry.state = ScopeState::Known(QuotaSnapshot {
                    remaining: snapshot.remaining - 1,
                    ..snapshot
                });
                false
            }
            ScopeState::Unknown {
                canary_in_flight: true,
            } => return Err(ForgeHttpError::QuotaPending),
            ScopeState::Unverified { until_ms } if until_ms > now_ms => {
                return Err(ForgeHttpError::QuotaUnverified);
            }
            // Unknown, a window that has reset, or a cooldown that has passed: send one canary.
            _ => {
                entry.state = ScopeState::Unknown {
                    canary_in_flight: true,
                };
                entry.generation = entry.generation.wrapping_add(1);
                true
            }
        };
        Ok(QuotaPermit {
            guard: Arc::clone(self),
            scope: scope.to_owned(),
            canary,
            generation: entry.generation,
            resolved: false,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Scope>> {
        self.scopes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One admitted attempt. Report its answer with [QuotaPermit::observe]; dropping a canary without
/// an answer (a transport failure) lets the next request be the canary.
#[derive(Debug)]
pub struct QuotaPermit {
    guard: Arc<QuotaGuard>,
    scope: String,
    canary: bool,
    generation: u64,
    resolved: bool,
}

impl QuotaPermit {
    pub fn is_canary(&self) -> bool {
        self.canary
    }

    /// Record the quota an answer carried. Missing or malformed quota headers always fail closed;
    /// a good answer counts only within the generation it was admitted in, and only a canary moves
    /// the scope from unknown to known.
    pub fn observe(mut self, headers: &HeaderMap, now_ms: u64) {
        self.resolved = true;
        let parsed = self.guard.headers.parse(headers, now_ms);
        let mut scopes = self.guard.lock();
        let Some(entry) = scopes.get_mut(&self.scope) else {
            return;
        };
        let Some(seen) = parsed else {
            entry.state = ScopeState::Unverified {
                until_ms: now_ms.saturating_add(self.guard.cooldown_ms),
            };
            entry.generation = entry.generation.wrapping_add(1);
            return;
        };
        if entry.generation != self.generation {
            return;
        }
        entry.state = match entry.state {
            ScopeState::Known(local) if local.reset_at_ms == seen.reset_at_ms => {
                // Requests admitted after this one left already spent from the local count.
                ScopeState::Known(QuotaSnapshot {
                    remaining: seen.remaining.min(local.remaining),
                    ..seen
                })
            }
            ScopeState::Known(_) => ScopeState::Known(seen),
            ScopeState::Unknown { .. } if self.canary => ScopeState::Known(seen),
            state => state,
        };
    }
}

impl Drop for QuotaPermit {
    fn drop(&mut self) {
        if self.canary && !self.resolved {
            let mut scopes = self.guard.lock();
            if let Some(entry) = scopes.get_mut(&self.scope)
                && entry.generation == self.generation
                && matches!(entry.state, ScopeState::Unknown { .. })
            {
                entry.state = ScopeState::Unknown {
                    canary_in_flight: false,
                };
            }
        }
    }
}

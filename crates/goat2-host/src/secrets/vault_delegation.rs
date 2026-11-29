//! External vault delegation with a fallback to stage 0 (owner decision 2026-11-29, PRD
//! `part3/engines.md` section 9 and `secrets.md` P3-V hand-off).
//!
//! When a password manager outside GOAT signs the person in (today `aside exec` on the Aside
//! Vault path), the call gets [VAULT_DELEGATION_TIMEOUT] (60 s). On a timeout or a failure GOAT
//! does not retry: it falls back at once to stage 0, a [super::handoff] request asking the person to
//! sign in on that tab themselves, and the reason is shown on the request and told to the agent.
//!
//! Nothing here sees a value: the delegate signs in inside its own browser, and its failure is a
//! value-free [DelegationError] kind mapped to fixed copy (no text from the delegate is shown).

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId};

use super::handoff::{HandoffError, Handoffs, Requested};

/// How long a delegated sign-in may take before GOAT falls back to stage 0.
pub const VAULT_DELEGATION_TIMEOUT: Duration = Duration::from_secs(60);

/// Why a delegated sign-in did not finish. Value-free by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationError {
    /// The password manager or its runner is not available on this machine.
    Unavailable,
    /// The vault is locked.
    Locked,
    /// It has no login for this site.
    NoLogin,
    /// Any other failure.
    Failed,
}

/// A sign-in done by an external password manager in its own browser (for example `aside exec`).
/// Dropping the future cancels the attempt; an implementation ends the process it started then.
#[async_trait]
pub trait VaultDelegate: Send + Sync {
    async fn sign_in(&self, thread_id: &ThreadId, origin: &str) -> Result<(), DelegationError>;
}

/// Why GOAT fell back to stage 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackReason {
    TimedOut,
    Failed(DelegationError),
}

impl FallbackReason {
    /// The line shown on the hand-off request and told to the agent. Fixed copy, never the
    /// delegate's own text.
    pub fn text(&self, origin: &str) -> String {
        let why = match self {
            Self::TimedOut => "The password manager did not finish within 60 seconds.",
            Self::Failed(DelegationError::Unavailable) => "The password manager is not available.",
            Self::Failed(DelegationError::Locked) => "The password manager is locked.",
            Self::Failed(DelegationError::NoLogin) => {
                "The password manager has no login for this site."
            }
            Self::Failed(DelegationError::Failed) => "The password manager could not sign in.",
        };
        format!("{why} Sign in to {origin} on this tab yourself, then hand it back.")
    }
}

/// How a delegated sign-in ended.
#[derive(Debug, Clone)]
pub enum Delegated {
    SignedIn,
    /// Stage 0: a person was asked to sign in on the tab.
    HandedOff {
        reason: FallbackReason,
        request: Requested,
    },
}

/// Tries `delegate` once within `timeout` ([VAULT_DELEGATION_TIMEOUT] in the host); on a timeout or a
/// failure, asks a person to sign in on `tab_id` instead, with the reason. No retry loop.
pub async fn sign_in_or_hand_off(
    delegate: &dyn VaultDelegate,
    handoffs: &Handoffs,
    thread_id: &ThreadId,
    run_id: Option<&RunId>,
    origin: &str,
    tab_id: &str,
    timeout: Duration,
) -> Result<Delegated, HandoffError> {
    let reason = match tokio::time::timeout(timeout, delegate.sign_in(thread_id, origin)).await {
        Ok(Ok(())) => return Ok(Delegated::SignedIn),
        Ok(Err(error)) => FallbackReason::Failed(error),
        Err(_elapsed) => FallbackReason::TimedOut,
    };
    tracing::info!(
        fallback = ?reason,
        "a delegated sign-in fell back to the person (stage 0)"
    );
    let request = handoffs
        .request(thread_id, run_id, &reason.text(origin), Some(tab_id))
        .await?;
    Ok(Delegated::HandedOff { reason, request })
}

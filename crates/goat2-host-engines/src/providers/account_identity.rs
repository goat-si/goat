//! Which account an entry is signed in to, as pure logic: whether two sign-ins are one account, and whether a sign-in is
//! the account a caller means (docs/design/devlog/2026-12-29-ucp-p1-email-account-identity.md). Addresses are compared in
//! full and stay inside the host. [super::account_select] and [super::sign_in_check] connect it to the live providers.

use goat2_contracts::{ServerProviderAuth, ServerProviderAuthStatus};

use super::usage_account;

/// Who an entry is signed in as: its last check, and the account id its provider reported with its limits.
#[derive(Debug, Clone, Copy)]
pub struct SignIn<'a> {
    pub auth: &'a ServerProviderAuth,
    pub account_id: Option<&'a str>,
}

/// Whether two sign-ins of one driver are the same account: the same email and the same workspace. One Codex
/// email can hold a personal account and several workspaces, which only the account id tells apart. A side
/// that names no full email, reaches a custom endpoint, or is a Codex sign-in whose account id is not known
/// yet matches nothing, so a login is never refused on a guess.
pub fn same_account(driver: &str, a: SignIn<'_>, b: SignIn<'_>) -> bool {
    let key = |sign_in: SignIn<'_>| {
        let address = signed_in_address(sign_in.auth).ok()?;
        let scope = account_scope(driver, sign_in);
        (scope.is_some() || !usage_account::needs_account_id(driver)).then_some((address, scope))
    };
    key(a).is_some_and(|a| key(b) == Some(a))
}

/// A full address, trimmed and lowercased. A masked one (`b•••@example.com`) fits several accounts, so it names nobody.
fn full_address(text: &str) -> Option<String> {
    let address = text.trim().to_lowercase();
    let (local, domain) = address.rsplit_once('@')?;
    let cut = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '•' | '…' | '*');
    (!local.is_empty() && !domain.is_empty() && !address.contains(cut)).then_some(address)
}

/// The full address a sign-in reaches its provider with.
fn signed_in_address(auth: &ServerProviderAuth) -> Result<String, UnconfirmedReason> {
    match auth.status {
        ServerProviderAuthStatus::Unknown => Err(UnconfirmedReason::NotChecked),
        ServerProviderAuthStatus::Unauthenticated => Err(UnconfirmedReason::NotSignedIn),
        ServerProviderAuthStatus::Authenticated if auth.endpoint.is_some() => {
            Err(UnconfirmedReason::CustomEndpoint)
        }
        ServerProviderAuthStatus::Authenticated => auth
            .email
            .as_deref()
            .and_then(full_address)
            .ok_or(UnconfirmedReason::NoAddress),
    }
}

pub(super) fn named(id: Option<&str>) -> Option<String> {
    id.map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// What tells accounts of one address apart: the workspace, or for Codex the account id when it is known.
fn account_scope(driver: &str, sign_in: SignIn<'_>) -> Option<String> {
    let account_id = sign_in
        .account_id
        .filter(|_| usage_account::needs_account_id(driver));
    named(account_id).or_else(|| named(sign_in.auth.workspace_id.as_deref()))
}

/// The account a caller means. It stays inside the host: it is not serialized, and its Debug text names nobody.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountExpectation {
    address: String,
    account_id: Option<String>,
}

impl AccountExpectation {
    /// email is the full address of the account, account_id the provider's id of its account or workspace. None for
    /// a masked or incomplete address, which could mean several accounts.
    pub fn new(email: &str, account_id: Option<&str>) -> Option<Self> {
        Some(Self {
            address: full_address(email)?,
            account_id: named(account_id),
        })
    }

    pub(super) fn names_account_id(&self) -> bool {
        self.account_id.is_some()
    }
}

impl std::fmt::Debug for AccountExpectation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountExpectation").finish_non_exhaustive()
    }
}

/// Why the host cannot say which account an entry uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnconfirmedReason {
    /// No check has read the entry since its sign-in may have changed.
    NotChecked,
    /// A sign-in of the entry is open or being checked.
    SigningIn,
    NotSignedIn,
    /// Its work goes to another endpoint than the provider's own, so the address says nothing.
    CustomEndpoint,
    /// The provider names no address, or only a masked one. API keys have none.
    NoAddress,
    /// An account id is expected, and the last check read none.
    NoAccountId,
    /// The address has several workspaces here, and only an account id tells which one is meant.
    SeveralWorkspaces,
}

impl UnconfirmedReason {
    fn sentence(self) -> &'static str {
        match self {
            Self::NotChecked => "It has not been checked since its sign-in may have changed.",
            Self::SigningIn => "Its sign-in is not finished.",
            Self::NotSignedIn => "It is not signed in.",
            Self::CustomEndpoint => "It uses a custom endpoint.",
            Self::NoAddress => "Its provider does not name the full address of the account.",
            Self::NoAccountId => "Its last check did not name the account id.",
            Self::SeveralWorkspaces => {
                "Several workspaces use this address, so the account id is needed too."
            }
        }
    }
}

/// How an entry compares with an [AccountExpectation]. Names entries by id only, never an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountMatchOutcome {
    /// The entry is signed in to the expected account.
    Matched { instance_id: String },
    /// A sign-in was refused as a duplicate, and the entry that already has the account is the expected one.
    AlreadySatisfied { instance_id: String },
    /// The host cannot say. Nothing may be changed on the guess that it is the expected account.
    IdentityUnconfirmed {
        instance_id: String,
        reason: UnconfirmedReason,
    },
    /// The entry is signed in to another account. None when every entry of the provider is.
    Mismatch { instance_id: Option<String> },
}

impl AccountMatchOutcome {
    /// The reason code and text of an answer that must stop a change, None when the account is the expected one.
    pub fn refusal(&self) -> Option<(&'static str, String)> {
        match self {
            Self::Matched { .. } | Self::AlreadySatisfied { .. } => None,
            Self::IdentityUnconfirmed {
                instance_id,
                reason,
            } => Some((
                "identity_unconfirmed",
                format!(
                    "GOAT cannot confirm that {instance_id} uses the expected account. {}",
                    reason.sentence()
                ),
            )),
            Self::Mismatch { instance_id } => Some((
                "account_mismatch",
                match instance_id {
                    Some(id) => format!("{id} is signed in to another account than expected."),
                    None => {
                        "No entry of this provider is signed in to the expected account.".into()
                    }
                },
            )),
        }
    }
}

/// Compares the account instance_id is signed in to with the expected one, by full address and, when expected
/// names one, by account id.
pub(super) fn match_account(
    driver: &str,
    instance_id: &str,
    expected: &AccountExpectation,
    sign_in: SignIn<'_>,
) -> AccountMatchOutcome {
    let unconfirmed = |reason| AccountMatchOutcome::IdentityUnconfirmed {
        instance_id: instance_id.to_owned(),
        reason,
    };
    let address = match signed_in_address(sign_in.auth) {
        Ok(address) => address,
        Err(reason) => return unconfirmed(reason),
    };
    let same = address == expected.address
        && match &expected.account_id {
            None => true,
            Some(wanted) => match account_scope(driver, sign_in) {
                None => return unconfirmed(UnconfirmedReason::NoAccountId),
                Some(scope) => scope == *wanted,
            },
        };
    if same {
        AccountMatchOutcome::Matched {
            instance_id: instance_id.to_owned(),
        }
    } else {
        AccountMatchOutcome::Mismatch {
            instance_id: Some(instance_id.to_owned()),
        }
    }
}

#[cfg(test)]
#[path = "account_identity_tests.rs"]
mod tests;

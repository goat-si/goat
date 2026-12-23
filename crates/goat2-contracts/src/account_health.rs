//! Whether one provider account can take work now, as the host that runs it judged from errors and usage
//! readings its official CLI produced ([crate::ServerProviderEntry::account_health]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// Whether an account can take work.
    pub enum AccountHealthStatus {
    Open => "open",
    /// Closed until a time the host knows or estimates.
    Cooldown => "cooldown",
    /// The plan limits are used up and the account goes on with paid credits.
    CreditsActive => "credits_active",
    /// Closed until a person or the provider changes something.
    Closed => "closed",
    }
}

crate::open_enum! {
    /// Why an account cannot take work.
    pub enum AccountClosedReason {
    RateLimited => "rate_limited",
    QuotaExhausted => "quota_exhausted",
    /// The plan limits are used up and paid credits remain, which codexAllowExtraCredits keeps unspent.
    CreditsProtected => "credits_protected",
    Paused => "paused",
    SignedOut => "signed_out",
    NeedsReauth => "needs_reauth",
    AccountDeactivated => "account_deactivated",
    OrgDisabled => "org_disabled",
    BillingRefused => "billing_refused",
    DuplicateLogin => "duplicate_login",
    }
}

/// Which provider new work runs on when it names no account, so the machine that runs it can choose one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountSelector {
    pub driver: String,
    /// The registry agent. Registry agents share a driver, but each is a provider of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_agent_id: Option<String>,
}

impl AccountSelector {
    pub fn driver(driver: &str) -> Self {
        Self {
            driver: driver.to_owned(),
            acp_agent_id: None,
        }
    }
}

/// One account's health. Names no email, token or provider error text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountHealth {
    pub status: AccountHealthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub closed_reason: Option<AccountClosedReason>,
    /// When the limit ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cooldown_until: Option<String>,
    /// The limit that is used up (for example five_hour or gemini). On an open account it names a limit of
    /// one model family, which leaves the account's other models usable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cooldown_bucket: Option<String>,
    /// Moves whenever the instance's sign-in may have changed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub credential_generation: Option<u64>,
    /// Another instance of the same provider that is signed in to the same account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duplicate_of_instance_id: Option<crate::ids::ProviderInstanceId>,
    /// Where the provider lets the person appeal, an https address of the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub appeal_url: Option<String>,
    /// One fixed sentence a person can read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diagnostic_reason: Option<String>,
}

//! Whether a provider account can take work, as pure logic: what a provider error means for its driver,
//! the cooldowns that follow, and which account a session gets when it names none
//! (docs/design/devlog/2026-12-22-multi-account-detection-core.md). [super::account_select] connects it to
//! the live providers. Nothing here contacts a provider: every verdict comes from an error or a usage
//! reading an official CLI already produced.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use goat2_contracts::{
    AccountClosedReason, AccountHealthStatus, ProviderAccountHealth, ProviderUsageSnapshot,
    ProviderUsageStatus, ServerProviderAuth, ServerProviderAuthStatus, UsageWindowKind,
};
use goat2_engine_api::{AccountErrorCode, AccountSignal};
use serde::{Deserialize, Serialize};

use super::usage_account;

const MINUTE_MS: i64 = 60_000;
/// Wait after a rate limit or a refused request that states none.
pub const RATE_LIMIT_ESTIMATE_MS: i64 = MINUTE_MS;
/// Wait after a used-up quota that states no reset: long enough not to hammer it, short enough to notice
/// that it is back.
pub const QUOTA_ESTIMATE_MS: i64 = 15 * MINUTE_MS;
/// After this long a closed sign-in may be tried again by the next new session. A person can sign in again
/// outside GOAT as the same user, which no check can tell apart from the old sign-in.
pub const QUARANTINE_RECHECK_MS: i64 = 24 * 60 * MINUTE_MS;

/// The bucket of a limit on the whole account.
pub const ACCOUNT_BUCKET: &str = "account";
const UPSTREAM_PREFIX: &str = "provider:";
const CLAUDE: &str = "claudeAgent";
const CODEX: &str = "codex";
const ANTIGRAVITY: &str = "antigravity";
const OPENCODE: &str = "opencode";

/// What one provider error means for an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub reason: AccountClosedReason,
    /// Closed until the sign-in changes: retrying cannot help.
    pub terminal: bool,
    pub bucket: String,
    pub reset_at_ms: i64,
    /// The provider stated the reset.
    pub official_reset: bool,
    pub appeal_url: Option<String>,
}

/// The limit a driver's error counts against when the error names none. Antigravity meters Gemini and
/// third-party models apart, and one OpenCode, Pi or Omo instance reaches several upstream accounts.
fn default_bucket(driver: &str, model: Option<&str>) -> String {
    match driver {
        ANTIGRAVITY => match model {
            Some(model) if model.to_ascii_lowercase().contains("gemini") => "gemini".to_owned(),
            Some(_) => "3p".to_owned(),
            None => ACCOUNT_BUCKET.to_owned(),
        },
        OPENCODE | "pi" | "omo" => upstream(model).map_or_else(
            || ACCOUNT_BUCKET.to_owned(),
            |up| format!("{UPSTREAM_PREFIX}{up}"),
        ),
        _ => ACCOUNT_BUCKET.to_owned(),
    }
}

fn upstream(model: Option<&str>) -> Option<String> {
    let (provider, _) = model?.split_once('/')?;
    (!provider.is_empty() && provider.len() <= 64).then(|| provider.to_ascii_lowercase())
}

/// Whether bucket limits only some of the account's models.
pub fn is_model_scoped(bucket: &str) -> bool {
    bucket == "gemini"
        || bucket == "3p"
        || bucket.starts_with(UPSTREAM_PREFIX)
        || bucket.starts_with("seven_day_")
}

/// Whether a limit on bucket stops model. A model nobody named is not stopped by a scoped limit.
pub fn bucket_covers(bucket: &str, model: Option<&str>) -> bool {
    if !is_model_scoped(bucket) {
        return true;
    }
    let Some(model) = model else {
        return false;
    };
    let lower = model.to_ascii_lowercase();
    if let Some(up) = bucket.strip_prefix(UPSTREAM_PREFIX) {
        return upstream(Some(model)).as_deref() == Some(up);
    }
    match bucket {
        "gemini" => lower.contains("gemini"),
        "3p" => !lower.contains("gemini"),
        _ => bucket
            .strip_prefix("seven_day_")
            .is_some_and(|family| lower.contains(family)),
    }
}

/// What signal means for an account of driver that ran model; None when it says nothing about the account.
pub fn classify(
    driver: &str,
    model: Option<&str>,
    signal: &AccountSignal,
    now_ms: i64,
) -> Option<Verdict> {
    use AccountClosedReason as R;
    use AccountErrorCode as C;
    enum Kind {
        Terminal,
        Limit(i64),
        /// A refusal that passes by itself, whatever wait the text around it names.
        Pause,
    }
    let limit = |reason| Some((reason, Kind::Limit(QUOTA_ESTIMATE_MS)));
    let short = |reason| Some((reason, Kind::Limit(RATE_LIMIT_ESTIMATE_MS)));
    let terminal = |reason| Some((reason, Kind::Terminal));
    let found = match signal.code {
        // Grok's billing page refuses private accounts, and a usage page that asks for a sign-in: the
        // account itself still works.
        Some(C::PrivacyMode | C::UsageViewSignIn) => None,
        Some(C::OrgDisabled) => terminal(R::OrgDisabled),
        Some(C::TosViolation | C::AccountDeactivated | C::SubscriptionInactive) => {
            terminal(R::AccountDeactivated)
        }
        Some(C::PlanChanged | C::CredentialsRevoked | C::ValidationRequired | C::AccessRefused) => {
            terminal(R::NeedsReauth)
        }
        Some(C::SpendLimit | C::BillingRequired) => terminal(R::BillingRefused),
        Some(C::CreditsDepleted | C::SubscriptionSharing | C::UsageLimit) => {
            limit(R::QuotaExhausted)
        }
        Some(C::RateLimit) => short(R::RateLimited),
        None => match (signal.http_status?, driver) {
            (402, _) => terminal(R::BillingRefused),
            (429, _) => short(R::RateLimited),
            // An overloaded service says nothing about the account unless it names a reset.
            (529, _) if signal.reset_at_ms.is_some() => short(R::RateLimited),
            // Antigravity answers 401 and 403 for passing trouble too: a short pause, no verdict. A
            // sign-in that ended for good arrives as CredentialsRevoked.
            (401 | 403, ANTIGRAVITY) => Some((R::RateLimited, Kind::Pause)),
            (401, _) => terminal(R::NeedsReauth),
            // OpenCode Go: not offered on this plan. Codex and Claude: a policy or model refusal.
            (403, OPENCODE | CODEX | CLAUDE) => None,
            (403, _) => terminal(R::NeedsReauth),
            _ => None,
        },
    };
    let (reason, kind) = found?;
    let is_terminal = matches!(kind, Kind::Terminal);
    let bucket = match &signal.bucket {
        Some(bucket) if !is_terminal => bucket.clone(),
        // A refused Antigravity account is refused for every model.
        _ if is_terminal && driver == ANTIGRAVITY => ACCOUNT_BUCKET.to_owned(),
        _ => default_bucket(driver, model),
    };
    let official = signal.reset_at_ms.filter(|at| *at > now_ms);
    let (reset_at_ms, official_reset) = match kind {
        Kind::Terminal => (now_ms.saturating_add(QUARANTINE_RECHECK_MS), false),
        Kind::Pause => (now_ms.saturating_add(RATE_LIMIT_ESTIMATE_MS), false),
        Kind::Limit(estimate) => (
            official.unwrap_or_else(|| now_ms.saturating_add(estimate)),
            official.is_some(),
        ),
    };
    Some(Verdict {
        reason,
        terminal: is_terminal,
        bucket,
        reset_at_ms,
        official_reset,
        appeal_url: signal.appeal_url.clone(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CooldownKey {
    pub driver: String,
    pub instance_id: String,
    pub bucket: String,
    pub credential_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CooldownEntry {
    pub reset_at_ms: i64,
    /// When the provider last said so. Only a turn started or a reading taken after it can end a stated reset.
    #[serde(default)]
    pub recorded_at_ms: i64,
    pub reason: AccountClosedReason,
    pub official_reset: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appeal_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    #[serde(flatten)]
    key: CooldownKey,
    #[serde(flatten)]
    entry: CooldownEntry,
}

/// The account-health file: ids, reasons and times only.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthFile {
    #[serde(default)]
    generations: BTreeMap<String, u64>,
    #[serde(default)]
    cooldowns: Vec<Row>,
    /// The opaque account key (never the email) of each instance that has a cooldown.
    #[serde(default)]
    accounts: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    kinds: BTreeMap<String, AccountKind>,
}

/// How an instance signs in, as its last finished check read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountKind {
    /// With an API key, which bills per use.
    pub api_key: bool,
    /// False once the sign-in may have changed since that check.
    pub current: bool,
}

/// The cooldowns of every account, fenced by the generation of its sign-in.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CooldownBook {
    generations: BTreeMap<String, u64>,
    entries: BTreeMap<CooldownKey, CooldownEntry>,
    accounts: BTreeMap<String, String>,
    /// Per instance, how it signs in. Kept while its row is checked again, so a paid key stays known as one.
    kinds: BTreeMap<String, AccountKind>,
    /// Per instance, the account id its last check read. Not saved.
    checked_ids: BTreeMap<String, String>,
    /// Bumped by every change, so a writer knows what it saved.
    revision: u64,
}

impl CooldownBook {
    pub fn from_file(file: HealthFile, now_ms: i64) -> Self {
        let mut book = Self {
            generations: file.generations,
            accounts: file.accounts,
            kinds: file.kinds,
            ..Self::default()
        };
        for row in file.cooldowns {
            if row.entry.reset_at_ms > now_ms
                && row.key.credential_generation == book.generation(&row.key.instance_id)
            {
                book.entries.insert(row.key, row.entry);
            }
        }
        book
    }

    pub fn to_file(&self) -> HealthFile {
        HealthFile {
            generations: self.generations.clone(),
            kinds: self.kinds.clone(),
            accounts: self
                .accounts
                .iter()
                .filter(|(id, _)| self.entries.keys().any(|key| key.instance_id == **id))
                .map(|(id, key)| (id.clone(), key.clone()))
                .collect(),
            cooldowns: self
                .entries
                .iter()
                .map(|(key, entry)| Row {
                    key: key.clone(),
                    entry: entry.clone(),
                })
                .collect(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn kind(&self, instance_id: &str) -> Option<AccountKind> {
        self.kinds.get(instance_id).copied()
    }

    /// What is known about how the instance signs in; None forgets it.
    pub fn set_kind(&mut self, instance_id: &str, kind: Option<AccountKind>) {
        let before = match kind {
            Some(kind) => self.kinds.insert(instance_id.to_owned(), kind),
            None => self.kinds.remove(instance_id),
        };
        self.revision += u64::from(before != kind);
    }

    /// The generation of the instance's sign-in, 0 until it first changed.
    pub fn generation(&self, instance_id: &str) -> u64 {
        self.generations.get(instance_id).copied().unwrap_or(0)
    }

    /// The instance's sign-in may have changed: nothing recorded for the old one counts any more.
    pub fn bump_generation(&mut self, instance_id: &str) {
        *self.generations.entry(instance_id.to_owned()).or_default() += 1;
        self.entries.retain(|key, _| key.instance_id != instance_id);
        self.accounts.remove(instance_id);
        self.checked_ids.remove(instance_id);
        self.revision += 1;
    }

    /// The account id the last check of the instance read, for a provider whose accounts are known only by it.
    pub(super) fn checked_id(&self, instance_id: &str) -> Option<&str> {
        self.checked_ids.get(instance_id).map(String::as_str)
    }

    /// A new check read the instance. The id it read, if any, comes next ([Self::note_reading]).
    pub(super) fn forget_checked_id(&mut self, instance_id: &str) {
        self.checked_ids.remove(instance_id);
    }

    /// A check found the instance signed in to account_key. When its cooldowns belong to another account
    /// (someone signed in elsewhere while GOAT was closed), they end.
    pub fn note_account(&mut self, instance_id: &str, account_key: &str) {
        match self.accounts.get(instance_id) {
            Some(known) if known == account_key => return,
            Some(_) => self.bump_generation(instance_id),
            None => {}
        }
        self.accounts
            .insert(instance_id.to_owned(), account_key.to_owned());
        // Only an instance with cooldowns has its key in the file.
        let kept = self
            .entries
            .keys()
            .any(|key| key.instance_id == instance_id);
        self.revision += u64::from(kept);
    }

    /// Records verdict for the instance's current sign-in. A reset the provider stated replaces an
    /// estimate and is never replaced by one; of two stated resets, or two estimates, the later one stands,
    /// so a short wait never shortens a long limit. Returns whether the account's health changed.
    pub fn record(
        &mut self,
        driver: &str,
        instance_id: &str,
        verdict: Verdict,
        now_ms: i64,
    ) -> bool {
        let key = CooldownKey {
            driver: driver.to_owned(),
            instance_id: instance_id.to_owned(),
            bucket: verdict.bucket,
            credential_generation: self.generation(instance_id),
        };
        let next = CooldownEntry {
            reset_at_ms: verdict.reset_at_ms,
            recorded_at_ms: now_ms,
            reason: verdict.reason,
            official_reset: verdict.official_reset,
            terminal: verdict.terminal,
            appeal_url: verdict.appeal_url,
        };
        self.entries.retain(|_, entry| entry.reset_at_ms > now_ms);
        if let Some(held) = self.entries.get_mut(&key) {
            let keep = if held.terminal != next.terminal {
                held.terminal
            } else if held.official_reset != next.official_reset {
                held.official_reset
            } else {
                held.reset_at_ms >= next.reset_at_ms
            };
            if keep {
                // Refused again: a turn that started before this no longer proves anything.
                held.recorded_at_ms = held.recorded_at_ms.max(now_ms);
                self.revision += 1;
                return false;
            }
        }
        self.entries.insert(key, next);
        self.revision += 1;
        true
    }

    /// A turn on model that started at started_ms completed: the sign-in works and no estimate for that model
    /// still holds. A reset the provider stated and a revoked sign-in end only when the turn started after it,
    /// since a turn that started before can end after it.
    pub fn worked(&mut self, instance_id: &str, model: Option<&str>, started_ms: i64) -> bool {
        self.drop_where(instance_id, |bucket, entry| {
            bucket_covers(bucket, model)
                && (!(entry.official_reset || entry.terminal) || started_ms > entry.recorded_at_ms)
        })
    }

    /// The account signed in again after a check had found it signed out.
    pub fn signed_in_again(&mut self, instance_id: &str) -> bool {
        self.drop_where(instance_id, |_, entry| entry.terminal)
    }

    /// A reading taken after a used-up quota was recorded shows usage left (an earned reset was redeemed, say):
    /// the quota is over. One that names its window ends only when the reading holds that window. A pause
    /// between requests goes on, since percentages say nothing about it.
    pub fn note_reading(
        &mut self,
        driver: &str,
        usage: &ProviderUsageSnapshot,
        now_ms: i64,
    ) -> bool {
        // Of these providers only a check's reading comes here, never a session's.
        if usage_account::needs_account_id(driver)
            && let Some(id) = named(usage.account_id.as_deref())
        {
            let instance_id = usage.provider_instance_id.to_string();
            self.checked_ids.insert(instance_id, id);
        }
        // Others go on past 100% or report no hard windows, so their readings end nothing.
        if !matches!(driver, CODEX | CLAUDE) || usage.status.is_some() || usage.windows.is_empty() {
            return false;
        }
        let Some(read_at) = goat2_engine_api::parse_rfc3339_ms(&usage.checked_at) else {
            return false;
        };
        let none_spent = shows_no_spent_window(driver, usage, now_ms);
        self.drop_where(usage.provider_instance_id.as_str(), |bucket, entry| {
            !entry.terminal
                && entry.reason == AccountClosedReason::QuotaExhausted
                && read_at >= entry.recorded_at_ms
                && if bucket == ACCOUNT_BUCKET {
                    none_spent
                } else {
                    usage
                        .windows
                        .iter()
                        .any(|w| w.id == bucket && !w.exhausted.unwrap_or(w.used_percent >= 100.0))
                }
        })
    }

    fn drop_where(
        &mut self,
        instance_id: &str,
        drop: impl Fn(&str, &CooldownEntry) -> bool,
    ) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|key, entry| key.instance_id != instance_id || !drop(&key.bucket, entry));
        let changed = self.entries.len() != before;
        self.revision += u64::from(changed);
        changed
    }

    fn live<'a>(
        &'a self,
        instance_id: &'a str,
        now_ms: i64,
    ) -> impl Iterator<Item = (&'a str, &'a CooldownEntry)> + 'a {
        let generation = self.generation(instance_id);
        self.entries
            .iter()
            .filter(move |(key, entry)| {
                key.instance_id == instance_id
                    && key.credential_generation == generation
                    && entry.reset_at_ms > now_ms
            })
            .map(|(key, entry)| (key.bucket.as_str(), entry))
    }
}

/// What else the host knows about an account.
#[derive(Debug, Clone, Copy)]
pub struct AccountFacts<'a> {
    pub driver: &'a str,
    pub instance_id: &'a str,
    pub paused: bool,
    pub signed_out: bool,
    pub usage: Option<&'a ProviderUsageSnapshot>,
    pub allow_extra_credits: bool,
    pub duplicate_of: Option<&'a str>,
    /// The model a session wants; None judges the account as a whole.
    pub model: Option<&'a str>,
    pub now_ms: i64,
}

/// The used-up limits of a usage reading: when the last of them resets (None = not known).
struct Spent {
    bucket: String,
    reset_at_ms: Option<i64>,
}

fn spent_windows(facts: &AccountFacts<'_>) -> Option<Spent> {
    let usage = facts.usage?;
    if usage.status == Some(ProviderUsageStatus::Unavailable) {
        return None;
    }
    // Codex and Claude stop at 100% of these windows. Others can go on past it, so
    // only their own verdict counts.
    let hard = matches!(facts.driver, CODEX | CLAUDE);
    let mut spent: Option<Spent> = None;
    for window in &usage.windows {
        let full = window.exhausted.unwrap_or(
            hard && window.used_percent >= 100.0
                && matches!(
                    window.kind,
                    UsageWindowKind::Session | UsageWindowKind::Weekly
                )
                || (facts.driver == CODEX && window.used_percent >= 100.0),
        );
        let scoped = window.model_ids.is_some() || is_model_scoped(&window.id);
        if !full || scoped {
            continue;
        }
        let reset = window
            .resets_at
            .as_deref()
            .and_then(goat2_engine_api::parse_rfc3339_ms);
        // The reading is older than the reset: the window is fresh again.
        if reset.is_some_and(|at| at <= facts.now_ms) {
            continue;
        }
        spent = Some(match spent {
            None => Spent {
                bucket: window.id.clone(),
                reset_at_ms: reset,
            },
            Some(held) => match (held.reset_at_ms, reset) {
                (Some(a), Some(b)) if b > a => Spent {
                    bucket: window.id.clone(),
                    reset_at_ms: Some(b),
                },
                (Some(_), Some(_)) => held,
                _ => Spent {
                    bucket: held.bucket,
                    reset_at_ms: None,
                },
            },
        });
    }
    spent
}

/// Whether usage shows a readable account with no used-up window.
fn shows_no_spent_window(driver: &str, usage: &ProviderUsageSnapshot, now_ms: i64) -> bool {
    usage.status.is_none()
        && !usage.windows.is_empty()
        && spent_windows(&AccountFacts {
            driver,
            instance_id: usage.provider_instance_id.as_str(),
            paused: false,
            signed_out: false,
            usage: Some(usage),
            allow_extra_credits: false,
            duplicate_of: None,
            model: None,
            now_ms,
        })
        .is_none()
}

fn sentence(reason: &AccountClosedReason) -> &'static str {
    use AccountClosedReason as R;
    match reason {
        R::RateLimited => "The provider is limiting requests on this account.",
        R::QuotaExhausted => "This account's usage limit is used up.",
        R::CreditsProtected => {
            "The plan limit is used up. Paid credits remain and are not spent unless you allow it."
        }
        R::Paused => "You paused this account.",
        R::SignedOut => "This account is signed out.",
        R::NeedsReauth => "The provider no longer accepts this sign-in. Sign in again.",
        R::AccountDeactivated => "The provider closed this account or its subscription.",
        R::OrgDisabled => "The provider disabled this account's organization.",
        R::BillingRefused => "The provider refused the request for billing reasons.",
        R::DuplicateLogin => "Another entry is signed in to the same account.",
        R::Unknown(_) => "This account cannot take work.",
    }
}

/// The health of one account.
pub fn evaluate(book: &CooldownBook, facts: &AccountFacts<'_>) -> ProviderAccountHealth {
    let generation = book.generation(facts.instance_id);
    let mut health = ProviderAccountHealth {
        status: AccountHealthStatus::Open,
        closed_reason: None,
        cooldown_until: None,
        cooldown_bucket: None,
        credential_generation: (generation > 0).then_some(generation),
        duplicate_of_instance_id: facts.duplicate_of.map(Into::into),
        appeal_url: None,
        diagnostic_reason: None,
    };
    let close = |health: &mut ProviderAccountHealth, status, reason: AccountClosedReason| {
        health.status = status;
        health.diagnostic_reason = Some(sentence(&reason).to_owned());
        health.closed_reason = Some(reason);
    };
    if facts.signed_out {
        close(
            &mut health,
            AccountHealthStatus::Closed,
            AccountClosedReason::SignedOut,
        );
        return health;
    }
    // Every live limit that stops this model, and the last to end among those of the whole account.
    let blocking = book
        .live(facts.instance_id, facts.now_ms)
        .filter(|(bucket, _)| bucket_covers(bucket, facts.model))
        .max_by_key(|(_, entry)| (entry.terminal, entry.reset_at_ms));
    if let Some((_, entry)) = blocking.filter(|(_, entry)| entry.terminal) {
        close(
            &mut health,
            AccountHealthStatus::Closed,
            entry.reason.clone(),
        );
        health.appeal_url.clone_from(&entry.appeal_url);
        return health;
    }
    if facts.paused {
        close(
            &mut health,
            AccountHealthStatus::Closed,
            AccountClosedReason::Paused,
        );
        return health;
    }
    let at = goat2_engine_api::rfc3339_ms;
    let spent = spent_windows(facts);
    let credits = facts
        .usage
        .and_then(|usage| usage.credits.as_ref())
        .is_some_and(|credits| credits.spendable());
    if let Some(spent) = &spent
        && credits
        && !facts.allow_extra_credits
    {
        close(
            &mut health,
            AccountHealthStatus::Closed,
            AccountClosedReason::CreditsProtected,
        );
        health.cooldown_until = spent.reset_at_ms.map(at);
        health.cooldown_bucket = Some(spent.bucket.clone());
        return health;
    }
    if let Some((bucket, entry)) = blocking {
        close(
            &mut health,
            AccountHealthStatus::Cooldown,
            entry.reason.clone(),
        );
        health.cooldown_until = Some(at(entry.reset_at_ms));
        health.cooldown_bucket = Some(bucket.to_owned());
        return health;
    }
    if let Some(spent) = spent {
        if credits {
            health.status = AccountHealthStatus::CreditsActive;
            health.diagnostic_reason = Some(
                "The plan limit is used up. This account is spending paid credits.".to_owned(),
            );
        } else {
            let status = if spent.reset_at_ms.is_some() {
                AccountHealthStatus::Cooldown
            } else {
                AccountHealthStatus::Closed
            };
            close(&mut health, status, AccountClosedReason::QuotaExhausted);
        }
        health.cooldown_until = spent.reset_at_ms.map(at);
        health.cooldown_bucket = Some(spent.bucket);
        return health;
    }
    // Open, with a limit on one model family worth showing.
    if let Some((bucket, entry)) = book
        .live(facts.instance_id, facts.now_ms)
        .filter(|(bucket, _)| is_model_scoped(bucket))
        .max_by_key(|(_, entry)| entry.reset_at_ms)
    {
        health.cooldown_until = Some(at(entry.reset_at_ms));
        health.cooldown_bucket = Some(bucket.to_owned());
    }
    health
}

/// Whether the providers list has anything to say beyond "open": a plain open account costs no bytes.
pub fn worth_showing(health: &ProviderAccountHealth) -> bool {
    health.status != AccountHealthStatus::Open
        || health.cooldown_bucket.is_some()
        || health.duplicate_of_instance_id.is_some()
}

pub fn takes_work(health: &ProviderAccountHealth) -> bool {
    matches!(
        health.status,
        AccountHealthStatus::Open | AccountHealthStatus::CreditsActive
    )
}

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

fn named(id: Option<&str>) -> Option<String> {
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

/// Whether the account signs in with an API key, which bills per use.
pub fn is_api_key(auth: &ServerProviderAuth) -> bool {
    use goat2_contracts::ProviderAuthSource as S;
    matches!(auth.source, Some(S::ByokApiKey))
        || auth.auth_type.as_deref().is_some_and(|kind| {
            let plain: String = kind
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase();
            plain == "apikey"
        })
}

/// Remembers which accounts one search already visited, so a chain of fallbacks tries each at most once.
#[derive(Debug, Default)]
pub struct WalkCuts {
    visited: HashMap<String, BTreeSet<String>>,
    order: VecDeque<String>,
}

impl WalkCuts {
    /// Searches kept at once; the oldest is forgotten first.
    const MAX: usize = 256;

    /// Marks instance_id visited by the search cut_id. False when it was already.
    pub fn visit(&mut self, cut_id: &str, instance_id: &str) -> bool {
        if !self.visited.contains_key(cut_id) {
            while self.order.len() >= Self::MAX {
                if let Some(oldest) = self.order.pop_front() {
                    self.visited.remove(&oldest);
                }
            }
            self.order.push_back(cut_id.to_owned());
        }
        self.visited
            .entry(cut_id.to_owned())
            .or_default()
            .insert(instance_id.to_owned())
    }

    /// The search ended.
    pub fn end(&mut self, cut_id: &str) {
        self.visited.remove(cut_id);
        self.order.retain(|id| id != cut_id);
    }
}

/// One account a session could use.
#[derive(Debug, Clone)]
pub struct AccountCandidate {
    pub instance_id: String,
    pub health: ProviderAccountHealth,
    pub api_key: bool,
    /// It may bill per use, and only its next check can tell: nothing starts on it while the person has a
    /// subscription.
    pub being_checked: bool,
    /// The account has the model the session wants.
    pub offers_model: bool,
}

/// Which account a session that named none gets, and why the others were passed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSelectionDecision {
    pub chosen_instance_id: Option<String>,
    pub skipped: Vec<(String, AccountClosedReason)>,
    /// Passed over only until their next check ends.
    pub being_checked: Vec<String>,
    pub diagnostic: Option<String>,
}

/// Whether an account is closed because it was used up to a limit, and not because its sign-in or a person closed it.
pub fn is_limit(reason: &AccountClosedReason) -> bool {
    matches!(
        reason,
        AccountClosedReason::RateLimited
            | AccountClosedReason::QuotaExhausted
            | AccountClosedReason::CreditsProtected
    )
}

/// Picks the default account when it takes work, else the first open one in order, then in saved order.
/// The default may be an API key account, since a person chose it; the others may not while
/// exclude_api_keys is on. An account that lacks the wanted model, or shares its sign-in with one already
/// passed over, is passed over too. Unless switching is on, the search ends at the first account that its limits
/// close or that is being checked: work leaves such an account only when the person lets it.
pub fn choose(
    default_id: &str,
    order: &[String],
    candidates: &[AccountCandidate],
    exclude_api_keys: bool,
    switching: bool,
    mut visit: impl FnMut(&str) -> bool,
) -> AccountSelectionDecision {
    let ids = std::iter::once(default_id)
        .chain(order.iter().map(String::as_str))
        .chain(candidates.iter().map(|c| c.instance_id.as_str()));
    let mut seen = BTreeSet::new();
    let mut skipped: Vec<(String, AccountClosedReason)> = Vec::new();
    let mut being_checked = Vec::new();
    let mut api_keys = 0;
    let mut revisited = 0;
    let mut without_model = 0;
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let Some(candidate) = candidates.iter().find(|c| c.instance_id == id) else {
            continue;
        };
        if exclude_api_keys && candidate.api_key && id != default_id {
            api_keys += 1;
            continue;
        }
        if !visit(id) {
            revisited += 1;
            continue;
        }
        if !takes_work(&candidate.health) {
            let reason = candidate.health.closed_reason.clone();
            let reason = reason.unwrap_or(AccountClosedReason::RateLimited);
            let stays = !switching && candidate.offers_model && is_limit(&reason);
            skipped.push((id.to_owned(), reason));
            if stays {
                break;
            }
            continue;
        }
        if !candidate.offers_model {
            without_model += 1;
            continue;
        }
        if candidate.being_checked {
            being_checked.push(id.to_owned());
            if !switching {
                break;
            }
            continue;
        }
        let twin = |a: &AccountCandidate, b: &str| {
            a.health
                .duplicate_of_instance_id
                .as_ref()
                .is_some_and(|d| d.as_str() == b)
        };
        if skipped.iter().any(|(gone, _)| {
            twin(candidate, gone)
                || candidates
                    .iter()
                    .any(|c| c.instance_id == *gone && twin(c, id))
        }) {
            skipped.push((id.to_owned(), AccountClosedReason::DuplicateLogin));
            continue;
        }
        let diagnostic = (!skipped.is_empty()).then(|| {
            format!(
                "Using {id}: {} other account(s) cannot take work now.",
                skipped.len()
            )
        });
        return AccountSelectionDecision {
            chosen_instance_id: Some(id.to_owned()),
            skipped,
            being_checked,
            diagnostic,
        };
    }
    let mut diagnostic = format!("No account can take work now: {} closed", skipped.len());
    if api_keys > 0 {
        diagnostic.push_str(&format!(
            ", {api_keys} API key account(s) not used automatically"
        ));
    }
    if without_model > 0 {
        diagnostic.push_str(&format!(", {without_model} without the model"));
    }
    if revisited > 0 {
        diagnostic.push_str(&format!(", {revisited} already tried"));
    }
    diagnostic.push('.');
    AccountSelectionDecision {
        chosen_instance_id: None,
        skipped,
        being_checked,
        diagnostic: Some(diagnostic),
    }
}

#[cfg(test)]
#[path = "account_health_tests.rs"]
mod tests;

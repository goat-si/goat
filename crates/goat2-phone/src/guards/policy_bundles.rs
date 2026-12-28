//! Built-in protected mobile app identifiers, immutable security-floor bundles,
//! owner custom protected-app overrides, and idempotent v1 -> v2 migration.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Current schema version for [`ProtectedAppsConfig`].
pub const PROTECTED_APPS_SCHEMA_VERSION: u32 = 2;

/// Maximum custom added or excluded entries accepted in [`ProtectedAppsConfig`].
pub const MAX_CUSTOM_PROTECTED_APP_ENTRIES: usize = 512;

/// Maximum UTF-8 byte length for a normalized mobile bundle or package identifier.
pub const MAX_BUNDLE_ID_LEN: usize = 256;

fn default_protected_apps_schema_version() -> u32 {
    PROTECTED_APPS_SCHEMA_VERSION
}

/// Default Tier-A sensitive mobile bundle denylist (password managers, Apple Passwords,
/// Passbook/Wallet, the App Store purchase and Apple Pay sheets, Keychain, AuthKit/LocalAuthentication prompts, authenticators, and
/// Korean & Chinese banking, payments, identity, exchanges and mobile wallets).
/// General system settings (`com.apple.Preferences`) and messaging apps stay allowed.
pub const DEFAULT_SENSITIVE_PHONE_BUNDLES: &[&str] = &[
    // Korean banking, payments and PASS. Android and iOS often use different IDs.
    "viva.republica.toss",
    "com.viva.republica.toss",
    "com.vivarepublica.cash",
    "com.kakaobank.channel",
    "com.kakaopay.app",
    "com.kakaopay.payapp.store",
    "com.naverfin.payapp",
    "com.kbstar.kbbank",
    "com.shinhan.sbanking",
    "com.shinhan.sbank",
    "com.wooribank.smart.npib",
    "com.hanabank.oqf",
    "com.kebhana.hanapush",
    "com.nonghyup.nhallonebank",
    "com.nonghyup.newsmartbanking",
    "nh.smart.banking",
    "com.kbankwith.smartbank",
    "com.sktelecom.tauth",
    "com.kt.ktauth",
    "com.lguplus.smartotp",
    "com.lguplus.auth.ios",
    // Chinese payments, banking, digital currency and brokerage suites (Android & iOS).
    "com.eg.android.alipaygphone",
    "com.alipay.iphoneclient",
    "hk.alipay.wallet",
    "com.alipay.hk",
    "com.unionpay",
    "com.unionpay.chsp",
    "com.webank.wemoney",
    "com.tencent.webank",
    "com.tencent.wmpay",
    "com.tenpay.android",
    "com.tencent.lct",
    "com.tencent.qqpay",
    "com.icbc",
    "com.icbc.iphoneclient",
    "com.icbc.elife",
    "com.chinamworld.main",
    "com.ccb.ccbmobilebank",
    "com.android.bankabc",
    "com.bankabc.iphoneclient",
    "com.chinamworld.bocmbci",
    "com.boc.bocmbci",
    "com.bankcomm.bankcomm",
    "com.bankcomm.bocom",
    "com.bankcomm.maidanba",
    "com.yitong.mbank.psbc",
    "com.psbc.mbank",
    "cmb.pb",
    "com.cmbchina.mpb",
    "com.cmbchina.ccd.pluto.cmbactivity",
    "com.pingan.paces.ccms",
    "com.pingan.pocketbank",
    "com.ecitic.bank.mobile",
    "com.citicbank.mobilebank",
    "cn.com.spdb.mobilebank.per",
    "com.spdb.mobilebank",
    "com.cib.cibmb",
    "com.cib.mbank",
    "com.cebbank.mobile.cemb",
    "com.cebbank.mbank",
    "cn.com.cmbc.newmbank",
    "com.cmbc.mbank",
    "com.cgbchina.xpt",
    "com.cgbchina.mobilebank",
    "com.hxb.mobile.client",
    "com.jd.jrapp",
    "com.jd.jinrong",
    "cn.gov.pbc.dcep",
    "com.mybank.android.phone",
    "com.mybank.iphone",
    "com.eastmoney.android.berlin",
    "com.hexin.plat.android",
    // Exchanges and crypto wallets.
    "com.dunamu.exchange",
    "com.dunamu.exchange.global",
    "com.dunamu.upbit",
    "com.btckorea.bithumb",
    "coinone.co.kr.official",
    "kr.co.coinone.officialapp",
    "com.korbit.exchange",
    "io.metamask",
    "io.metamask.metamask",
    "io.metamask.flask",
    "app.phantom",
    "com.coinbase.android",
    "com.vilcsak.bitcoin2",
    "org.toshi",
    "org.toshi.distribution",
    "com.binance.dev",
    "com.czzhao.binance",
    "us.binance.fiat",
    // Password managers, authenticators, OS keychains and payment prompts.
    "com.1password.1password",
    "com.8bit.bitwarden",
    "com.agilebits.onepassword-ios",
    "com.agilebits.onepassword7",
    "com.android.keychain",
    "com.apple.authkitui",
    "com.apple.coreauthui",
    "com.apple.ios.storekituiservice",
    "com.apple.keychainaccess",
    "com.apple.localauthentication",
    "com.apple.localauthenticationui",
    "com.apple.passbook",
    "com.apple.passbookuiservice",
    "com.apple.passwords",
    "com.apple.securityagent",
    "com.apple.wallet",
    "com.authy",
    "com.authy.authy",
    "com.azure.authenticator",
    "com.bitwarden.authenticator",
    "com.bitwarden.desktop",
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.duosecurity.duomobile",
    "com.google.android.apps.authenticator2",
    "com.google.android.apps.walletnfcrel",
    "com.google.authenticator",
    "com.keepersecurity.keeper",
    "com.keepassdroid",
    "com.lastpass.authenticator",
    "com.lastpass.ilastpass",
    "com.lastpass.lpandroid",
    "com.microsoft.authenticator",
    "com.microsoft.azureauthenticator",
    "com.nordsec.nordpass",
    "com.okta.android.auth",
    "com.okta.okta-verify",
    "com.onepassword.android",
    "com.samsung.android.spay",
    "com.x8bit.bitwarden",
    "in.sinew.walletx",
    "me.proton.pass",
    "org.keepassxc.keepassxc",
    "proton.android.pass",
];

/// Immutable Tier-0 security bundles (OS authentication prompts, keychains, password managers,
/// authenticators, OS payment wallets, and OS purchase and payment sheets) that owner exclusions
/// can NEVER remove.
pub const IMMUTABLE_PROTECTED_PHONE_BUNDLES: &[&str] = &[
    "com.1password.1password",
    "com.8bit.bitwarden",
    "com.agilebits.onepassword-ios",
    "com.agilebits.onepassword7",
    "com.android.keychain",
    "com.apple.authkitui",
    "com.apple.coreauthui",
    "com.apple.ios.storekituiservice",
    "com.apple.keychainaccess",
    "com.apple.localauthentication",
    "com.apple.localauthenticationui",
    "com.apple.passbook",
    "com.apple.passbookuiservice",
    "com.apple.passwords",
    "com.apple.securityagent",
    "com.apple.wallet",
    "com.authy",
    "com.authy.authy",
    "com.azure.authenticator",
    "com.bitwarden.authenticator",
    "com.bitwarden.desktop",
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.duosecurity.duomobile",
    "com.google.android.apps.authenticator2",
    "com.google.android.apps.walletnfcrel",
    "com.google.authenticator",
    "com.keepersecurity.keeper",
    "com.keepassdroid",
    "com.lastpass.authenticator",
    "com.lastpass.ilastpass",
    "com.lastpass.lpandroid",
    "com.microsoft.authenticator",
    "com.microsoft.azureauthenticator",
    "com.nordsec.nordpass",
    "com.okta.android.auth",
    "com.okta.okta-verify",
    "com.onepassword.android",
    "com.samsung.android.spay",
    "com.x8bit.bitwarden",
    "in.sinew.walletx",
    "me.proton.pass",
    "org.keepassxc.keepassxc",
    "proton.android.pass",
];

/// Prefix patterns matched case-insensitively by [`super::DenylistPolicyGuard::default_sensitive`].
/// Prefixes are part of the immutable Tier-0 password-manager floor.
pub const DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "me.proton.pass.",
];

/// Normalizes and validates a mobile bundle or package identifier.
///
/// Rejects empty strings, wildcards (`*`, `?`), whitespace, control characters, path separators,
/// and strings longer than [`MAX_BUNDLE_ID_LEN`].
pub fn normalize_bundle_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_BUNDLE_ID_LEN {
        return None;
    }
    if !trimmed.contains('.') {
        return None;
    }
    let valid_chars = trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if !valid_chars || trimmed.starts_with('.') || trimmed.ends_with('.') || trimmed.contains("..")
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

/// Refusal reason for an app named by anything but its bundle or package identifier.
pub(crate) const BUNDLE_ID_REQUIRED: &str = "expected a bundle or package identifier such as com.example.app; display names are not accepted";

/// True when `raw` is a well-formed identifier exactly as written. Anything else (a display
/// name, a component path, padding) matches no denylist entry, so it must never be forwarded to
/// a sidecar that might resolve it to a protected app.
pub(crate) fn is_exact_bundle_id(raw: &str) -> bool {
    raw.trim().len() == raw.len() && normalize_bundle_id(raw).is_some()
}

/// Returns `true` when `bundle_id` belongs to the immutable Tier-0 security floor
/// (OS auth prompts, keychains, password managers, authenticators, and OS payment wallets)
/// that owner exclusions can never disable.
pub fn is_immutable_protected(bundle_id: &str) -> bool {
    let norm = bundle_id.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return false;
    }
    IMMUTABLE_PROTECTED_PHONE_BUNDLES.contains(&norm.as_str())
        || DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES
            .iter()
            .any(|prefix| norm.starts_with(prefix))
}

/// Owner-managed custom protected-app additions and exclusions layered over
/// [`DEFAULT_SENSITIVE_PHONE_BUNDLES`].
///
/// Security precedence (fail-closed):
/// 1. Immutable Tier-0 bundles/prefixes ([`is_immutable_protected`]) are ALWAYS denied.
/// 2. Owner `added` bundles are ALWAYS denied (even if also present in `excluded`).
/// 3. Built-in default sensitive bundles are denied unless explicitly listed in `excluded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectedAppsConfig {
    #[serde(default = "default_protected_apps_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub added: BTreeSet<String>,
    #[serde(default)]
    pub excluded: BTreeSet<String>,
    #[serde(default)]
    pub migrated_v1: bool,
}

impl Default for ProtectedAppsConfig {
    fn default() -> Self {
        Self {
            schema_version: PROTECTED_APPS_SCHEMA_VERSION,
            added: BTreeSet::new(),
            excluded: BTreeSet::new(),
            migrated_v1: false,
        }
    }
}

impl ProtectedAppsConfig {
    /// Returns a normalized, bounded copy enforcing fail-closed precedence:
    /// invalid entries are dropped, immutable bundles are stripped from `excluded`,
    /// and entries present in both `added` and `excluded` stay in `added` only.
    pub fn normalized(&self) -> Self {
        let added: BTreeSet<String> = self
            .added
            .iter()
            .filter_map(|raw| normalize_bundle_id(raw))
            .take(MAX_CUSTOM_PROTECTED_APP_ENTRIES)
            .collect();
        let excluded: BTreeSet<String> = self
            .excluded
            .iter()
            .filter_map(|raw| normalize_bundle_id(raw))
            .filter(|id| !is_immutable_protected(id) && !added.contains(id))
            .take(MAX_CUSTOM_PROTECTED_APP_ENTRIES)
            .collect();
        Self {
            schema_version: self.schema_version.max(1),
            added,
            excluded,
            migrated_v1: self.migrated_v1,
        }
    }

    /// Adds a custom protected app identifier (normalized). Returns `false` if invalid or over cap.
    pub fn add_protected(&mut self, bundle_id: &str) -> bool {
        let Some(norm) = normalize_bundle_id(bundle_id) else {
            return false;
        };
        if !self.added.contains(&norm) && self.added.len() >= MAX_CUSTOM_PROTECTED_APP_ENTRIES {
            return false;
        }
        self.excluded.remove(&norm);
        self.added.insert(norm);
        true
    }

    /// Excludes a non-immutable built-in protected app identifier. Returns `false` if invalid,
    /// immutable, already explicitly added, or over cap.
    pub fn exclude_default(&mut self, bundle_id: &str) -> bool {
        let Some(norm) = normalize_bundle_id(bundle_id) else {
            return false;
        };
        if is_immutable_protected(&norm) || self.added.contains(&norm) {
            return false;
        }
        if !self.excluded.contains(&norm) && self.excluded.len() >= MAX_CUSTOM_PROTECTED_APP_ENTRIES
        {
            return false;
        }
        self.excluded.insert(norm);
        true
    }
}

/// Legacy v1 protected-apps payload (flat list of blocked bundle/package IDs).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyProtectedAppsV1 {
    #[serde(
        default,
        alias = "blocked_bundles",
        alias = "protectedBundles",
        alias = "protected_bundles"
    )]
    pub blocked_bundles: Vec<String>,
}

/// Outcome of [`migrate_protected_apps_once`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedAppsMigrationResult {
    pub config: ProtectedAppsConfig,
    pub migrated: bool,
    pub imported_added_count: usize,
    pub skipped_invalid_count: usize,
}

/// Runs a clean one-time migration from legacy v1 blocked-bundle lists into [`ProtectedAppsConfig`].
///
/// - If `current` is already marked `migrated_v1` at `schema_version >= PROTECTED_APPS_SCHEMA_VERSION`,
///   this is an idempotent no-op (`migrated == false`) and never resurrects removed/excluded apps.
/// - Otherwise, valid non-default legacy entries are imported once into `added`, invalid entries
///   are dropped and counted, fail-closed precedence is enforced, and `migrated_v1` is set to `true`.
pub fn migrate_protected_apps_once(
    current: Option<ProtectedAppsConfig>,
    legacy: Option<&LegacyProtectedAppsV1>,
) -> ProtectedAppsMigrationResult {
    if let Some(existing) = current.as_ref()
        && existing.migrated_v1
        && existing.schema_version >= PROTECTED_APPS_SCHEMA_VERSION
    {
        return ProtectedAppsMigrationResult {
            config: existing.normalized(),
            migrated: false,
            imported_added_count: 0,
            skipped_invalid_count: 0,
        };
    }

    let mut config = current.unwrap_or_default().normalized();
    let mut imported_added_count = 0usize;
    let mut skipped_invalid_count = 0usize;

    let Some(v1) = legacy else {
        config.schema_version = PROTECTED_APPS_SCHEMA_VERSION;
        return ProtectedAppsMigrationResult {
            config: config.normalized(),
            migrated: false,
            imported_added_count: 0,
            skipped_invalid_count: 0,
        };
    };

    for raw in &v1.blocked_bundles {
        let Some(norm) = normalize_bundle_id(raw) else {
            skipped_invalid_count += 1;
            continue;
        };
        let covered_by_defaults = DEFAULT_SENSITIVE_PHONE_BUNDLES.contains(&norm.as_str())
            || is_immutable_protected(&norm);
        if covered_by_defaults {
            // Keep covered by defaults; also strip any conflicting exclusion so migration
            // never weakens previously blocked apps.
            config.excluded.remove(&norm);
            continue;
        }
        if config.added.contains(&norm) {
            continue;
        }
        if config.added.len() >= MAX_CUSTOM_PROTECTED_APP_ENTRIES {
            skipped_invalid_count += 1;
            continue;
        }
        config.excluded.remove(&norm);
        config.added.insert(norm);
        imported_added_count += 1;
    }

    config.schema_version = PROTECTED_APPS_SCHEMA_VERSION;
    config.migrated_v1 = true;
    ProtectedAppsMigrationResult {
        config: config.normalized(),
        migrated: true,
        imported_added_count,
        skipped_invalid_count,
    }
}

#[cfg(test)]
#[path = "policy_bundles_tests.rs"]
mod tests;

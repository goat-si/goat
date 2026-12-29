//! Protected apps, owner overrides and idempotent v1 to v2 migration.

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

/// Tier-A credentials, authentication, finance, payment and identity apps and sheets. General
/// settings (`com.apple.Preferences`) and messaging apps stay allowed.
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

/// Owner exclusions cannot remove Tier-0 authentication, keychain, password manager, authenticator,
/// OS wallet or purchase and payment sheet protections.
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

/// Immutable Tier-0 password-manager prefixes match case-insensitively.
pub const DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "me.proton.pass.",
];

/// Reject empty or oversized IDs ([`MAX_BUNDLE_ID_LEN`]), wildcards, whitespace, controls and path
/// separators.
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

/// Forward only exact IDs. A display name, component path or padded ID can evade the denylist yet
/// resolve to a protected app in the sidecar.
pub(crate) fn is_exact_bundle_id(raw: &str) -> bool {
    raw.trim().len() == raw.len() && normalize_bundle_id(raw).is_some()
}

/// Whether Tier-0 protects this bundle even under owner exclusions.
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

/// [`is_immutable_protected`] and owner additions always win. Exclusions apply only to other
/// [`DEFAULT_SENSITIVE_PHONE_BUNDLES`].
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
    /// Normalize and bound entries. Discard invalid IDs and remove immutable or explicitly added
    /// IDs from exclusions.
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

    /// Exclude a built-in app unless invalid, immutable, explicitly added or over cap. Return false
    /// on rejection.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedAppsMigrationResult {
    pub config: ProtectedAppsConfig,
    pub migrated: bool,
    pub imported_added_count: usize,
    pub skipped_invalid_count: usize,
}

/// Import valid non-default v1 blocks once, count invalid IDs and enforce precedence. On a current
/// or newer schema with `migrated_v1`, return `migrated == false` without restoring removed apps.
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
            // Remove conflicting exclusions to preserve legacy blocks already in defaults.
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

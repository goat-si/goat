//! Privacy, policy, and taint guards.

use super::*;

// ---------------------------------------------------------------------------
// Privacy Curtain Gate
// ---------------------------------------------------------------------------

/// Shared Privacy Curtain Gate blocking outbound frames and mutations globally or per device.
///
/// Every transition (global, observation or hold; raise or clear) runs under one transition
/// lock and bumps `security_epoch` inside it, and [`PrivacyCurtainGate::snapshot`] reads state
/// and epoch under the same lock. Two snapshots with the same epoch therefore prove that no
/// transition happened in between, even one that raised and cleared again (ABA).
#[derive(Debug, Default)]
pub struct PrivacyCurtainGate {
    global: AtomicBool,
    observation_devices: Mutex<BTreeSet<String>>,
    manual_holds: Mutex<BTreeMap<String, usize>>,
    security_epoch: AtomicU64,
    transitions: Mutex<()>,
}

/// Curtain state and transition epoch for one device, read atomically with respect to every
/// transition (see [`PrivacyCurtainGate::snapshot`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurtainSnapshot {
    pub active: bool,
    pub epoch: u64,
}

/// Ref-counted RAII hold keeping a device's privacy curtain active until dropped.
#[derive(Debug)]
pub struct PrivacyCurtainHold {
    gate: Arc<PrivacyCurtainGate>,
    device_id: String,
}

impl Drop for PrivacyCurtainHold {
    fn drop(&mut self) {
        let _transition = self.gate.lock_transitions();
        let mut holds = self
            .gate
            .manual_holds
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = holds.get_mut(&self.device_id) {
            if *count <= 1 {
                holds.remove(&self.device_id);
            } else {
                *count -= 1;
            }
        }
        self.gate.security_epoch.fetch_add(1, Ordering::SeqCst);
    }
}

impl PrivacyCurtainGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Serializes transitions and snapshots (lock order: `transitions`, then the state locks).
    pub(crate) fn lock_transitions(&self) -> std::sync::MutexGuard<'_, ()> {
        self.transitions.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_global_curtain(&self, active: bool) {
        let _transition = self.lock_transitions();
        self.global.store(active, Ordering::SeqCst);
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Monotonic counter of curtain transitions. Compare epochs from [`Self::snapshot`]; a bare
    /// read here is not atomic with the curtain state.
    pub fn security_epoch(&self) -> u64 {
        self.security_epoch.load(Ordering::SeqCst)
    }

    /// Reads whether the curtain is active for `device_id` together with the transition epoch,
    /// atomically with respect to every transition. A caller that releases pixels captured
    /// between two snapshots must require both to be inactive with equal epochs; the second
    /// snapshot is the linearization point of that release.
    pub fn snapshot(&self, device_id: &str) -> CurtainSnapshot {
        let _transition = self.lock_transitions();
        CurtainSnapshot {
            active: self.is_active(device_id),
            epoch: self.security_epoch.load(Ordering::SeqCst),
        }
    }

    pub fn is_global_curtain(&self) -> bool {
        self.global.load(Ordering::SeqCst)
    }

    pub fn set_observation_curtain(&self, device_id: &str, active: bool) {
        let _transition = self.lock_transitions();
        let mut devices = self
            .observation_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active {
            devices.insert(device_id.to_owned());
        } else {
            devices.remove(device_id);
        }
        drop(devices);
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
    }

    pub fn set_device_curtain(&self, device_id: &str, active: bool) {
        self.set_observation_curtain(device_id, active);
    }

    pub fn acquire_device_hold(self: &Arc<Self>, device_id: &str) -> PrivacyCurtainHold {
        let _transition = self.lock_transitions();
        let mut holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        let count = holds.entry(device_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        drop(holds);
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
        PrivacyCurtainHold {
            gate: Arc::clone(self),
            device_id: device_id.to_owned(),
        }
    }

    pub fn active_hold_count(&self, device_id: &str) -> usize {
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(device_id).copied().unwrap_or(0)
    }

    pub fn is_active(&self, device_id: &str) -> bool {
        if self.global.load(Ordering::SeqCst) {
            return true;
        }
        {
            let devices = self
                .observation_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if devices.contains(device_id) {
                return true;
            }
        }
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(device_id).copied().unwrap_or(0) > 0
    }
}

// ---------------------------------------------------------------------------
// Emergency stop report
// ---------------------------------------------------------------------------

/// Error recorded for a specific device during `emergency_stop_all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyStopDeviceError {
    pub device_id: String,
    pub error: String,
}

/// Structured report returned by `emergency_stop_all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyStopReport {
    pub stopped_devices: usize,
    pub elapsed_ms: u64,
    pub privacy_curtain_active: bool,
    #[serde(default)]
    pub errors: Vec<EmergencyStopDeviceError>,
}

// ---------------------------------------------------------------------------
// Policy guard & taint tracker
// ---------------------------------------------------------------------------

/// Default policy-neutral guard: enforces read-only until `allow_control` is granted
/// and routes secret fills through `RequireSecret`.
#[derive(Debug, Clone, Default)]
pub struct NeutralPolicyGuard;

impl PolicyGuard for NeutralPolicyGuard {
    fn profile_name(&self) -> &str {
        "neutral"
    }

    fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
        if !ctx.is_mutating {
            return PolicyDecision::Allow;
        }
        if !ctx.allow_control {
            return PolicyDecision::Deny {
                code: "control_disabled".to_owned(),
                reason: format!(
                    "device '{}' is read-only; host must grant control before '{}'",
                    ctx.device_id, ctx.method
                ),
            };
        }
        if let Some(handle) = &ctx.secret_handle {
            return PolicyDecision::RequireSecret {
                alias_hint: Some(handle.as_str().to_owned()),
            };
        }
        PolicyDecision::Allow
    }
}

/// Default Tier-A sensitive mobile bundle denylist (password managers, Apple Passwords,
/// Passbook/Wallet, Keychain, AuthKit/LocalAuthentication prompts, authenticators, and
/// banking, identity, exchanges and mobile wallets). General system settings (`com.apple.Preferences`) stay allowed.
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
    "com.apple.keychainaccess",
    "com.apple.localauthentication",
    "com.apple.localauthenticationui",
    "com.apple.passbook",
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

/// Prefix patterns matched case-insensitively by [`DenylistPolicyGuard::default_sensitive`].
pub const DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "me.proton.pass.",
];

/// Tier-A fail-closed sensitive-app policy guard for Phone Use.
///
/// Refuses mutations — and, when `block_read_on_denied` is true, observations — whenever the
/// foreground app matches a hard-denied bundle ID or prefix, delegating all other apps to
/// [`NeutralPolicyGuard`].
#[derive(Debug, Clone)]
pub struct DenylistPolicyGuard {
    denied_bundles: BTreeSet<String>,
    denied_prefixes: Vec<String>,
    block_read_on_denied: bool,
    fail_closed_on_unknown: bool,
}

impl DenylistPolicyGuard {
    /// Builds the default sensitive-app denylist (`block_read_on_denied = true`,
    /// `fail_closed_on_unknown = true` for mutating calls).
    pub fn default_sensitive() -> Self {
        Self {
            denied_bundles: DEFAULT_SENSITIVE_PHONE_BUNDLES
                .iter()
                .map(|b| (*b).to_owned())
                .collect(),
            denied_prefixes: DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            block_read_on_denied: true,
            fail_closed_on_unknown: true,
        }
    }

    /// Returns `true` when `bundle_id` matches a hard-denied sensitive app (case-insensitive).
    pub fn is_denied(&self, bundle_id: &str) -> bool {
        let norm = bundle_id.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        self.denied_bundles.contains(&norm)
            || self
                .denied_prefixes
                .iter()
                .any(|prefix| norm.starts_with(prefix))
    }

    pub const fn blocks_reads_on_denied(&self) -> bool {
        self.block_read_on_denied
    }
}

impl Default for DenylistPolicyGuard {
    fn default() -> Self {
        Self::default_sensitive()
    }
}

impl PolicyGuard for DenylistPolicyGuard {
    fn profile_name(&self) -> &str {
        "denylist_sensitive"
    }

    fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
        let bundle = ctx
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match bundle {
            Some(bundle)
                if self.is_denied(bundle) && (ctx.is_mutating || self.block_read_on_denied) =>
            {
                return PolicyDecision::Deny {
                    code: "hard_denied_app".to_owned(),
                    reason: "foreground app is excluded by sensitive-app policy".to_owned(),
                };
            }
            None if ctx.is_mutating && self.fail_closed_on_unknown => {
                return PolicyDecision::Deny {
                    code: "foreground_app_unknown".to_owned(),
                    reason: "foreground app is unknown; observe a non-denied app before mutating"
                        .to_owned(),
                };
            }
            _ => {}
        }
        NeutralPolicyGuard.evaluate(ctx)
    }
}

/// Session taint state enforcing the `ActionEffect::Unknown` safety invariant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TaintState {
    #[default]
    Clean,
    Tainted {
        call_id: u64,
        control_epoch: u64,
        tainted_snapshot_id: Option<SnapshotId>,
        reason: String,
    },
}

/// State machine locking a device session upon [`ActionEffect::Unknown`].
#[derive(Debug, Clone, Default)]
pub struct TaintTracker {
    state: TaintState,
}

impl TaintTracker {
    pub fn new() -> Self {
        Self {
            state: TaintState::Clean,
        }
    }

    pub fn state(&self) -> &TaintState {
        &self.state
    }

    pub fn is_tainted(&self) -> bool {
        matches!(self.state, TaintState::Tainted { .. })
    }

    pub fn record_effect(
        &mut self,
        call_id: u64,
        control_epoch: u64,
        snapshot_id: Option<SnapshotId>,
        effect: ActionEffect,
        reason: impl Into<String>,
    ) {
        if effect.is_tainting() {
            self.state = TaintState::Tainted {
                call_id,
                control_epoch,
                tainted_snapshot_id: snapshot_id,
                reason: reason.into(),
            };
        }
    }

    pub fn ensure_clean(&self) -> Result<(), PhoneError> {
        match &self.state {
            TaintState::Clean => Ok(()),
            TaintState::Tainted {
                call_id, reason, ..
            } => Err(PhoneError::TaintedSession {
                call_id: *call_id,
                reason: reason.clone(),
            }),
        }
    }

    pub fn clear_taint(&mut self, observed_snapshot_id: &SnapshotId) -> Result<(), PhoneError> {
        match &self.state {
            TaintState::Clean => Ok(()),
            TaintState::Tainted {
                tainted_snapshot_id,
                ..
            } => {
                if tainted_snapshot_id.as_ref() == Some(observed_snapshot_id) {
                    return Err(PhoneError::StaleSnapshot {
                        expected: "fresh post-taint observation".to_owned(),
                        got: observed_snapshot_id.as_str().to_owned(),
                    });
                }
                self.state = TaintState::Clean;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod phone_guard_tests {
    use super::*;
    use crate::Platform;

    #[test]
    fn sensitive_android_packages_and_ios_bundles_refuse_reads_and_writes() {
        let guard = DenylistPolicyGuard::default_sensitive();
        let mut missed = Vec::new();
        for (android, ios) in [
            ("viva.republica.toss", "com.vivarepublica.cash"), // Toss
            ("com.kakaobank.channel", "com.kakaobank.channel"), // KakaoBank
            ("com.kakaopay.app", "com.kakaopay.payapp.store"), // KakaoPay
            ("com.naverfin.payapp", "com.naverfin.payapp"),    // Naver Pay
            ("com.kbstar.kbbank", "com.kbstar.kbbank"),        // KB Star
            ("com.shinhan.sbanking", "com.shinhan.sbank"),     // Shinhan SOL
            ("com.wooribank.smart.npib", "com.wooribank.smart.npib"), // Woori WON
            ("com.hanabank.oqf", "com.hanabank.oqf"),          // Hana 1Q
            ("com.kebhana.hanapush", "com.kebhana.hanapush"),  // Hana 1Q (legacy)
            ("com.nonghyup.nhallonebank", "com.nonghyup.nhallonebank"), // NH AllOne
            ("com.kbankwith.smartbank", "com.kbankwith.smartbank"), // Kbank
            ("com.sktelecom.tauth", "com.sktelecom.tauth"),    // PASS SKT
            ("com.kt.ktauth", "com.kt.ktauth"),                // PASS KT
            ("com.lguplus.smartotp", "com.lguplus.auth.ios"),  // PASS U+
            ("com.dunamu.exchange", "com.dunamu.upbit"),       // Upbit
            ("com.btckorea.bithumb", "com.btckorea.bithumb"),  // Bithumb
            ("coinone.co.kr.official", "kr.co.coinone.officialapp"), // Coinone
            ("com.korbit.exchange", "com.korbit.exchange"),    // Korbit
            ("io.metamask", "io.metamask.MetaMask"),           // MetaMask
            ("app.phantom", "app.phantom"),                    // Phantom
            ("com.coinbase.android", "com.vilcsak.bitcoin2"),  // Coinbase
            ("org.toshi", "org.toshi.distribution"),           // Coinbase Wallet
            ("com.binance.dev", "com.czzhao.binance"),         // Binance
            ("com.onepassword.android", "com.1password.1password"), // 1Password
            ("com.x8bit.bitwarden", "com.8bit.bitwarden"),     // Bitwarden
            ("com.android.keychain", "com.apple.KeychainAccess"), // Keychain
            (
                "com.google.android.apps.authenticator2",
                "com.google.Authenticator",
            ), // Google Authenticator
            (
                "com.azure.authenticator",
                "com.microsoft.azureauthenticator",
            ), // Microsoft Authenticator
            ("com.authy.authy", "com.authy"),                  // Authy
            ("com.duosecurity.duomobile", "com.duosecurity.DuoMobile"), // Duo Mobile
            ("com.bitwarden.authenticator", "com.bitwarden.authenticator"), // Bitwarden Authenticator
        ] {
            for (platform, id) in [
                (Platform::PhysicalAndroid, android),
                (Platform::PhysicalIos, ios),
            ] {
                for is_mutating in [false, true] {
                    let decision = guard.evaluate(&PolicyContext {
                        device_id: "test".into(),
                        platform,
                        foreground_bundle: Some(format!(" {} ", id.to_ascii_uppercase())),
                        allow_control: true,
                        method: if is_mutating {
                            "phone.tap"
                        } else {
                            "phone.observe"
                        }
                        .into(),
                        is_mutating,
                        secret_handle: None,
                    });
                    if !matches!(decision, PolicyDecision::Deny { ref code, .. } if code == "hard_denied_app")
                    {
                        missed.push((platform, id, is_mutating));
                    }
                }
            }
        }
        assert!(missed.is_empty(), "missing policy denials: {missed:?}");
    }

    #[test]
    fn exact_identifiers_leave_unrelated_apps_accessible() {
        let guard = DenylistPolicyGuard::default_sensitive();
        for allowed in [
            "com.apple.Preferences",
            "com.kakao.talk",
            "com.nhn.android.search",
            "com.kt.ktmyr",
            "app.phantomatic",
            "org.example.toss",
            "io.metamaskdemo",
        ] {
            assert!(!guard.is_denied(allowed), "{allowed}");
        }
    }
}

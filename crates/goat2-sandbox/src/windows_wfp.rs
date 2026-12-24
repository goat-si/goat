//! Windows Filtering Platform (WFP) loopback-safe egress filter policy, planner, and runtime
//! helpers.
//!
//! Security invariants:
//! - Every WFP rule is scoped to a validated AppContainer package SID via
//!   `FWPM_CONDITION_ALE_PACKAGE_ID` (`S-1-15-2-...`) so an unscoped host-wide block is
//!   structurally impossible.
//! - Both high-weight `Permit` and low-weight catch-all `Block` rules live inside a single
//!   dedicated dynamic sublayer (`FWPM_SESSION_FLAG_DYNAMIC`) so GOAT's permits only override
//!   GOAT's own catch-all block (never OS/enterprise firewall blocks in other sublayers) and
//!   all rules vanish automatically if the host process crashes or exits.
//! - `NetworkPolicy::Deny` emits zero blanket loopback permits; only explicit opt-in GOAT host
//!   loopback IPC ports (if supplied by the caller) are permitted on `127.0.0.1` / `::1` TCP.
//! - `NetworkPolicy::ProxyOnly { proxy_port: Some(p), .. }` permits only `127.0.0.1:<p>` and
//!   `::1:<p>` TCP (plus explicit opt-in host IPC ports) and requires `StrictFailClosed`.
//! - `NetworkPolicy::LoopbackOnly` permits loopback IPv4/IPv6 (or explicit host IPC ports) and
//!   requires `StrictFailClosed`; `LoopbackOnly`/`ProxyOnly` with `CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER`
//!   must install WFP **before** `ResumeThread` and never degrade when non-elevated.
//! - `DegradedUnprivileged { fallback_enforced }` never hardcodes `fallback_enforced = true`; it
//!   reflects whether zero-capability AppContainer network deny is actually active.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy};
use crate::safety_gate::ImmutableSafetyGate;

/// Win32 `ERROR_ACCESS_DENIED` (`5`).
pub const WIN32_ERROR_ACCESS_DENIED: u32 = 5;
/// WFP `FWP_E_ACCESS_DENIED` (`0x8032_0001`).
pub const WFP_ERROR_ACCESS_DENIED: u32 = 0x8032_0001;
/// WFP `FWP_E_BFE_NOT_RUNNING` (`0x8032_001B`, Base Filtering Engine stopped).
pub const WFP_ERROR_BFE_NOT_RUNNING: u32 = 0x8032_001B;

/// Dedicated dynamic sublayer display name used for GOAT sandbox WFP egress rules.
pub const WFP_SANDBOX_SUBLAYER_NAME: &str = "GOAT2 Sandbox Egress Filter";

/// Deterministic planning-only placeholder AppContainer SID used by `build_windows_plan_for_profile`
/// when no live AppContainer profile SID has been created yet.
pub const DEFAULT_PLANNING_APP_CONTAINER_SID: &str = "S-1-15-2-1-0-0-0-0-0-0";

/// High weight for explicit loopback/proxy `Permit` rules inside the dedicated dynamic sublayer.
pub const WFP_PERMIT_RULE_WEIGHT: u8 = 15;
/// Low weight for catch-all egress `Block` rules inside the dedicated dynamic sublayer.
pub const WFP_BLOCK_RULE_WEIGHT: u8 = 1;

/// Failure/degradation policy when installing Windows WFP egress filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfpEnforcementMode {
    /// Fail closed if the caller is non-elevated or WFP is unavailable.
    StrictFailClosed,
    /// When non-elevated (`ERROR_ACCESS_DENIED` / `FWP_E_ACCESS_DENIED`), degrade cleanly to
    /// [`WfpApplyOutcome::DegradedUnprivileged`] for `NetworkPolicy::Deny` only; still fails
    /// closed on invalid plans, non-access WFP failures (e.g. BFE stopped), or network modes that
    /// cannot be safely enforced without WFP (`LoopbackOnly`, `ProxyOnly`).
    CleanDegradeWhenUnprivileged,
}

/// WFP ALE connect layer targeted by a filter rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfpLayer {
    AleAuthConnectV4,
    AleAuthConnectV6,
}

/// Action taken by a WFP filter rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfpRuleAction {
    Permit,
    Block,
}

/// Optional IP protocol matcher for a WFP filter rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfpIpProtocol {
    Any,
    Tcp,
}

/// Optional remote address CIDR filter for a WFP rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfpRemoteAddr {
    V4Cidr { addr: Ipv4Addr, mask: Ipv4Addr },
    V6Cidr { addr: Ipv6Addr, prefix_len: u8 },
}

/// One AppContainer-scoped WFP filter rule inside [`WFP_SANDBOX_SUBLAYER_NAME`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WfpFilterRule {
    pub name: String,
    pub layer: WfpLayer,
    pub action: WfpRuleAction,
    pub weight: u8,
    /// Validated AppContainer SID bound via `FWPM_CONDITION_ALE_PACKAGE_ID`.
    pub app_container_sid: String,
    pub remote_addr: Option<WfpRemoteAddr>,
    pub remote_port: Option<u16>,
    pub protocol: WfpIpProtocol,
}

/// Compiled cross-platform Windows Filtering Platform egress filter plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsWfpEgressPlan {
    pub sublayer_name: &'static str,
    /// Always `true` (`FWPM_SESSION_FLAG_DYNAMIC`) so rules vanish on host crash/exit.
    pub session_dynamic: bool,
    /// AppContainer SID scoped via `FWPM_CONDITION_ALE_PACKAGE_ID` on every rule.
    pub app_container_sid: String,
    pub enforcement_mode: WfpEnforcementMode,
    /// Explicit GOAT host loopback IPC ports permitted on `127.0.0.1` / `::1` TCP.
    pub loopback_ipc_ports: Vec<u16>,
    /// Ordered rules placed inside a single dedicated dynamic sublayer.
    pub rules: Vec<WfpFilterRule>,
}

/// RAII guard owning an open dynamic WFP engine session (`FWPM_SESSION_FLAG_DYNAMIC`).
///
/// Dropping this guard closes the WFP engine handle, atomically removing the dynamic sublayer and
/// every filter added in this session.
#[derive(Debug)]
#[non_exhaustive]
pub struct WfpSessionGuard {
    #[cfg(windows)]
    engine_handle: windows_sys::Win32::Foundation::HANDLE,
    rule_count: usize,
}

impl WfpSessionGuard {
    /// Number of AppContainer-scoped WFP filter rules active in this dynamic session.
    pub fn rule_count(&self) -> usize {
        self.rule_count
    }
}

#[cfg(windows)]
// SAFETY: A Windows WFP engine HANDLE is safe to transfer and reference across threads;
// FwpmEngineClose0 is invoked exactly once in Drop.
unsafe impl Send for WfpSessionGuard {}
#[cfg(windows)]
unsafe impl Sync for WfpSessionGuard {}

#[cfg(windows)]
impl Drop for WfpSessionGuard {
    fn drop(&mut self) {
        if !self.engine_handle.is_null() {
            unsafe {
                windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::FwpmEngineClose0(
                    self.engine_handle,
                );
            }
        }
    }
}

/// Outcome of attempting to install a [`WindowsWfpEgressPlan`].
#[derive(Debug)]
pub enum WfpApplyOutcome {
    /// Dynamic WFP sublayer and all AppContainer-scoped egress rules are active in the kernel.
    Active(WfpSessionGuard),
    /// Caller was non-elevated under [`WfpEnforcementMode::CleanDegradeWhenUnprivileged`].
    /// `fallback_enforced` is `true` ONLY when zero-capability AppContainer network isolation is
    /// verified active for the target process.
    DegradedUnprivileged {
        reason: String,
        fallback_enforced: bool,
    },
}

/// Validate that `sid` is a well-formed Windows AppContainer package SID (`S-1-15-2-<rids>`).
///
/// Rejecting non-AppContainer or malformed SIDs guarantees every WFP rule binds to
/// `FWPM_CONDITION_ALE_PACKAGE_ID` and can never blackhole host-wide networking.
pub fn validate_app_container_sid(sid: &str) -> Result<(), SandboxError> {
    let Some(rest) = sid.strip_prefix("S-1-15-2-") else {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail:
                "WFP egress rules require an AppContainer package SID starting with `S-1-15-2-`"
                    .to_string(),
        });
    };
    let mut count = 0usize;
    for part in rest.split('-') {
        if part.is_empty() || part.parse::<u32>().is_err() {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_wfp",
                detail: "AppContainer package SID contains invalid sub-authority component"
                    .to_string(),
            });
        }
        count += 1;
    }
    if !(1..=12).contains(&count) {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail: "AppContainer package SID has invalid sub-authority count".to_string(),
        });
    }
    Ok(())
}

fn push_loopback_port_permits(rules: &mut Vec<WfpFilterRule>, sid: &str, port: u16, label: &str) {
    rules.push(WfpFilterRule {
        name: format!("goat2_wfp_permit_{label}_v4_{port}"),
        layer: WfpLayer::AleAuthConnectV4,
        action: WfpRuleAction::Permit,
        weight: WFP_PERMIT_RULE_WEIGHT,
        app_container_sid: sid.to_owned(),
        remote_addr: Some(WfpRemoteAddr::V4Cidr {
            addr: Ipv4Addr::LOCALHOST,
            mask: Ipv4Addr::new(255, 255, 255, 255),
        }),
        remote_port: Some(port),
        protocol: WfpIpProtocol::Tcp,
    });
    rules.push(WfpFilterRule {
        name: format!("goat2_wfp_permit_{label}_v6_{port}"),
        layer: WfpLayer::AleAuthConnectV6,
        action: WfpRuleAction::Permit,
        weight: WFP_PERMIT_RULE_WEIGHT,
        app_container_sid: sid.to_owned(),
        remote_addr: Some(WfpRemoteAddr::V6Cidr {
            addr: Ipv6Addr::LOCALHOST,
            prefix_len: 128,
        }),
        remote_port: Some(port),
        protocol: WfpIpProtocol::Tcp,
    });
}

fn push_catchall_blocks(rules: &mut Vec<WfpFilterRule>, sid: &str) {
    rules.push(WfpFilterRule {
        name: "goat2_wfp_block_egress_v4".to_string(),
        layer: WfpLayer::AleAuthConnectV4,
        action: WfpRuleAction::Block,
        weight: WFP_BLOCK_RULE_WEIGHT,
        app_container_sid: sid.to_owned(),
        remote_addr: None,
        remote_port: None,
        protocol: WfpIpProtocol::Any,
    });
    rules.push(WfpFilterRule {
        name: "goat2_wfp_block_egress_v6".to_string(),
        layer: WfpLayer::AleAuthConnectV6,
        action: WfpRuleAction::Block,
        weight: WFP_BLOCK_RULE_WEIGHT,
        app_container_sid: sid.to_owned(),
        remote_addr: None,
        remote_port: None,
        protocol: WfpIpProtocol::Any,
    });
}

/// Compile a loopback-safe, AppContainer-scoped [`WindowsWfpEgressPlan`] for `policy`.
///
/// - `app_container_sid` MUST be a valid `S-1-15-2-...` package SID (bound via
///   `FWPM_CONDITION_ALE_PACKAGE_ID` on every rule).
/// - `loopback_ipc_ports` lists explicit GOAT host loopback IPC ports (`1..=65535`) to permit on
///   `127.0.0.1` / `::1` TCP while blocking all other egress. Under `NetworkPolicy::Deny`, passing
///   `&[]` emits zero loopback permits.
pub fn build_windows_wfp_egress_plan(
    policy: &SandboxPolicy,
    app_container_sid: &str,
    loopback_ipc_ports: &[u16],
    enforcement_mode: WfpEnforcementMode,
) -> Result<WindowsWfpEgressPlan, SandboxError> {
    policy.validate()?;
    policy.refuse_unread_shell_rules()?;
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;
    validate_app_container_sid(app_container_sid)?;

    let mut ipc_ports = BTreeSet::new();
    for &port in loopback_ipc_ports {
        if port == 0 {
            return Err(SandboxError::InvalidNetworkPolicy(
                "Windows WFP loopback IPC port must not be 0".to_string(),
            ));
        }
        ipc_ports.insert(port);
    }
    if let NetworkPolicy::LoopbackOnly { allow_local_ports }
    | NetworkPolicy::ProxyOnly {
        allow_local_ports, ..
    } = &policy.network
    {
        ipc_ports.extend(allow_local_ports);
    }

    let mut rules = Vec::new();
    match &policy.network {
        NetworkPolicy::Deny => {
            // Strict deny by default: emit zero blanket loopback permits; permit ONLY explicit
            // opt-in GOAT host loopback IPC ports if requested by the caller.
            // Because loopback IPC ports require `CAPABILITY_PRIVATE_NETWORK_CLIENT_SERVER`,
            // non-empty `ipc_ports` MUST enforce `StrictFailClosed` so a non-elevated caller
            // cannot degrade and leave LAN egress unrestricted.
            if !ipc_ports.is_empty() && enforcement_mode != WfpEnforcementMode::StrictFailClosed {
                return Err(SandboxError::EnforcementFailed {
                    stage: "windows_wfp",
                    detail: "Windows Deny with loopback IPC ports requires StrictFailClosed WFP \
                             enforcement (privateNetworkClientServer leaks LAN without WFP)"
                        .to_string(),
                });
            }
            for &port in &ipc_ports {
                push_loopback_port_permits(&mut rules, app_container_sid, port, "ipc");
            }
            push_catchall_blocks(&mut rules, app_container_sid);
        }
        NetworkPolicy::LoopbackOnly { .. } => {
            if enforcement_mode != WfpEnforcementMode::StrictFailClosed {
                return Err(SandboxError::EnforcementFailed {
                    stage: "windows_wfp",
                    detail: "Windows LoopbackOnly requires StrictFailClosed WFP enforcement \
                             (AppContainer privateNetworkClientServer leaks LAN without WFP)"
                        .to_string(),
                });
            }
            if ipc_ports.is_empty() {
                rules.push(WfpFilterRule {
                    name: "goat2_wfp_permit_loopback_v4".to_string(),
                    layer: WfpLayer::AleAuthConnectV4,
                    action: WfpRuleAction::Permit,
                    weight: WFP_PERMIT_RULE_WEIGHT,
                    app_container_sid: app_container_sid.to_owned(),
                    remote_addr: Some(WfpRemoteAddr::V4Cidr {
                        addr: Ipv4Addr::new(127, 0, 0, 0),
                        mask: Ipv4Addr::new(255, 0, 0, 0),
                    }),
                    remote_port: None,
                    protocol: WfpIpProtocol::Any,
                });
                rules.push(WfpFilterRule {
                    name: "goat2_wfp_permit_loopback_v6".to_string(),
                    layer: WfpLayer::AleAuthConnectV6,
                    action: WfpRuleAction::Permit,
                    weight: WFP_PERMIT_RULE_WEIGHT,
                    app_container_sid: app_container_sid.to_owned(),
                    remote_addr: Some(WfpRemoteAddr::V6Cidr {
                        addr: Ipv6Addr::LOCALHOST,
                        prefix_len: 128,
                    }),
                    remote_port: None,
                    protocol: WfpIpProtocol::Any,
                });
            } else {
                for &port in &ipc_ports {
                    push_loopback_port_permits(&mut rules, app_container_sid, port, "loopback");
                }
            }
            push_catchall_blocks(&mut rules, app_container_sid);
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: Some(proxy_port),
            ..
        } => {
            if enforcement_mode != WfpEnforcementMode::StrictFailClosed {
                return Err(SandboxError::EnforcementFailed {
                    stage: "windows_wfp",
                    detail: "Windows ProxyOnly requires StrictFailClosed WFP enforcement \
                             (cannot degrade safely when non-elevated)"
                        .to_string(),
                });
            }
            let mut allowed_ports = ipc_ports.clone();
            allowed_ports.insert(*proxy_port);
            for port in allowed_ports {
                let label = if port == *proxy_port { "proxy" } else { "ipc" };
                push_loopback_port_permits(&mut rules, app_container_sid, port, label);
            }
            push_catchall_blocks(&mut rules, app_container_sid);
        }
        NetworkPolicy::ProxyOnly {
            proxy_port: None, ..
        } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_wfp",
                detail: "Windows WFP ProxyOnly requires a loopback TCP `proxy_port`".to_string(),
            });
        }
        NetworkPolicy::Allowlist { .. } => {
            return Err(SandboxError::EnforcementFailed {
                stage: "windows_wfp",
                detail:
                    "Windows WFP filters see addresses, never host names; start an EgressProxy for \
                         the allowlist and plan SandboxPolicy::with_egress_proxy with its port"
                        .to_string(),
            });
        }
    }

    Ok(WindowsWfpEgressPlan {
        sublayer_name: WFP_SANDBOX_SUBLAYER_NAME,
        session_dynamic: true,
        app_container_sid: app_container_sid.to_owned(),
        enforcement_mode,
        loopback_ipc_ports: ipc_ports.into_iter().collect(),
        rules,
    })
}

/// Classify a WFP engine open/install error code into either a clean non-elevated degradation or a
/// fail-closed [`SandboxError`].
///
/// Only `ERROR_ACCESS_DENIED` (`5`) and `FWP_E_ACCESS_DENIED` (`0x8032_0001`) are treated as
/// unprivileged-caller errors; every other failure (such as `FWP_E_BFE_NOT_RUNNING`) fails closed
/// regardless of [`WfpEnforcementMode`].
pub fn classify_wfp_open_error(
    raw_error: u32,
    enforcement_mode: WfpEnforcementMode,
    app_container_zero_net_active: bool,
) -> Result<WfpApplyOutcome, SandboxError> {
    let is_access_denied =
        raw_error == WIN32_ERROR_ACCESS_DENIED || raw_error == WFP_ERROR_ACCESS_DENIED;
    if is_access_denied && enforcement_mode == WfpEnforcementMode::CleanDegradeWhenUnprivileged {
        return Ok(WfpApplyOutcome::DegradedUnprivileged {
            reason: format!(
                "WFP egress filter installation denied (code 0x{raw_error:08X}); process is not elevated"
            ),
            fallback_enforced: app_container_zero_net_active,
        });
    }
    Err(SandboxError::EnforcementFailed {
        stage: "windows_wfp",
        detail: if is_access_denied {
            format!(
                "WFP egress filter installation failed closed (access denied 0x{raw_error:08X}; elevation required)"
            )
        } else {
            format!(
                "WFP egress filter installation failed closed (Win32/WFP error 0x{raw_error:08X})"
            )
        },
    })
}

/// Check whether the current Windows process holds an elevated administrator token.
#[cfg(windows)]
pub fn is_windows_process_elevated() -> Result<bool, SandboxError> {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 || token.is_null() {
        return Err(SandboxError::Io {
            stage: "windows_wfp_elevation",
            source: io::Error::last_os_error(),
        });
    }

    let mut elevation: TOKEN_ELEVATION = unsafe { zeroed() };
    let mut returned: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    let err = io::Error::last_os_error();
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(SandboxError::Io {
            stage: "windows_wfp_elevation",
            source: err,
        });
    }
    Ok(elevation.TokenIsElevated != 0)
}

#[cfg(windows)]
struct WinSidGuard(windows_sys::Win32::Security::PSID);

#[cfg(windows)]
impl Drop for WinSidGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.0.cast());
            }
        }
    }
}

/// Install a validated [`WindowsWfpEgressPlan`] into a dedicated dynamic WFP session
/// (`FWPM_SESSION_FLAG_DYNAMIC`) before resuming the sandboxed Windows child process.
///
/// Fails closed on invalid SIDs, non-access WFP errors, or non-elevated callers under
/// [`WfpEnforcementMode::StrictFailClosed`]. Degrades cleanly with honest `fallback_enforced`
/// status when non-elevated under [`WfpEnforcementMode::CleanDegradeWhenUnprivileged`].
#[cfg(windows)]
pub fn apply_windows_wfp_egress_plan(
    plan: &WindowsWfpEgressPlan,
    app_container_zero_net_active: bool,
) -> Result<WfpApplyOutcome, SandboxError> {
    use std::mem::zeroed;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU64, Ordering};

    use sha2::{Digest, Sha256};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
        FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_CONDITION_VALUE0, FWP_MATCH_EQUAL, FWP_SID,
        FWP_UINT8, FWP_UINT16, FWP_V4_ADDR_AND_MASK, FWP_V4_ADDR_MASK, FWP_V6_ADDR_AND_MASK,
        FWP_V6_ADDR_MASK, FWPM_CONDITION_ALE_PACKAGE_ID, FWPM_CONDITION_IP_PROTOCOL,
        FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_REMOTE_PORT, FWPM_FILTER_CONDITION0,
        FWPM_FILTER0, FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        FWPM_SESSION_FLAG_DYNAMIC, FWPM_SESSION0, FWPM_SUBLAYER0, FwpmEngineClose0,
        FwpmEngineOpen0, FwpmFilterAdd0, FwpmSubLayerAdd0, FwpmTransactionAbort0,
        FwpmTransactionBegin0, FwpmTransactionCommit0,
    };
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{PSID, SID};
    use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;
    use windows_sys::core::GUID;

    static SUBLAYER_SEQ: AtomicU64 = AtomicU64::new(1);

    validate_app_container_sid(&plan.app_container_sid)?;
    if !plan.session_dynamic || plan.rules.is_empty() {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail: "WFP egress plan must be dynamic and contain at least one scoped rule"
                .to_string(),
        });
    }
    if plan
        .rules
        .iter()
        .any(|rule| rule.app_container_sid != plan.app_container_sid)
    {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail: "every WFP egress rule must match the plan's AppContainer package SID"
                .to_string(),
        });
    }
    let has_permit_or_ipc = !plan.loopback_ipc_ports.is_empty()
        || plan
            .rules
            .iter()
            .any(|rule| rule.action == WfpRuleAction::Permit);
    if has_permit_or_ipc && plan.enforcement_mode != WfpEnforcementMode::StrictFailClosed {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail:
                "WFP plans with loopback/proxy permit rules require StrictFailClosed enforcement"
                    .to_string(),
        });
    }

    if !is_windows_process_elevated()? {
        return classify_wfp_open_error(
            WIN32_ERROR_ACCESS_DENIED,
            plan.enforcement_mode,
            app_container_zero_net_active,
        );
    }

    let sid_wide: Vec<u16> = plan
        .app_container_sid
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut raw_sid: PSID = null_mut();
    if unsafe { ConvertStringSidToSidW(sid_wide.as_ptr(), &mut raw_sid) } == 0 || raw_sid.is_null()
    {
        return Err(SandboxError::EnforcementFailed {
            stage: "windows_wfp",
            detail: "failed to convert AppContainer package SID to binary PSID".to_string(),
        });
    }
    let sid_guard = WinSidGuard(raw_sid);

    let mut sublayer_name_wide: Vec<u16> = plan
        .sublayer_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut session: FWPM_SESSION0 = unsafe { zeroed() };
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    session.displayData.name = sublayer_name_wide.as_mut_ptr();

    let mut engine: HANDLE = null_mut();
    let open_rc =
        unsafe { FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), &session, &mut engine) };
    if open_rc != 0 || engine.is_null() {
        return classify_wfp_open_error(
            open_rc,
            plan.enforcement_mode,
            app_container_zero_net_active,
        );
    }

    // Derive a unique per-session sublayer GUID from process id + monotonic sequence + SID hash.
    let seq = SUBLAYER_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-wfp-sublayer-v1:");
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    hasher.update(plan.app_container_sid.as_bytes());
    let digest = hasher.finalize();
    let sublayer_key = GUID::from_u128(u128::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
        digest[8], digest[9], digest[10], digest[11], digest[12], digest[13], digest[14],
        digest[15],
    ]));

    let tx_begin = unsafe { FwpmTransactionBegin0(engine, 0) };
    if tx_begin != 0 {
        unsafe { FwpmEngineClose0(engine) };
        return classify_wfp_open_error(
            tx_begin,
            plan.enforcement_mode,
            app_container_zero_net_active,
        );
    }

    let mut sublayer: FWPM_SUBLAYER0 = unsafe { zeroed() };
    sublayer.subLayerKey = sublayer_key;
    sublayer.displayData.name = sublayer_name_wide.as_mut_ptr();
    sublayer.weight = 0x0100;

    let sub_rc = unsafe { FwpmSubLayerAdd0(engine, &sublayer, null_mut()) };
    if sub_rc != 0 {
        unsafe {
            FwpmTransactionAbort0(engine);
            FwpmEngineClose0(engine);
        }
        return classify_wfp_open_error(
            sub_rc,
            plan.enforcement_mode,
            app_container_zero_net_active,
        );
    }

    for rule in &plan.rules {
        let mut name_wide: Vec<u16> = rule.name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut v4_mask: FWP_V4_ADDR_AND_MASK = unsafe { zeroed() };
        let mut v6_mask: FWP_V6_ADDR_AND_MASK = unsafe { zeroed() };

        let mut conditions: Vec<FWPM_FILTER_CONDITION0> = Vec::with_capacity(4);

        // Mandatory package SID condition (`FWPM_CONDITION_ALE_PACKAGE_ID`).
        let mut sid_val: FWP_CONDITION_VALUE0 = unsafe { zeroed() };
        sid_val.r#type = FWP_SID;
        sid_val.Anonymous.sid = sid_guard.0.cast::<SID>();
        conditions.push(FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_PACKAGE_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: sid_val,
        });

        if let Some(addr) = rule.remote_addr {
            match addr {
                WfpRemoteAddr::V4Cidr { addr, mask } => {
                    v4_mask.addr = u32::from(addr);
                    v4_mask.mask = u32::from(mask);
                    let mut addr_val: FWP_CONDITION_VALUE0 = unsafe { zeroed() };
                    addr_val.r#type = FWP_V4_ADDR_MASK;
                    addr_val.Anonymous.v4AddrMask = &mut v4_mask;
                    conditions.push(FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
                        matchType: FWP_MATCH_EQUAL,
                        conditionValue: addr_val,
                    });
                }
                WfpRemoteAddr::V6Cidr { addr, prefix_len } => {
                    v6_mask.addr = addr.octets();
                    v6_mask.prefixLength = prefix_len;
                    let mut addr_val: FWP_CONDITION_VALUE0 = unsafe { zeroed() };
                    addr_val.r#type = FWP_V6_ADDR_MASK;
                    addr_val.Anonymous.v6AddrMask = &mut v6_mask;
                    conditions.push(FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
                        matchType: FWP_MATCH_EQUAL,
                        conditionValue: addr_val,
                    });
                }
            }
        }

        if let Some(port) = rule.remote_port {
            let mut port_val: FWP_CONDITION_VALUE0 = unsafe { zeroed() };
            port_val.r#type = FWP_UINT16;
            port_val.Anonymous.uint16 = port;
            conditions.push(FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_REMOTE_PORT,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: port_val,
            });
        }

        if rule.protocol == WfpIpProtocol::Tcp {
            let mut proto_val: FWP_CONDITION_VALUE0 = unsafe { zeroed() };
            proto_val.r#type = FWP_UINT8;
            proto_val.Anonymous.uint8 = 6; // IPPROTO_TCP
            conditions.push(FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_PROTOCOL,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: proto_val,
            });
        }

        let mut filter: FWPM_FILTER0 = unsafe { zeroed() };
        filter.displayData.name = name_wide.as_mut_ptr();
        filter.layerKey = match rule.layer {
            WfpLayer::AleAuthConnectV4 => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
            WfpLayer::AleAuthConnectV6 => FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        };
        filter.subLayerKey = sublayer_key;
        filter.weight.r#type = FWP_UINT8;
        filter.weight.Anonymous.uint8 = rule.weight;
        filter.numFilterConditions = conditions.len() as u32;
        filter.filterCondition = conditions.as_mut_ptr();
        filter.action.r#type = match rule.action {
            WfpRuleAction::Permit => FWP_ACTION_PERMIT,
            WfpRuleAction::Block => FWP_ACTION_BLOCK,
        };

        let mut filter_id: u64 = 0;
        let add_rc = unsafe { FwpmFilterAdd0(engine, &filter, null_mut(), &mut filter_id) };
        if add_rc != 0 {
            unsafe {
                FwpmTransactionAbort0(engine);
                FwpmEngineClose0(engine);
            }
            return classify_wfp_open_error(
                add_rc,
                plan.enforcement_mode,
                app_container_zero_net_active,
            );
        }
    }

    let commit_rc = unsafe { FwpmTransactionCommit0(engine) };
    if commit_rc != 0 {
        unsafe {
            FwpmTransactionAbort0(engine);
            FwpmEngineClose0(engine);
        }
        return classify_wfp_open_error(
            commit_rc,
            plan.enforcement_mode,
            app_container_zero_net_active,
        );
    }

    Ok(WfpApplyOutcome::Active(WfpSessionGuard {
        engine_handle: engine,
        rule_count: plan.rules.len(),
    }))
}

#[cfg(not(windows))]
pub fn apply_windows_wfp_egress_plan(
    plan: &WindowsWfpEgressPlan,
    app_container_zero_net_active: bool,
) -> Result<WfpApplyOutcome, SandboxError> {
    let _ = (plan, app_container_zero_net_active);
    Err(SandboxError::PlatformUnsupported(
        "Windows WFP egress filter enforcement is only supported on Windows",
    ))
}

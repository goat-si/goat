//! Host-backed MCP handlers for R4 single-use user-presence guided Pen pairing & VM attach/detach
//! (`pen.phone_pairings`, `pen.pair_machine`, `pen.unpair_machine`, `pen.create_phone_invite`,
//! `pen.answer_phone_pairing`, `pen.cancel_phone_invite`).
//!
//! Security invariants:
//! - Every mutating `pen.*` action is unconditionally `ApprovalRiskClass::R4`.
//! - NEVER auto-approved (even in `RuntimeMode::FullAccess` or `RuntimeMode::Auto`).
//! - NEVER covered by a `ScopedTaskLease` (`approval_lease_not_allowed`).
//! - NEVER approvable by `UvMethod::DeviceKey` (`approval_user_presence_required`).
//! - Explicit 1-click in-app confirmation (`UvMethod::InAppConfirmation`, no Face ID / biometry
//!   required per the 2026-12-29 owner decision) is verified cryptographically by
//!   [HumanApprovalGate] as single-use, replay-protected (`approval_offer_replayed`), and
//!   bound to the exact target identity, fingerprint/SAS code, and monotonic state revision.
//! - Zero raw private keys or invite/QR secrets appear in logs, errors, or MCP responses; invite
//!   secrets travel exclusively over the local-UI-only [LocalUiInviteDelivery] channel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::human_approval::{
    ApprovalRequester, RequestOrigin, UvMethod, approval_key_id,
};
use goat2_contracts::{MachineInvite, PhoneInvite};
use goat2_host_kit::push::sign::SeedSigner;
use goat2_host_mcp::human_approval_lease::{HumanApprovalGate, OfferSigner};
#[cfg(any(test, feature = "test-support"))]
use goat2_host_ports::human_approval::ApprovalClock;
use goat2_host_ports::human_approval::{ApproverKey, ApproverKeys, SystemApprovalClock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::api::{Caller, SurfaceResult, WsHost};
use crate::core::{Host, WeakHost};

mod execute;
mod policy;
mod summary;

#[cfg(test)]
mod tests;

pub(crate) use policy::{PenPairingPolicy, ResolveError};

/// Dispatch any `pen.*` guided pairing MCP path.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    match path {
        "pen.phone_pairings" => Some(execute::handle_phone_pairings(host, caller, args).await),
        "pen.pair_machine" => Some(execute::handle_pair_machine(host, caller, args).await),
        "pen.unpair_machine" => Some(execute::handle_unpair_machine(host, caller, args).await),
        "pen.create_phone_invite" => {
            Some(execute::handle_create_phone_invite(host, caller, args).await)
        }
        "pen.answer_phone_pairing" => {
            Some(execute::handle_answer_phone_pairing(host, caller, args).await)
        }
        "pen.cancel_phone_invite" => {
            Some(execute::handle_cancel_phone_invite(host, caller, args).await)
        }
        _ => None,
    }
}

/// Invite secret delivered exclusively to a live local UI subscriber (never serialized to MCP,
/// never logged, and never persisted in the idempotency store).
#[derive(Clone)]
pub enum LocalUiInviteDelivery {
    Phone(PhoneInvite),
    Machine {
        machine_label: String,
        invite: MachineInvite,
    },
}

impl std::fmt::Debug for LocalUiInviteDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Phone(invite) => f.debug_tuple("Phone").field(invite).finish(),
            Self::Machine {
                machine_label,
                invite,
            } => f
                .debug_struct("Machine")
                .field("machine_label", machine_label)
                .field("relay", &invite.relay)
                .field("expires_at", &invite.expires_at)
                .field("token", &"<redacted>")
                .finish(),
        }
    }
}

/// Environment variable opt-in for R4 guided pairing mutations while desktop/mobile popup signing
/// wires in UCP PR-9 (default off per `AGENTS.md` split-feature switch rule).
pub const R4_GUIDED_PAIRING_ENV: &str = "GOAT2_ENABLE_R4_GUIDED_PAIRING";

/// Process-local registry entry mapping each live [Host] (identified ABA-safely via its unique
/// `Arc<SettingsStore>` weak pointer) to its per-boot [HumanApprovalGate], approver store, and
/// local-UI-only invite delivery channel.
struct HostPairingState {
    owner: Weak<goat2_host_core::settings::SettingsStore>,
    gate: Option<Arc<HumanApprovalGate>>,
    approvers: Arc<HostApproverKeys>,
    invite_tx: broadcast::Sender<LocalUiInviteDelivery>,
    /// Per-host override for the default-off R4 guided pairing switch (`None` reads env).
    feature_override: Option<bool>,
}

fn state_registry() -> &'static Mutex<HashMap<usize, HostPairingState>> {
    static REGISTRY: OnceLock<Mutex<HashMap<usize, HostPairingState>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_slot<'a>(
    map: &'a mut HashMap<usize, HostPairingState>,
    host: &Host,
) -> &'a mut HostPairingState {
    let settings = host.settings_store();
    let ptr = Arc::as_ptr(settings) as usize;
    let weak = Arc::downgrade(settings);
    map.retain(|_, slot| slot.owner.strong_count() > 0);
    let fresh = !matches!(map.get(&ptr), Some(slot) if slot.owner.ptr_eq(&weak));
    if fresh {
        let (invite_tx, _) = broadcast::channel(16);
        let approvers = Arc::new(HostApproverKeys::load(
            &host.options().data_dir,
            host.downgrade(),
        ));
        map.insert(
            ptr,
            HostPairingState {
                owner: weak,
                gate: None,
                approvers,
                invite_tx,
                feature_override: None,
            },
        );
    }
    map.get_mut(&ptr).expect("inserted host pairing state")
}

/// Enable or disable R4 guided pairing mutations for `host` (used when the confirmation UI
/// attaches or in tests). When unset, defaults to `GOAT2_ENABLE_R4_GUIDED_PAIRING=1` (off by default).
pub fn set_r4_guided_pairing_enabled(host: &Host, enabled: bool) {
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    ensure_slot(&mut map, host).feature_override = Some(enabled);
}

/// Whether R4 guided pairing mutations are enabled on `host` (fail-closed / default off).
pub fn is_r4_guided_pairing_enabled(host: &Host) -> bool {
    let override_val = {
        let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
        ensure_slot(&mut map, host).feature_override
    };
    if let Some(enabled) = override_val {
        return enabled;
    }
    std::env::var(R4_GUIDED_PAIRING_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
}

/// Subscribe the local Desktop UI to receive invite secrets (QR codes / Pen join tokens)
/// created by R4-approved `pen.create_phone_invite` and `pen.pair_machine (mode=invite)` calls.
pub fn subscribe_local_ui_invites(host: &Host) -> broadcast::Receiver<LocalUiInviteDelivery> {
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    ensure_slot(&mut map, host).invite_tx.subscribe()
}

pub(crate) fn has_local_ui_invite_listener(host: &Host) -> bool {
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    ensure_slot(&mut map, host).invite_tx.receiver_count() > 0
}

pub(crate) fn deliver_local_ui_invite(host: &Host, delivery: LocalUiInviteDelivery) -> bool {
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    ensure_slot(&mut map, host).invite_tx.send(delivery).is_ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredApprover {
    public_key_b64: String,
    uv_method: UvMethod,
    device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    phone_id: Option<String>,
    enrollment: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredApproversFile {
    approvers: Vec<StoredApprover>,
}

/// Fail-closed approver registry backed by `<data_dir>/mesh/human-approvers.json`.
///
/// Paired phone entries are cross-checked against live `Phones::rows()`, so removing a paired
/// phone immediately revokes its approval key. Keys with no proven enrollment or removed phones
/// return `None` (fail-closed).
pub struct HostApproverKeys {
    path: PathBuf,
    host: WeakHost,
    enrolled: Mutex<HashMap<String, (ApproverKey, Option<String>)>>,
}

impl HostApproverKeys {
    fn load(data_dir: &Path, host: WeakHost) -> Self {
        let path = data_dir.join("mesh").join("human-approvers.json");
        let mut enrolled = HashMap::new();
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
            && let Ok(bytes) = std::fs::read(&path)
            && let Ok(file) = serde_json::from_slice::<StoredApproversFile>(&bytes)
        {
            for item in file.approvers {
                if let Ok(raw) = URL_SAFE_NO_PAD.decode(&item.public_key_b64)
                    && let Ok(public_key) = <[u8; 32]>::try_from(raw)
                {
                    let key_id = approval_key_id(&public_key);
                    enrolled.insert(
                        key_id,
                        (
                            ApproverKey {
                                public_key,
                                uv_method: Some(item.uv_method),
                                device_id: item.device_id,
                                enrollment: item.enrollment,
                            },
                            item.phone_id,
                        ),
                    );
                }
            }
        }
        Self {
            path,
            host,
            enrolled: Mutex::new(enrolled),
        }
    }

    fn persist_locked(
        &self,
        entries: &HashMap<String, (ApproverKey, Option<String>)>,
    ) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut approvers: Vec<StoredApprover> = entries
            .values()
            .filter_map(|(key, phone_id)| {
                let uv_method = key.uv_method?;
                Some(StoredApprover {
                    public_key_b64: URL_SAFE_NO_PAD.encode(key.public_key),
                    uv_method,
                    device_id: key.device_id.clone(),
                    phone_id: phone_id.clone(),
                    enrollment: key.enrollment,
                })
            })
            .collect();
        approvers.sort_by(|a, b| a.public_key_b64.cmp(&b.public_key_b64));
        let bytes = serde_json::to_vec_pretty(&StoredApproversFile { approvers })
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        goat2_host_kit::durable_fs::write_file_atomic(&self.path, &bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn enroll(
        &self,
        public_key: [u8; 32],
        uv_method: UvMethod,
        device_id: String,
        phone_id: Option<String>,
    ) -> std::io::Result<String> {
        let key_id = approval_key_id(&public_key);
        let mut guard = self.enrolled.lock().unwrap_or_else(|p| p.into_inner());
        let enrollment = guard
            .get(&key_id)
            .map_or(1, |(prev, _)| prev.enrollment.saturating_add(1));
        let mut candidate = guard.clone();
        candidate.insert(
            key_id.clone(),
            (
                ApproverKey {
                    public_key,
                    uv_method: Some(uv_method),
                    device_id,
                    enrollment,
                },
                phone_id,
            ),
        );
        // Persist BEFORE publishing into memory so a failed save never leaves a phantom key.
        self.persist_locked(&candidate)?;
        *guard = candidate;
        Ok(key_id)
    }

    pub fn revoke(&self, key_id: &str) -> std::io::Result<bool> {
        let mut guard = self.enrolled.lock().unwrap_or_else(|p| p.into_inner());
        // Fail toward revoking: remove from memory immediately, then persist.
        let removed = guard.remove(key_id).is_some();
        if removed {
            self.persist_locked(&guard)?;
        }
        Ok(removed)
    }
}

impl ApproverKeys for HostApproverKeys {
    fn approver_key(&self, key_id: &str) -> Option<ApproverKey> {
        let (key, phone_id) = self
            .enrolled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key_id)
            .cloned()?;
        // If tied to a paired phone, verify that phone is still paired on this host (fail-closed).
        if let Some(ref pid) = phone_id {
            let host = self.host.upgrade()?;
            let phones = host.mesh_state().phones().get()?;
            if !phones.rows().iter().any(|row| row.id == *pid) {
                return None;
            }
        }
        Some(key)
    }
}

/// Enroll a local desktop 1-click in-app confirmation key on `host`.
pub fn enroll_desktop_in_app_approver(
    host: &Host,
    public_key: [u8; 32],
    device_id: String,
) -> std::io::Result<String> {
    let approvers = {
        let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(&ensure_slot(&mut map, host).approvers)
    };
    approvers.enroll(public_key, UvMethod::InAppConfirmation, device_id, None)
}

/// Enroll a paired phone's 1-click in-app confirmation key on `host` (revoked automatically when
/// `phone_id` leaves `Phones::rows()`).
pub fn enroll_phone_in_app_approver(
    host: &Host,
    public_key: [u8; 32],
    device_id: String,
    phone_id: String,
) -> std::io::Result<String> {
    let approvers = {
        let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(&ensure_slot(&mut map, host).approvers)
    };
    approvers.enroll(
        public_key,
        UvMethod::InAppConfirmation,
        device_id,
        Some(phone_id),
    )
}

/// Revoke an enrolled confirmation key on `host`.
pub fn revoke_approver(host: &Host, key_id: &str) -> std::io::Result<bool> {
    let approvers = {
        let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(&ensure_slot(&mut map, host).approvers)
    };
    approvers.revoke(key_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PenIdentitySeed {
    sign_seed: String,
}

/// Load this host's real Pen Ed25519 signing seed from `<pen_dir>/identity.json`.
/// Fails closed with [ResolveError::PenUnavailable] when missing or unreadable — never falls back
/// to a temporary key that would misrepresent this machine's Pen node ID.
fn load_pen_offer_signer(data_dir: &Path) -> Result<OfferSigner, ResolveError> {
    let pen_dir = goat2_host_peer::pen::pen_node(data_dir).dir;
    let bytes =
        std::fs::read(pen_dir.join("identity.json")).map_err(|_| ResolveError::PenUnavailable)?;
    let id: PenIdentitySeed =
        serde_json::from_slice(&bytes).map_err(|_| ResolveError::PenUnavailable)?;
    let raw = URL_SAFE_NO_PAD
        .decode(id.sign_seed)
        .map_err(|_| ResolveError::PenUnavailable)?;
    let seed = <[u8; 32]>::try_from(raw).map_err(|_| ResolveError::PenUnavailable)?;
    Ok(Arc::new(SeedSigner::new(&seed)))
}

/// Return (or lazily initialize from the host's real Pen identity) the per-host
/// [HumanApprovalGate] for R4 guided pairing. Fails closed if Pen identity is unavailable.
pub(crate) fn gate_for_host(host: &Host) -> Result<Arc<HumanApprovalGate>, ResolveError> {
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    let slot = ensure_slot(&mut map, host);
    if let Some(ref gate) = slot.gate {
        return Ok(Arc::clone(gate));
    }
    let signer = load_pen_offer_signer(&host.options().data_dir)?;
    let approvers: Arc<dyn ApproverKeys> = slot.approvers.clone();
    let gate = Arc::new(HumanApprovalGate::new(
        &host.options().data_dir,
        signer,
        approvers,
        Arc::new(PenPairingPolicy::new(host.downgrade())),
        Arc::new(SystemApprovalClock::new()),
    ));
    slot.gate = Some(Arc::clone(&gate));
    Ok(gate)
}

/// Install a custom [HumanApprovalGate] for `host` in tests (deterministic signer, enrolled
/// approver keys, and controllable clock).
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn install_test_gate(
    host: &Host,
    signer: OfferSigner,
    approvers: Arc<dyn ApproverKeys>,
    clock: Arc<dyn ApprovalClock>,
) -> Arc<HumanApprovalGate> {
    let gate = Arc::new(HumanApprovalGate::new(
        &host.options().data_dir,
        signer,
        approvers,
        Arc::new(PenPairingPolicy::new(host.downgrade())),
        clock,
    ));
    let mut map = state_registry().lock().unwrap_or_else(|p| p.into_inner());
    let slot = ensure_slot(&mut map, host);
    slot.gate = Some(Arc::clone(&gate));
    gate
}

/// Build the authenticated [ApprovalRequester] from the calling thread and run.
pub(crate) async fn build_requester(host: &Host, caller: &Caller) -> ApprovalRequester {
    let machine = WsHost::this_machine(host)
        .map(|m| m.node_id)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "local-host".to_owned());
    let origin = if crate::grants::full_access_person_run(host, caller).await {
        RequestOrigin::PersonStarted
    } else {
        RequestOrigin::Unattended
    };
    ApprovalRequester {
        machine,
        thread_id: caller.thread_id.clone(),
        run_id: caller.run_id.clone(),
        origin,
    }
}

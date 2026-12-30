//! This host's Pen 2 service `goat2` (R-D S14; owner-approved design, 2026-11-30): the server side of real remote
//! links. The host finds its channel's node from its own data folder (`<data dir>/pen`: `~/.goat2/pen` for release,
//! `~/.goat2-dev/pen` for Dev, so a Dev host never touches the release node and a test host with a scratch data
//! folder finds none), watches the node's snapshot, registers `goat2` with a loopback delivery listener (proof
//! before any byte, 64 handshakes, 32 per node, 512 in total) and hands each proved delivery that
//! [PeerAccess::peer_may] allows to the peer router. Members come from the snapshot: one that leaves loses its
//! streams at once; a new mesh or node id starts the service over. No node, or a node in no mesh: nothing is
//! registered, and the host tries again later.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_mesh::pen::DeliveryListener;
#[cfg(test)]
use goat2_mesh::pen::{ServiceKey, listen_deliveries};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::ws::WsOptions;
#[cfg(test)]
use crate::ws::peer::PeerRole;
use crate::ws::peer::{PeerAccess, PeerCapability};
#[cfg(test)]
use crate::ws::phone::PhoneDeliveryClient;
use crate::ws::phone::PhoneGate;

// The service name and this host's Pen channel and node live in goat2-host-peer (PART_HOT Wave 2 W2-boot).
pub use goat2_host_peer::pen::{SERVICE, pen_channel, pen_node, should_supervise};
pub use goat2_host_peer::pen_retry::RaftReconnectPolicy;
use goat2_host_peer::pen_retry::{RETRY, RaftReconnectBackoff, Reopens, next_restart};

/// The longest a run serves on a member list it cannot refresh (its watch ended and is being opened again, or opened
/// and sent nothing): past it the run ends and every stream closes, so a member removed meanwhile keeps no access.
pub(crate) const SNAPSHOT_STALE_LIMIT: Duration = Duration::from_secs(15);

use goat2_host_core::push::{config as push_cfg, credentials as push_creds};
use goat2_host_ports::push::doorbell::{CredentialSource, Relay as PushRelay};

fn push_ctx(data_dir: &Path) -> push_cfg::PenPushContext {
    let n = pen_node(data_dir);
    let relays = goat2_host_mesh::phones::allowed_relays(n.channel);
    push_cfg::PenPushContext::new(
        data_dir,
        n.dir,
        relays,
        n.channel == goat2_mesh::pen::PenChannel::Dev,
    )
}

struct GuardedPenCreds(push_cfg::GuardedPenCredentials);
impl CredentialSource for GuardedPenCreds {
    fn load(&self) -> Result<push_creds::PushCredentials, push_creds::CredError> {
        self.0.load()
    }
}

/// Doorbell push relay route for `server.rs` (default relay enabled only for real hosts).
pub fn push_relay_for_server(data_dir: &Path, allow_default: bool) -> Option<PushRelay> {
    let (cfg, creds) = push_ctx(data_dir).relay_and_creds(allow_default)?;
    Some(PushRelay {
        cfg,
        creds: Arc::new(GuardedPenCreds(creds)),
    })
}

/// Where this machine's phones send push requests: resolved relay and this node's entitlement account.
pub fn push_target(data_dir: &Path) -> Option<goat2_contracts::PhonePushTarget> {
    push_ctx(data_dir).push_target()
}

/// The Pen service name for the replicated Raft control plane (`goat2-raft`).
///
/// Pen service names (`goat2_mesh::pen::valid_service_name`) permit only lowercase ASCII letters,
/// digits, and hyphens (`a-z`, `0-9`, `-`) and forbid dots (`.`), so the logical `goat2.raft`
/// control-plane service registers on Pen as `goat2-raft` (`goat2_control::wire::SERVICE`).
pub const RAFT_SERVICE: &str = crate::control_plane::RAFT_SERVICE;

/// What a run needs to link the other members' cards (R-D S16).
#[derive(Clone)]
pub struct MeshParts {
    pub links: Arc<crate::remote_links::RemoteLinks>,
    pub bindings: Arc<crate::pen_links::Bindings>,
    pub alerts: Arc<crate::pen_links::IdentityAlerts>,
    /// Where the current run's member links live (forget_machine, open_machine, set_machine_interest, host.status read it).
    pub current: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    /// This machine's phones: every registration gets their list (service.clients), R-D phones slice 3b.
    pub phones: Arc<crate::phones::Phones>,
    /// Blocks the secrets that a revoked machine passed on.
    pub secret_intake: Option<Arc<goat2_host_mesh::secret_intake::SecretIntake>>,
    /// Optional fleet wake callback (wired to host scheduler touch so `subscribe_fleet` wakes immediately).
    pub on_change: Option<crate::pen_links::ChangeHook>,
    /// Connections on this network (docs/design/pen-lan-off.md); None leaves Pen's listener alone.
    pub lan: Option<crate::pen_lan::LanParts>,
    /// Optional embedded Raft control plane. When present and active, this Pen service run also
    /// registers [`RAFT_SERVICE`] (`goat2-raft`) and wires peer discovery and outbound dialing.
    pub control_plane: Option<Arc<crate::control_plane::ControlPlaneHandle>>,
    /// Authoritative local drain registry bound onto `PeerAccess` for fail-closed remote dispatch.
    pub drain_registry: Option<Arc<crate::control::machine::MachineDrainRegistry>>,
    /// Fallback local machine device id used when binding `drain_registry` before `host.this_machine()` settles.
    pub local_device_id: Option<String>,
    /// Reconnect backoff policy for `goat2-raft` registration recovery.
    pub raft_reconnect_policy: RaftReconnectPolicy,
    /// Optional host-managed speech service mounted on the paired-phone Pen router.
    pub speech: Option<Arc<crate::speech::SpeechService>>,
    pub devices: Option<Arc<crate::device::DeviceService>>,
    /// Where the Pen supervisor reports the node's problems.
    pub diagnostics: Option<crate::diagnostics::HostDiagnostics>,
}

/// Runs the service until the returned task is aborted (host shutdown).
pub fn spawn(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
) -> tokio::task::JoinHandle<()> {
    spawn_woken(host, data_dir, options, mesh, None, None)
}

/// [spawn], also trying again as soon as wake is notified (the managed Pen turned healthy), and
/// notifying `pen_seen` when a session registers and when it ends.
fn spawn_woken(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    options: WsOptions,
    mesh: MeshParts,
    wake: Option<Arc<tokio::sync::Notify>>,
    pen_seen: Option<Arc<tokio::sync::Notify>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let node = pen_node(&data_dir);
        let mut restart = Duration::ZERO;
        let mut last_channel_mismatch: Option<String> = None;
        loop {
            match node.check_channel() {
                Ok(()) => {
                    last_channel_mismatch = None;
                    if !node.left_mesh() {
                        let started = std::time::Instant::now();
                        let run =
                            session(&host, &node, options.clone(), &mesh, pen_seen.as_ref()).await;
                        if let (Ok(_), Some(seen)) = (&run, &pen_seen) {
                            seen.notify_one();
                        }
                        match run {
                            Ok(reason) => {
                                restart = next_restart(restart, started.elapsed());
                                tracing::info!(
                                    %reason,
                                    wait_ms = restart.as_millis() as u64,
                                    "pen service goat2 ended; starting it again"
                                );
                                tokio::time::sleep(restart).await;
                                continue;
                            }
                            Err(reason) => {
                                tracing::debug!(%reason, "pen service goat2 not running")
                            }
                        }
                    }
                }
                Err(goat2_mesh::pen::NodeError::OtherChannel { dir, found, want }) => {
                    let key = format!("{dir}:{found}:{want}");
                    if last_channel_mismatch.as_deref() != Some(key.as_str()) {
                        tracing::warn!(
                            dir = %dir,
                            found_channel = %found,
                            expected_channel = %want,
                            "pen service goat2 refused: Pen node directory belongs to another channel"
                        );
                        last_channel_mismatch = Some(key);
                    }
                }
                Err(_) => {
                    last_channel_mismatch = None;
                }
            }
            tokio::select! {
                () = tokio::time::sleep(RETRY) => {}
                () = async {
                    match &wake {
                        Some(wake) => wake.notified().await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    })
}

mod raft;
mod session;
mod supervisor;
mod support;

use session::session;
#[cfg(test)]
pub(crate) use session::sync_peer_access_and_paths;
#[cfg(test)]
use supervisor::{
    ManagedPen, fresh_install_settled, lan_spawn_env, spawn_managed_until, spawn_managed_with,
};
pub use supervisor::{spawn_managed, spawn_supervisor, supervisor_config};
pub use support::*;

#[cfg(test)]
mod tests;

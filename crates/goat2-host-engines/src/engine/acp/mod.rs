//! ACP driver wiring: Grok, fx and Antigravity, plus the ACP registry catalog.
//!
//! `goat2-engine-acp` (lane P2-B) owns the drivers. The host supplies what they cannot see: the
//! programs (`GOAT2_GROK_BIN`, `GOAT2_FX_BIN`, `GOAT2_ANTIGRAVITY_BIN`), GOAT 2's own Antigravity
//! profile under the data dir, an attachment's saved file in the thread folder and GOAT's stdio MCP
//! bridge (`goat2-acp-mcp-bridge` beside the `goat2-host` executable, where lane G bundles it in
//! `Contents/Resources/bin`, or `GOAT2_ACP_MCP_BRIDGE`; found by the driver's
//! `McpBridgeCommand::locate` when a factory is built). Registry agents (v1 driver `acpRegistry`)
//! come from one [RegistrySource]: the catalog (search, prepare), the runtime coordinator (URL
//! sign-ins waiting for consent) and one factory per agent id, resolved through
//! [registry_agent_factory] when an instance of that agent first probes or starts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use async_trait::async_trait;
use goat2_contracts::{EngineItemLocator, TurnItem};
use goat2_contracts::{
    ProviderAuthMethod, ProviderAuthPhase, ProviderAuthState, ProviderCapabilities,
    ProviderProbeResult, ProviderSetup, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityAuthResolver, AntigravityInstallation, AntigravityLaunch,
    RUNTIME_PROGRAM,
};
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityProfile, browser_command,
    instance_directories,
};
use goat2_engine_acp::agents::aside::Aside;
use goat2_engine_acp::agents::fx::Fx;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::GrokAuth;
#[cfg(test)]
use goat2_engine_acp::agents::grok_slots::GrokAuthSlot;
use goat2_engine_acp::agents::grok_slots::{GrokSlotConfig, GrokSlotResolver};
use goat2_engine_acp::agents::skill_access::WorkspaceTrust;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::{managed_directory, resolve_antigravity_runtime};
use goat2_engine_acp::probe::minimax::{
    MiniMaxCodeQuotaReader, QuotaHttp, QuotaReading, ReqwestQuotaHttp, UsageLimits,
};
use goat2_engine_acp::probe::registry::{
    Inspection as ProbeInspection, ProbeAuthMethod, RegistryStatus, checked_registry_snapshot,
};
use goat2_engine_acp::probe::support::{resolve_executable, resolve_provider_probe_timeout};
use goat2_engine_acp::registry::auth_state::{ConfirmedSignIn, binding};
use goat2_engine_acp::registry::catalog::{Inspection, LaunchKind};
use goat2_engine_acp::registry::contracts::{
    AcpRegistryAcceptUrlAuthInput, AcpRegistryListSessionsResult, AcpRegistryPrepareInput,
    AcpRegistrySearchInput, Contract,
};
use goat2_engine_acp::registry::coordinator::RuntimeCoordinator;
use goat2_engine_acp::registry::index::cache::{HttpsFetch, RegistryFetch};
use goat2_engine_acp::registry::local_presets::LocalPreset;
use goat2_engine_acp::registry::runtime_temp::RuntimeTempLease;
use goat2_engine_acp::registry::session_list;
use goat2_engine_acp::registry::session_pages::SessionPageStore;
use goat2_engine_acp::registry::settings::{DistributionPreference, Source};
use goat2_engine_acp::registry::{
    AcpRegistryCatalog, ArchiveDownload, CatalogOptions, HostContext, HttpsDownload,
    RegistryAgentFlavor, RegistryError, RegistrySettings,
};
use goat2_engine_acp::sign_in::{self, SignInFlows};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AttachmentResolver, LaunchCommand};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, EngineInput, EngineSession, LaunchSpec,
    ProviderTarget, RequestAnswer, SendGate, SessionSpec, SteerResult, TurnSettings,
    TurnStartResult,
};

/// v1 ProviderDriverKind slugs, as each flavor names its driver.
pub const GROK: &str = "grok";
pub const FX: &str = "fx";
pub const ASIDE: &str = "aside";
pub const ANTIGRAVITY: &str = "antigravity";
/// v1 `ProviderDriverKind` of every registry agent; the instance's `acpAgentId` names the agent.
pub const ACP_REGISTRY: &str = "acpRegistry";

mod builtin;
mod registry;
mod registry_engine;
mod session;
#[cfg(test)]
mod tests;

pub use builtin::*;
pub use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason;
pub use goat2_engine_acp::registry::session_list::ListSessionsError;
pub use goat2_engine_acp::registry::session_pages::SessionPageError;
pub use registry::*;
pub use registry_engine::*;
use session::*;

/// Locate the bundled `goat2-acp-mcp-bridge` executable for lazy stdio MCP wrapping.
pub fn locate_mcp_bridge() -> Option<PathBuf> {
    goat2_engine_acp::McpBridgeCommand::locate().map(|b| b.program)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every ACP factory the host builds: the flavor, its probe settings and the attachment lookup
/// (only saved `blobs/<name>` files of the thread). `AcpEngineFactory::new` locates the MCP bridge.
fn host_factory(
    data_dir: &Path,
    flavor: Arc<dyn AcpFlavor>,
    probe: ProbeConfig,
) -> AcpEngineFactory {
    AcpEngineFactory::new(flavor)
        .with_attachment_resolver(attachment_resolver(data_dir))
        .with_threads_dir(data_dir.join("threads"))
        .with_request_journals(data_dir.join("caches").join("acp-requests"))
        .with_probe_config(probe)
}

fn attachment_resolver(data_dir: &Path) -> AttachmentResolver {
    let threads = data_dir.join("threads");
    Arc::new(move |thread_id, attachment| {
        super::codex::attachment_path(&threads, thread_id, attachment)
    })
}

/// Skills of a workspace the person marked as untrusted are not offered (the host's workspace policy).
fn workspace_trust() -> WorkspaceTrust {
    WorkspaceTrust::new(|path| !goat2_host_kit::workspace_policy::for_path(path).untrusted_project)
}

/// The host's environment as the driver's lookups read it (names and values that are UTF-8).
fn host_environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// v1 suppresses Antigravity's browser during sign-in with a Node helper that prints the URL for
/// GOAT (antigravityAuthSupport.ts:382-396, there Electron-as-Node). GOAT 2's host is not Node:
/// `node` on the host's PATH runs the helper. Without it the variable is empty and the runtime opens
/// the sign-in page in the system browser itself.
fn sign_in_browser_command(env: &BTreeMap<String, String>) -> String {
    resolve_executable(Path::new("node"), None, env)
        .and_then(|node| browser_command(&node.to_string_lossy(), cfg!(windows)).ok())
        .unwrap_or_default()
}

/// Created private before a runtime writes credentials into it; a failure only loses the mode
/// here (the profile preparation reports a folder it cannot create).
fn private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(dir);
}

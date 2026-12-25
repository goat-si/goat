//! Artifact links (GOAT Artifacts P2, `docs/design/artifacts-publish.md`): what a person may do with
//! them, and what a guest reads.
//!
//! The snapshot store ([goat2_host_assets::artifact_snapshot::published]) is the only registry. A
//! guest reads the reviewed, redacted copy, and only while its link holds, it is not revoked, it has
//! not run out and its artifact still exists: all of it is asked again at every read. Every other
//! answer is the same 404. Guests get a listener of their own ([listener]); the host's routes are not
//! on it.

pub mod listener;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::{
    ARTIFACT_MAX_LIVE_SHARES, ArtifactErrorCode, ArtifactId, ArtifactKind, ArtifactShareAction,
    ArtifactShareFinding, ArtifactShareFindingKind, ArtifactShareLink, ArtifactShareReach,
    ArtifactShareReview, ArtifactSharesValue, ArtifactSnapshotErrorCode, PublishedSnapshotId,
    PublishedSnapshotRecord,
};
use goat2_host_assets::artifact_render::guest_document;
use goat2_host_assets::artifact_snapshot::SnapshotError;
use goat2_host_assets::artifact_snapshot::keys::PublishRootKey;
use goat2_host_assets::artifact_snapshot::published::{
    Clock, FindingKind, OwnerReview, PublishGate, PublishRequest, PublishedSnapshotStore,
};
use goat2_host_store::artifacts::{ArtifactContent, ArtifactStore, ArtifactStoreError};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use super::artifact_links::ArtifactLinkSigner;
use crate::secrets::approval_values::ApprovalValues;
use crate::secrets::store::SecretStore;

/// The address the guest listener uses instead of a loopback port of its own (`ip:port`).
pub const SHARE_LISTEN_ENV: &str = "GOAT2_ARTIFACT_SHARE_LISTEN_ADDR";
/// Shortest life of a link.
pub const MIN_SHARE_TTL_MS: u64 = 60 * 1000;
/// How long a guest's page may take to open the frame it was told about.
const TICKET_TTL_MS: u64 = 5 * 60 * 1000;
/// How often a listener whose address was taken tries again.
const LISTEN_AGAIN: Duration = Duration::from_secs(15);
const ROOT_SECRET_NAME: &str = "artifact-publish-root";
const PORT_FILE: &str = "listener.json";

/// Why a share action was refused: a stable code and a sentence without any value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRefusal {
    pub code: String,
    pub detail: &'static str,
}

fn refusal(code: &str, detail: &'static str) -> ShareRefusal {
    ShareRefusal {
        code: code.into(),
        detail,
    }
}

impl From<SnapshotError> for ShareRefusal {
    fn from(e: SnapshotError) -> Self {
        refusal(e.code.as_str(), e.detail)
    }
}

impl From<ArtifactStoreError> for ShareRefusal {
    fn from(e: ArtifactStoreError) -> Self {
        refusal(e.code.as_str(), e.detail)
    }
}

/// How links are reached.
#[derive(Debug, Clone, Default)]
pub struct ShareAddress {
    /// The owner's public address in front of the listener.
    pub public: PublishGate,
    /// Where the listener listens; none is a loopback port it keeps. Every interface (`0.0.0.0`) is
    /// used only with a public address: a link has to name one address.
    pub listen: Option<SocketAddr>,
}

impl ShareAddress {
    /// From the environment. A value that does not parse is logged without it and counts as unset.
    pub fn from_env() -> Self {
        let public = PublishGate::from_env().unwrap_or_else(|_| {
            tracing::warn!("the public address of artifact links is not an https URL; not used");
            PublishGate::default()
        });
        let listen = std::env::var(SHARE_LISTEN_ENV).ok().and_then(|raw| {
            let parsed = raw.trim().parse().ok();
            if parsed.is_none() {
                tracing::warn!("the listen address of artifact links is not ip:port; not used");
            }
            parsed
        });
        Self { public, listen }
    }
}

#[derive(Serialize, Deserialize)]
struct KeptPort {
    port: u16,
}

struct Ticket {
    snapshot: PublishedSnapshotId,
    expires_at_ms: u64,
}

/// What a guest reads. It has no id, hash, path or machine in it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestCopy {
    pub title: String,
    pub kind: ArtifactKind,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    /// The text of a kind that is read as text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Names the frame of a kind that is drawn, for a few minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
}

/// Why a guest reads nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestMiss {
    /// No such copy, whatever the cause.
    Gone,
    /// The copy could not be read now.
    Busy,
}

/// The links of this machine's artifacts.
pub struct ArtifactShares {
    dir: PathBuf,
    snapshots: PublishedSnapshotStore,
    artifacts: ArtifactStore,
    signer: ArtifactLinkSigner,
    address: ShareAddress,
    clock: Clock,
    tickets: Mutex<HashMap<String, Ticket>>,
    /// The address the listener is bound to, once it is.
    bound: Mutex<Option<SocketAddr>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl ArtifactShares {
    /// Opens the links kept in `dir`. Fails when the keys or the folder cannot be read or made.
    pub fn open(
        dir: &Path,
        secrets: &dyn SecretStore,
        artifacts: ArtifactStore,
        approved: Arc<ApprovalValues>,
        mut address: ShareAddress,
        clock: Clock,
    ) -> Result<Self, ShareRefusal> {
        let everywhere = address.listen.is_some_and(|a| a.ip().is_unspecified());
        if everywhere && !address.public.is_configured() {
            tracing::warn!("links need a public address to listen on every interface; not used");
            address.listen = None;
        }
        let no_key = || refusal("internal", "the keys of artifact links are not available");
        let root = zeroize::Zeroizing::new(
            secrets
                .get_or_create_random(ROOT_SECRET_NAME, 32)
                .map_err(|_| no_key())?,
        );
        let root = <[u8; 32]>::try_from(root.as_slice()).map_err(|_| no_key())?;
        let signer = ArtifactLinkSigner::from_secret_store(secrets).ok_or_else(no_key)?;
        let signing = PublishRootKey::from_bytes(root).signing_key();
        let snapshots = PublishedSnapshotStore::open(dir, signing, clock.clone())?.with_redactor(
            // Approved secrets, the shared rules, and approved secrets once more: a rule's mark can
            // join two pieces, as in the thread links.
            Arc::new(move |text| {
                let _publication = approved.publication();
                let known = approved.redact(text);
                approved.redact(&goat2_secret_redaction::redact_text(&known))
            }),
        );
        Ok(Self {
            dir: dir.to_path_buf(),
            snapshots,
            artifacts,
            signer,
            address,
            clock,
            tickets: Mutex::default(),
            bound: Mutex::default(),
        })
    }

    /// Runs one action of a person (blocking). For `create` and `revoke` the caller holds the host's
    /// artifact write order, so a delete cannot slip between reading the artifact and keeping its copy.
    /// `track` takes the listener's task when this action starts it.
    pub fn run(
        self: &Arc<Self>,
        artifact: &ArtifactId,
        action: ArtifactShareAction,
        track: impl Fn(JoinHandle<()>),
    ) -> Result<ArtifactSharesValue, ShareRefusal> {
        let (mut review, mut created) = (None, None);
        match action {
            ArtifactShareAction::List {} => {}
            ArtifactShareAction::Review { version } => {
                review = Some(self.review(&self.artifacts.read(artifact, Some(version))?));
            }
            ArtifactShareAction::Create {
                version,
                review_sha256,
                ttl_ms,
            } => {
                let content = self.artifacts.read(artifact, Some(version))?;
                if ttl_ms < MIN_SHARE_TTL_MS {
                    return Err(refusal("invalid_request", "a link lives at least a minute"));
                }
                let live = self.snapshots.live()?;
                if live.len() >= ARTIFACT_MAX_LIVE_SHARES {
                    return Err(refusal("share_limit", "this machine has 200 live links"));
                }
                // Before the copy is kept: a link nobody can open is worse than none.
                self.listen(live.is_empty(), &track)?;
                let record = self.snapshots.create(PublishRequest {
                    artifact: &content.artifact,
                    version: &content.version,
                    text: &content.text,
                    review: Some(&OwnerReview { review_sha256 }),
                    ttl_ms,
                })?;
                created = Some(record.snapshot_id);
            }
            ArtifactShareAction::Revoke { snapshot_id } => {
                let mut live = self.snapshots.live()?.into_iter();
                // A link that already ended stays ended; another artifact's is not touched.
                if live.any(|r| r.snapshot_id == snapshot_id && &r.artifact_id == artifact) {
                    self.snapshots.revoke(&snapshot_id)?;
                }
            }
        }
        let live = self.snapshots.live()?;
        // The program that held the address may be gone.
        let listening = !live.is_empty() && self.listen(false, &track).is_ok();
        let mut shares = Vec::new();
        for record in live.iter().filter(|r| &r.artifact_id == artifact) {
            shares.push(self.link(record)?);
        }
        Ok(ArtifactSharesValue {
            shares,
            reach: self.reach(),
            listening,
            review,
            created,
        })
    }

    fn review(&self, content: &ArtifactContent) -> ArtifactShareReview {
        let scan = self.snapshots.scan(&content.artifact.title, &content.text);
        ArtifactShareReview {
            version: content.version.version,
            review_sha256: scan.review_sha256,
            findings: scan
                .findings
                .iter()
                .map(|f| ArtifactShareFinding {
                    line: f.line,
                    kind: match f.kind {
                        FindingKind::Secret => ArtifactShareFindingKind::Secret,
                        FindingKind::LocalPath => ArtifactShareFindingKind::LocalPath,
                    },
                })
                .collect(),
            shared_title: scan.published_title,
            shared_text: (scan.published_text != content.text).then_some(scan.published_text),
            blocked: content
                .artifact
                .capabilities
                .ai
                .then_some(ArtifactSnapshotErrorCode::CapabilityNotPublishable),
        }
    }

    fn link(&self, record: &PublishedSnapshotRecord) -> Result<ArtifactShareLink, ShareRefusal> {
        let token = self
            .signer
            .sign(record)
            .ok_or_else(|| refusal("internal", "the link could not be signed"))?;
        Ok(ArtifactShareLink {
            snapshot_id: record.snapshot_id.clone(),
            version: record.version,
            title: record.title.clone(),
            redactions: record.redactions,
            created_at_ms: record.created_at_ms,
            expires_at_ms: record.expires_at_ms,
            url: format!("{}{}#{token}", self.base_url(), listener::PAGE_ROUTE),
        })
    }

    /// Ends every link of an artifact that is gone. The reads check that the artifact exists, so a
    /// failure here leaves a copy on disk and no way to it.
    pub fn end_for(&self, artifact: &ArtifactId) {
        if let Err(e) = self.snapshots.revoke_artifact(artifact) {
            tracing::warn!(
                code = e.code.as_str(),
                "links of a deleted artifact were not ended"
            );
        }
    }

    fn reach(&self) -> ArtifactShareReach {
        if self.address.public.is_configured() {
            return ArtifactShareReach::Public;
        }
        match self.address.listen {
            Some(addr) if !addr.ip().is_loopback() => ArtifactShareReach::Network,
            _ => ArtifactShareReach::ThisMachine,
        }
    }

    fn base_url(&self) -> String {
        if let Ok(public) = self.address.public.target() {
            return public.url().as_str().trim_end_matches('/').to_owned();
        }
        let addr = (*lock(&self.bound))
            .or(self.address.listen)
            .unwrap_or_else(|| loopback(self.kept_port().unwrap_or(0)));
        format!("http://{addr}")
    }

    fn kept_port(&self) -> Option<u16> {
        let bytes = std::fs::read(self.dir.join(PORT_FILE)).ok()?;
        serde_json::from_slice::<KeptPort>(&bytes)
            .ok()
            .map(|kept| kept.port)
    }

    /// Host start: ends the links whose artifact went while the host was down, and starts the listener
    /// if a link is live, as soon as its address is free.
    pub fn start(self: &Arc<Self>, track: impl Fn(JoinHandle<()>)) {
        let live = match self.snapshots.live() {
            Ok(live) => live,
            Err(e) => {
                tracing::warn!(code = e.code.as_str(), "artifact links are not available");
                return;
            }
        };
        let mut left = false;
        for record in live {
            match self.artifacts.get(&record.artifact_id) {
                Err(e) if e.code == ArtifactErrorCode::NotFound => {
                    let _ = self.snapshots.revoke(&record.snapshot_id);
                }
                _ => left = true,
            }
        }
        if left && let Err(e) = self.listen(false, &track) {
            tracing::warn!(code = e.code, "artifact links cannot be opened yet");
            track(tokio::spawn(self.clone().listen_later()));
        }
    }

    /// Serves the listener once its address is free, unless an action did so first or no link is left.
    async fn listen_later(self: Arc<Self>) {
        loop {
            tokio::time::sleep(LISTEN_AGAIN).await;
            let shares = self.clone();
            let live = tokio::task::spawn_blocking(move || shares.snapshots.live()).await;
            if matches!(live, Ok(Ok(live)) if live.is_empty()) {
                return;
            }
            match self.bind(false) {
                Ok(Some(listener)) => return listener::serve(listener, self.clone()).await,
                Ok(None) => return,
                Err(_) => {}
            }
        }
    }

    /// Binds and serves the listener unless it already runs.
    fn listen(
        self: &Arc<Self>,
        may_move: bool,
        track: &impl Fn(JoinHandle<()>),
    ) -> Result<(), ShareRefusal> {
        if let Some(listener) = self.bind(may_move)? {
            track(tokio::spawn(listener::serve(listener, self.clone())));
        }
        Ok(())
    }

    /// Binds the listener; none when it is bound already. Links name the port, so it is kept for as
    /// long as one is live: when another program has taken it then, that is an error, not a new port.
    fn bind(&self, may_move: bool) -> Result<Option<tokio::net::TcpListener>, ShareRefusal> {
        let mut bound = lock(&self.bound);
        if bound.is_some() {
            return Ok(None);
        }
        let in_use = |_| {
            refusal(
                "share_address_in_use",
                "another program uses the address of this machine's links",
            )
        };
        let listener = match (self.address.listen, self.kept_port()) {
            (Some(addr), _) => listener::bind(addr).map_err(in_use)?,
            (None, Some(port)) => match listener::bind(loopback(port)) {
                Err(_) if may_move => listener::bind(loopback(0)).map_err(in_use)?,
                kept => kept.map_err(in_use)?,
            },
            (None, None) => listener::bind(loopback(0)).map_err(in_use)?,
        };
        let addr = listener.local_addr().map_err(in_use)?;
        if self.address.listen.is_none() {
            let not_kept = |_| refusal("io_error", "the address of the links could not be kept");
            let kept = serde_json::to_vec(&KeptPort { port: addr.port() })
                .map_err(|_| refusal("internal", "encode"))?;
            std::fs::write(self.dir.join(PORT_FILE), kept).map_err(not_kept)?;
        }
        *bound = Some(addr);
        Ok(Some(listener))
    }

    /// The live copy of a snapshot whose artifact still exists.
    fn live_copy(
        &self,
        id: &PublishedSnapshotId,
    ) -> Result<(PublishedSnapshotRecord, String), GuestMiss> {
        let (record, text) = self.snapshots.serve(id).map_err(|e| match e.code {
            ArtifactSnapshotErrorCode::IoError
            | ArtifactSnapshotErrorCode::RevocationUnavailable => GuestMiss::Busy,
            _ => GuestMiss::Gone,
        })?;
        match self.artifacts.get(&record.artifact_id) {
            Ok(_) => Ok((record, text)),
            Err(e) if e.code == ArtifactErrorCode::NotFound => {
                let _ = self.snapshots.revoke(id);
                Err(GuestMiss::Gone)
            }
            Err(_) => Err(GuestMiss::Busy),
        }
    }

    /// What the guest with `link` reads (blocking).
    pub fn open_link(&self, link: &str) -> Result<GuestCopy, GuestMiss> {
        let now = (self.clock)();
        let snapshot = self.signer.verify(link, now).ok_or(GuestMiss::Gone)?;
        let (record, text) = self.live_copy(&snapshot)?;
        let framed = matches!(record.kind, ArtifactKind::Html | ArtifactKind::Svg);
        let view = framed.then(|| {
            let ticket = rand::random::<[u8; 32]>()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let mut tickets = lock(&self.tickets);
            // A copy has one ticket, renewed at half its life: reading one link often holds no more
            // than reading it once, and never ends another guest's.
            tickets.retain(|_, t| t.expires_at_ms > now);
            let held = tickets.iter().find(|(_, t)| {
                t.snapshot == record.snapshot_id && t.expires_at_ms - now > TICKET_TTL_MS / 2
            });
            if let Some((held, _)) = held {
                return held.clone();
            }
            tickets.insert(
                ticket.clone(),
                Ticket {
                    snapshot: record.snapshot_id.clone(),
                    expires_at_ms: now + TICKET_TTL_MS,
                },
            );
            ticket
        });
        Ok(GuestCopy {
            title: record.title,
            kind: record.kind,
            created_at_ms: record.created_at_ms,
            expires_at_ms: record.expires_at_ms,
            text: (!framed).then_some(text),
            view,
        })
    }

    /// The document of the frame a guest's page was told about (blocking).
    pub fn open_view(&self, ticket: &str) -> Result<String, GuestMiss> {
        let now = (self.clock)();
        let snapshot = lock(&self.tickets)
            .get(ticket)
            .filter(|t| t.expires_at_ms > now)
            .map(|t| t.snapshot.clone())
            .ok_or(GuestMiss::Gone)?;
        let (record, text) = self.live_copy(&snapshot)?;
        guest_document(&record.kind, &text).ok_or(GuestMiss::Gone)
    }
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

#[cfg(test)]
#[path = "artifact_shares/tests.rs"]
mod tests;

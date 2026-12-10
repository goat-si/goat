//! Rendered durable artifacts (GOAT Artifacts P1-C, `docs/design/artifacts-p1c.md` sections 3 and 4):
//! frame URLs `/api/artifacts/render/{renderToken}/index.html` with the frame response policy, and the
//! `window.goat.storage` bridge `POST /api/artifacts/storage/{op}` behind host-minted bridge handles.
//!
//! Separate from `/api/assets/` on purpose: that route answers CORS `*` for the Files viewer's
//! reads, while a frame is a navigation and gets no CORS header at all, and the storage route
//! answers only the exact shell origin its handle was minted for.
//!
//! GOAT 1 has no durable artifacts, frame bridge or artifact storage, so this is new; the frame CSP
//! is [crate::assets::HTML_CSP] (Part 12 Visualize) with `frame-ancestors` added.

pub mod remote;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    ARTIFACT_RENDER_ROUTE, ARTIFACT_RENDER_TTL_MS, ARTIFACT_STORAGE_ROUTE, ArtifactId,
    ArtifactKind, ArtifactRender, ArtifactRenderCapabilities, ArtifactRenderShell,
    ArtifactShellKind, ArtifactVersionId,
};
use goat2_host_kit::http_guard::{DEFAULT_DEV_ORIGINS, DESKTOP_RENDERER_ORIGINS};
use goat2_host_store::artifacts::kv::{KvError, KvErrorCode};
use goat2_host_store::artifacts::{ArtifactStore, ArtifactStoreError, KvRefusal};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::assets::HTML_CSP;

/// The one file name a render URL serves.
pub const RENDER_SLUG: &str = "index.html";
/// Hosted web shells (`apps/web/public/_headers` serves them with `frame-ancestors 'none'`).
pub const HOSTED_SHELL_ORIGINS: &[&str] =
    &["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"];
/// Every powerful feature denied to a frame.
pub const FRAME_PERMISSIONS_POLICY: &str = "accelerometer=(), autoplay=(), bluetooth=(), camera=(), clipboard-read=(), clipboard-write=(), display-capture=(), encrypted-media=(), fullscreen=(), gamepad=(), geolocation=(), gyroscope=(), hid=(), idle-detection=(), local-fonts=(), magnetometer=(), microphone=(), midi=(), payment=(), picture-in-picture=(), publickey-credentials-create=(), publickey-credentials-get=(), screen-wake-lock=(), serial=(), storage-access=(), usb=(), web-share=(), window-management=(), xr-spatial-tracking=()";
/// Render claims kept at once; the oldest go first when full.
const MAX_CLAIMS: usize = 1024;
/// Bridge handles kept at once; the oldest go first when full.
const MAX_HANDLES: usize = 1024;
/// Bytes of verified remote text (C3) kept in render claims at once; the oldest such claims go
/// first when a new one would pass it.
pub const MAX_VERIFIED_BYTES: usize = 64 * 1024 * 1024;
/// Largest storage request body (a 256 KiB value, JSON-escaped, fits).
pub const MAX_STORAGE_BODY: usize = 2 * 1024 * 1024;

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    })
}

/// The UI connection that opened a render: its handles stop working once it is gone.
#[derive(Clone, Debug)]
pub struct OwnerSession {
    pub conn_id: u64,
    pub alive: Arc<AtomicBool>,
}

impl OwnerSession {
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

/// Who may embed a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameAncestor {
    /// Exactly this shell origin.
    Origin(String),
    /// Nobody (the frame is loaded top-level, as the mobile WebView does).
    None,
}

impl FrameAncestor {
    pub fn directive(&self) -> String {
        match self {
            Self::Origin(origin) => format!("frame-ancestors {origin}"),
            Self::None => "frame-ancestors 'none'".to_owned(),
        }
    }

    fn origin(&self) -> Option<&str> {
        match self {
            Self::Origin(origin) => Some(origin),
            Self::None => None,
        }
    }
}

/// Why a render or a storage call was refused (value-free).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    #[error("the shell origin is not allowed")]
    InvalidShell,
    #[error("this artifact kind is not rendered in a frame")]
    NotRenderable,
    #[error("artifact not found")]
    NotFound,
    #[error("artifact store: {0}")]
    Store(ArtifactStoreError),
}

impl From<ArtifactStoreError> for RenderError {
    fn from(e: ArtifactStoreError) -> Self {
        if e.code == goat2_contracts::ArtifactErrorCode::NotFound {
            Self::NotFound
        } else {
            Self::Store(e)
        }
    }
}

/// The frame ancestor a shell gets: its exact origin when that origin is one GOAT's shells run
/// under for its kind (the Vite dev origins only when the host allows dev origins), `'none'` for
/// the mobile WebView, which loads the frame top-level.
pub fn shell_ancestor(
    shell: &ArtifactRenderShell,
    allow_dev_origins: bool,
) -> Result<FrameAncestor, RenderError> {
    let origin = shell.origin.as_deref();
    let allowed = |list: &[&str], o: &str| list.contains(&o);
    match (&shell.kind, origin) {
        (ArtifactShellKind::Desktop, Some(o)) if allowed(DESKTOP_RENDERER_ORIGINS, o) => {
            Ok(FrameAncestor::Origin(o.to_owned()))
        }
        (ArtifactShellKind::Web, Some(o))
            if allowed(HOSTED_SHELL_ORIGINS, o)
                || (allow_dev_origins && allowed(DEFAULT_DEV_ORIGINS, o)) =>
        {
            Ok(FrameAncestor::Origin(o.to_owned()))
        }
        (ArtifactShellKind::Mobile, None) => Ok(FrameAncestor::None),
        _ => Err(RenderError::InvalidShell),
    }
}

/// Whether `origin` is a shell origin this host serves storage calls to (CORS preflight).
fn is_shell_origin(origin: &str, allow_dev_origins: bool) -> bool {
    DESKTOP_RENDERER_ORIGINS.contains(&origin)
        || HOSTED_SHELL_ORIGINS.contains(&origin)
        || (allow_dev_origins && DEFAULT_DEV_ORIGINS.contains(&origin))
}

/// The frame CSP: the Visualize sandbox policy plus who may embed it.
pub fn frame_csp(ancestor: &FrameAncestor) -> String {
    format!("{HTML_CSP}; {}", ancestor.directive())
}

/// Every header of a served frame (no CORS header: a frame is a navigation).
pub fn frame_headers(ancestor: &FrameAncestor) -> Vec<(&'static str, String)> {
    vec![
        ("content-type", "text/html; charset=utf-8".to_owned()),
        ("content-security-policy", frame_csp(ancestor)),
        ("permissions-policy", FRAME_PERMISSIONS_POLICY.to_owned()),
        ("referrer-policy", "no-referrer".to_owned()),
        ("x-robots-tag", "noindex, nofollow, noarchive".to_owned()),
        ("x-content-type-options", "nosniff".to_owned()),
        ("cache-control", "no-store".to_owned()),
    ]
}

/// Zero-exfil runtime lockdown script prepended to every rendered artifact HTML document ahead of
/// author code. Neutralizes WebRTC, Workers, WebSocket, EventSource, sendBeacon, serviceWorker,
/// mediaDevices, window.open, and network fetch/XHR egress while keeping inline data:/blob: and
/// MessageChannel/postMessage storage bridges intact. Idempotent via `__goatSandboxEgressLocked`.
pub fn egress_lockdown_bootstrap() -> &'static str {
    concat!(
        "<script>(function(){\"use strict\";",
        "var d=Object.getOwnPropertyDescriptor(window,\"__goatSandboxEgressLocked\");if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;",
        "var def=Object.defineProperty,refApply=Reflect.apply;",
        "function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}",
        "lock(window,\"__goatSandboxEgressLocked\",true);",
        "function isBlockedUrl(raw){var s=String(raw==null?\"\":raw).replace(/[\\u0000-\\u0020]+/g,\"\").toLowerCase();return s.indexOf(\"//\")===0||/^(?:https?:|wss?:)/.test(s);}",
        "var blockedGlobals=[\"RTCPeerConnection\",\"webkitRTCPeerConnection\",\"mozRTCPeerConnection\",\"RTCDataChannel\",\"Worker\",\"SharedWorker\",\"WebSocket\",\"EventSource\"];",
        "for(var i=0;i<blockedGlobals.length;i++){lock(window,blockedGlobals[i],undefined);}",
        "lock(window,\"open\",function(){return null;});",
        "if(typeof navigator!==\"undefined\"&&navigator){lock(navigator,\"serviceWorker\",undefined);lock(navigator,\"mediaDevices\",undefined);lock(navigator,\"sendBeacon\",function(){return false;});}",
        "if(typeof window.fetch===\"function\"){var origFetch=window.fetch;lock(window,\"fetch\",function(input,init){var u=typeof input===\"string\"?input:(input&&typeof input===\"object\"&&\"url\" in input?input.url:String(input));if(isBlockedUrl(u)){return Promise.reject(new TypeError(\"Sandbox network egress blocked\"));}return refApply(origFetch,this,[input,init]);});}",
        "if(typeof window.XMLHttpRequest===\"function\"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open===\"function\"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,\"open\",function(method,url){if(isBlockedUrl(url)){throw new TypeError(\"Sandbox network egress blocked\");}return refApply(origOpen,this,arguments);});}",
        "})();</script>"
    )
}

/// The `window.goat.storage` bootstrap put at the start of a frame whose handle grants storage.
/// It runs before any of the artifact's own script: it makes one `MessageChannel`, keeps one end
/// and sends the other to its parent at the exact shell origin with its hello, so the port belongs
/// to this document only (a document the frame navigates to later cannot reach it). The frame never
/// sees the bridge handle; the shell adds it. Protocol (P1-D implements the shell side):
/// frame -> parent `{type: "goat.bridge.hello", bridges: ["storage"]}` with the port; frame ->
/// port `{type: "goat.storage", id, op, args}`; port -> frame `{id, ok, value?, code?}`. The
/// shell takes only the first hello of a frame, before its first load, from that frame's window.
pub fn storage_bootstrap(shell_origin: &str) -> String {
    let origin = serde_json::to_string(shell_origin).unwrap_or_else(|_| "\"\"".into());
    let origin = origin.replace('<', "\\u003c").replace('>', "\\u003e");
    format!(
        "<script>(function(){{\"use strict\";var shell={origin};var seq=0,pending=new Map(),port=null;\
function settle(m){{var p=pending.get(m.id);if(!p)return;pending.delete(m.id);if(m.ok)p.resolve(m.value);else p.reject(new Error(typeof m.code===\"string\"?m.code:\"storage_failed\"));}}\
try{{var ch=new MessageChannel();port=ch.port1;port.onmessage=function(ev){{var m=ev.data;if(m&&typeof m.id===\"number\")settle(m);}};window.parent.postMessage({{type:\"goat.bridge.hello\",bridges:[\"storage\"]}},shell,[ch.port2]);}}catch(_){{port=null;}}\
function call(op,args){{return new Promise(function(resolve,reject){{if(!port){{reject(new Error(\"storage_unavailable\"));return;}}var id=++seq;pending.set(id,{{resolve:resolve,reject:reject}});port.postMessage({{type:\"goat.storage\",id:id,op:op,args:args}});}});}}\
var storage=Object.freeze({{get:function(k){{return call(\"get\",{{key:String(k)}});}},set:function(k,v){{return call(\"set\",{{key:String(k),value:String(v)}});}},delete:function(k){{return call(\"delete\",{{key:String(k)}});}},keys:function(){{return call(\"keys\",{{}});}}}});\
var goat=window.goat||{{}};try{{Object.defineProperty(goat,\"storage\",{{value:storage,enumerable:true}});}}catch(_){{}}window.goat=goat;}})();</script>"
    )
}

/// `html` with `script` at its very start, or right after a leading `<!doctype ...>` so the
/// document keeps its standards mode.
fn with_bootstrap(html: &str, script: &str) -> String {
    let trimmed = html.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let lead = html.len() - trimmed.len();
    let doctype_end = trimmed
        .get(..9)
        .filter(|head| head.eq_ignore_ascii_case("<!doctype"))
        .and_then(|_| trimmed.find('>'))
        .map(|end| lead + end + 1);
    let at = doctype_end.unwrap_or(0);
    let mut out = String::with_capacity(html.len() + script.len());
    out.push_str(&html[..at]);
    out.push_str(script);
    out.push_str(&html[at..]);
    out
}

#[derive(Clone)]
enum Source {
    /// A version of this host's store, read again at every serve.
    Local { version: u32 },
    /// Text another machine served and this host verified against its SHA-256 (C3).
    Verified { text: Arc<str> },
}

#[derive(Clone)]
struct Claim {
    artifact_id: ArtifactId,
    version_id: ArtifactVersionId,
    ancestor: FrameAncestor,
    conn_id: u64,
    expires_at_ms: u64,
    source: Source,
    /// The shell origin the storage bootstrap talks to, when storage was granted.
    bootstrap: Option<String>,
}

#[derive(Clone)]
struct Handle {
    owner: OwnerSession,
    artifact_id: ArtifactId,
    version_id: ArtifactVersionId,
    capabilities: ArtifactRenderCapabilities,
    generation: u64,
    shell_origin: String,
    expires_at_ms: u64,
}

#[derive(Default)]
struct State {
    claims: HashMap<String, Claim>,
    handles: HashMap<String, Handle>,
    /// Render opens per (connection, artifact): the current frame generation.
    generations: HashMap<(u64, ArtifactId), u64>,
}

/// What one render open asks for.
pub struct OpenRender {
    pub owner: OwnerSession,
    pub artifact_id: ArtifactId,
    pub version: Option<u32>,
    pub shell: ArtifactRenderShell,
    pub capabilities: ArtifactRenderCapabilities,
}

/// A version another machine served, already checked against its SHA-256 (C3).
#[derive(PartialEq, Eq)]
pub struct VerifiedVersion {
    pub artifact_id: ArtifactId,
    pub version: u32,
    pub version_id: ArtifactVersionId,
    pub content_sha256: String,
    pub kind: ArtifactKind,
    pub text: String,
}

/// Value-free: names the version, never its text.
impl std::fmt::Debug for VerifiedVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedVersion")
            .field("artifact_id", &self.artifact_id)
            .field("version", &self.version)
            .field("version_id", &self.version_id)
            .field("text_bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// A refused storage call: the HTTP status and a stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageRefusal {
    pub status: u16,
    pub code: &'static str,
}

impl StorageRefusal {
    const FORBIDDEN: Self = Self {
        status: 403,
        code: "forbidden",
    };
    const STALE: Self = Self {
        status: 403,
        code: "stale_frame",
    };
    const NOT_GRANTED: Self = Self {
        status: 403,
        code: "capability_not_granted",
    };
    const INVALID: Self = Self {
        status: 400,
        code: "invalid_request",
    };
    const NOT_FOUND: Self = Self {
        status: 404,
        code: "not_found",
    };
    const INTERNAL: Self = Self {
        status: 500,
        code: "internal",
    };
    const BUSY: Self = Self {
        status: 503,
        code: "busy",
    };
}

/// A storage call that passed: the answer and the shell origin CORS may name.
#[derive(Debug, Clone, PartialEq)]
pub struct StorageAnswer {
    pub value: Value,
    pub shell_origin: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StorageBody {
    frame_generation: u64,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    value: Option<String>,
}

/// Render claims and bridge handles of this host (in memory: a restart ends them all, as asset
/// URLs). Made only while the artifact store is open.
pub struct ArtifactRenderService {
    store: ArtifactStore,
    allow_dev_origins: bool,
    clock: Clock,
    state: Mutex<State>,
}

fn random_token() -> String {
    rand::random::<[u8; 32]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn plain_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

impl ArtifactRenderService {
    pub fn new(store: ArtifactStore, allow_dev_origins: bool) -> Self {
        Self::with_clock(store, allow_dev_origins, system_clock())
    }

    pub fn with_clock(store: ArtifactStore, allow_dev_origins: bool, clock: Clock) -> Self {
        Self {
            store,
            allow_dev_origins,
            clock,
            state: Mutex::new(State::default()),
        }
    }

    pub fn allow_dev_origins(&self) -> bool {
        self.allow_dev_origins
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A frame of one version of this host's store (blocking: reads the store).
    pub fn open_local(&self, req: OpenRender) -> Result<ArtifactRender, RenderError> {
        let ancestor = shell_ancestor(&req.shell, self.allow_dev_origins)?;
        let content = self.store.read(&req.artifact_id, req.version)?;
        if content.artifact.kind != ArtifactKind::Html {
            return Err(RenderError::NotRenderable);
        }
        let declared = content.artifact.capabilities;
        let granted = ArtifactRenderCapabilities {
            storage: req.capabilities.storage && declared.storage,
        };
        Ok(self.mint(
            req.owner,
            ancestor,
            req.capabilities,
            granted,
            content.version.version,
            content.version.version_id,
            content.version.content_sha256,
            req.artifact_id,
            Source::Local {
                version: content.version.version,
            },
        ))
    }

    /// A frame of text another machine served and this host verified (C3). Grants no bridge: the
    /// artifact's storage lives on its owner.
    pub fn open_verified(
        &self,
        owner: OwnerSession,
        shell: &ArtifactRenderShell,
        verified: VerifiedVersion,
    ) -> Result<ArtifactRender, RenderError> {
        let ancestor = shell_ancestor(shell, self.allow_dev_origins)?;
        if verified.kind != ArtifactKind::Html {
            return Err(RenderError::NotRenderable);
        }
        let none = ArtifactRenderCapabilities::default();
        Ok(self.mint(
            owner,
            ancestor,
            none,
            none,
            verified.version,
            verified.version_id,
            verified.content_sha256,
            verified.artifact_id,
            Source::Verified {
                text: Arc::from(verified.text),
            },
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn mint(
        &self,
        owner: OwnerSession,
        ancestor: FrameAncestor,
        asked: ArtifactRenderCapabilities,
        granted: ArtifactRenderCapabilities,
        version: u32,
        version_id: ArtifactVersionId,
        content_sha256: String,
        artifact_id: ArtifactId,
        source: Source,
    ) -> ArtifactRender {
        let now = self.now();
        let expires_at_ms = now.saturating_add(ARTIFACT_RENDER_TTL_MS);
        let mut state = self.state();
        state.claims.retain(|_, c| c.expires_at_ms > now);
        state.handles.retain(|_, h| h.expires_at_ms > now);
        let generation = {
            let g = state
                .generations
                .entry((owner.conn_id, artifact_id.clone()))
                .or_insert(0);
            *g += 1;
            *g
        };
        // A bridge handle goes to a shell that asked for any bridge and has an origin to talk to;
        // it names the bridges granted (possibly none), so a call for one it lacks is refused.
        let handle = match ancestor.origin() {
            Some(origin) if asked.storage => {
                if state.handles.len() >= MAX_HANDLES
                    && let Some(oldest) = state
                        .handles
                        .iter()
                        .min_by_key(|(_, h)| h.expires_at_ms)
                        .map(|(k, _)| k.clone())
                {
                    state.handles.remove(&oldest);
                }
                let token = random_token();
                state.handles.insert(
                    token.clone(),
                    Handle {
                        owner: owner.clone(),
                        artifact_id: artifact_id.clone(),
                        version_id: version_id.clone(),
                        capabilities: granted,
                        generation,
                        shell_origin: origin.to_owned(),
                        expires_at_ms,
                    },
                );
                Some(token)
            }
            _ => None,
        };
        let bootstrap = match (&handle, ancestor.origin()) {
            (Some(_), Some(origin)) if granted.storage => Some(origin.to_owned()),
            _ => None,
        };
        if state.claims.len() >= MAX_CLAIMS
            && let Some(oldest) = state
                .claims
                .iter()
                .min_by_key(|(_, c)| c.expires_at_ms)
                .map(|(k, _)| k.clone())
        {
            state.claims.remove(&oldest);
        }
        if let Source::Verified { text } = &source {
            let verified = |claims: &HashMap<String, Claim>| -> usize {
                claims
                    .values()
                    .map(|c| match &c.source {
                        Source::Verified { text } => text.len(),
                        Source::Local { .. } => 0,
                    })
                    .sum()
            };
            while verified(&state.claims) + text.len() > MAX_VERIFIED_BYTES {
                let Some(oldest) = state
                    .claims
                    .iter()
                    .filter(|(_, c)| matches!(c.source, Source::Verified { .. }))
                    .min_by_key(|(_, c)| c.expires_at_ms)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                state.claims.remove(&oldest);
            }
        }
        let token = random_token();
        state.claims.insert(
            token.clone(),
            Claim {
                artifact_id: artifact_id.clone(),
                version_id: version_id.clone(),
                ancestor,
                conn_id: owner.conn_id,
                expires_at_ms,
                source,
                bootstrap,
            },
        );
        ArtifactRender {
            render_url: format!("{ARTIFACT_RENDER_ROUTE}/{token}/{RENDER_SLUG}"),
            expires_at: expires_at_ms,
            artifact_id,
            version,
            version_id,
            content_sha256,
            frame_generation: generation,
            capabilities: if handle.is_some() {
                granted
            } else {
                ArtifactRenderCapabilities::default()
            },
            bridge_handle: handle,
        }
    }

    /// Ends every render URL and handle of a UI connection that closed.
    pub fn disconnect(&self, conn_id: u64) {
        let mut state = self.state();
        state.claims.retain(|_, c| c.conn_id != conn_id);
        state.handles.retain(|_, h| h.owner.conn_id != conn_id);
        state.generations.retain(|(c, _), _| *c != conn_id);
    }

    /// The document a render URL serves and who may embed it (blocking: a local version is read
    /// again, so a version pruned since is gone).
    pub fn serve(&self, token: &str, slug: &str) -> Result<(String, FrameAncestor), RenderError> {
        if !plain_token(token) || slug != RENDER_SLUG {
            return Err(RenderError::NotFound);
        }
        let now = self.now();
        let claim = {
            let state = self.state();
            state
                .claims
                .get(token)
                .filter(|c| c.expires_at_ms > now)
                .cloned()
                .ok_or(RenderError::NotFound)?
        };
        let text = match &claim.source {
            Source::Local { version } => {
                let content = self.store.read(&claim.artifact_id, Some(*version))?;
                if content.version.version_id != claim.version_id {
                    return Err(RenderError::NotFound);
                }
                content.text
            }
            Source::Verified { text } => text.to_string(),
        };
        let lockdown = egress_lockdown_bootstrap();
        let html = match &claim.bootstrap {
            Some(origin) => {
                let mut combined = String::with_capacity(lockdown.len() + 1024);
                combined.push_str(lockdown);
                combined.push_str(&storage_bootstrap(origin));
                with_bootstrap(&text, &combined)
            }
            None => with_bootstrap(&text, lockdown),
        };
        Ok((html, claim.ancestor))
    }

    /// One `window.goat.storage` call (blocking: SQLite). Checks, in order: the handle (an owner's,
    /// live, unexpired), the body, the frame generation, the granted bridge, then the operation.
    pub fn storage(
        &self,
        bearer: Option<&str>,
        op: &str,
        body: &[u8],
    ) -> Result<StorageAnswer, StorageRefusal> {
        let now = self.now();
        let handle = {
            let state = self.state();
            let handle = bearer
                .filter(|t| plain_token(t))
                .and_then(|t| state.handles.get(t))
                .filter(|h| h.expires_at_ms > now && h.owner.is_alive())
                .cloned()
                .ok_or(StorageRefusal::FORBIDDEN)?;
            let current = state
                .generations
                .get(&(handle.owner.conn_id, handle.artifact_id.clone()))
                .copied();
            (handle, current)
        };
        let (handle, current) = handle;
        let body: StorageBody =
            serde_json::from_slice(body).map_err(|_| StorageRefusal::INVALID)?;
        if body.frame_generation != handle.generation || current != Some(handle.generation) {
            return Err(StorageRefusal::STALE);
        }
        if !handle.capabilities.storage {
            return Err(StorageRefusal::NOT_GRANTED);
        }
        // Under the store's KV gate, right before the operation: the artifact still exists and
        // declares storage, the frame's version is still kept, and this handle is still the live
        // owner's current frame (a newer open or a closed socket in between refuses).
        let handle_key = bearer.map(str::to_owned);
        let still_valid = || {
            let state = self.state();
            let live = handle_key
                .as_deref()
                .and_then(|t| state.handles.get(t))
                .is_some_and(|h| h.owner.is_alive() && h.expires_at_ms > self.now());
            let current = state
                .generations
                .get(&(handle.owner.conn_id, handle.artifact_id.clone()))
                .copied();
            live && current == Some(handle.generation)
        };
        let id = &handle.artifact_id;
        let key = body.key.as_deref();
        let value_in = body.value.as_deref();
        if !matches!(op, "get" | "set" | "delete" | "keys")
            || (op != "keys" && key.is_none())
            || (op == "set" && value_in.is_none())
        {
            return Err(StorageRefusal::INVALID);
        }
        let answered = self
            .store
            .with_kv(id, &handle.version_id, still_valid, |kv, guard| {
                Ok(match op {
                    "get" => json!({ "value": kv.get(id, key.unwrap_or_default())? }),
                    // Writes ask again once the KV writer lock is held: a frame replaced or
                    // closed while this call waited writes nothing.
                    "set" => {
                        kv.set_guarded(
                            id,
                            key.unwrap_or_default(),
                            value_in.unwrap_or_default(),
                            guard,
                        )?;
                        json!({ "ok": true })
                    }
                    "delete" => json!({
                        "deleted": kv.delete_guarded(id, key.unwrap_or_default(), guard)?
                    }),
                    _ => json!({ "keys": kv.keys(id)? }),
                })
            });
        let value = match answered {
            Ok(Ok(value)) => value,
            Ok(Err(e)) => return Err(kv_refusal(e)),
            Err(KvRefusal::NotFound) => return Err(StorageRefusal::NOT_FOUND),
            Err(KvRefusal::NotGranted) => return Err(StorageRefusal::NOT_GRANTED),
            Err(KvRefusal::Stale) => return Err(StorageRefusal::STALE),
            Err(KvRefusal::Busy) => return Err(StorageRefusal::BUSY),
            Err(KvRefusal::Internal) => return Err(StorageRefusal::INTERNAL),
        };
        Ok(StorageAnswer {
            value,
            shell_origin: handle.shell_origin,
        })
    }
}

fn kv_refusal(e: KvError) -> StorageRefusal {
    match e.code {
        KvErrorCode::InvalidKey => StorageRefusal::INVALID,
        KvErrorCode::ValueTooLarge => StorageRefusal {
            status: 400,
            code: "value_too_large",
        },
        KvErrorCode::QuotaExceeded => StorageRefusal {
            status: 400,
            code: "quota_exceeded",
        },
        KvErrorCode::RateLimited => StorageRefusal {
            status: 429,
            code: "rate_limited",
        },
        // The volume is below the store's free-space floor; reads and deletes still answer.
        KvErrorCode::DiskSpaceLow => StorageRefusal {
            status: 507,
            code: "disk_space_low",
        },
        // The frame was replaced or closed while the write waited for the KV lock.
        KvErrorCode::Refused => StorageRefusal::STALE,
        _ => StorageRefusal::INTERNAL,
    }
}

fn refusal(status: axum::http::StatusCode) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        status,
        [
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
    )
        .into_response()
}

/// `GET|HEAD /api/artifacts/render/{token}/{slug}` and `POST|OPTIONS /api/artifacts/storage/{op}`.
/// With the store off (`svc` none) every path answers 404.
pub fn router(svc: Option<Arc<ArtifactRenderService>>) -> axum::Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
    use axum::response::{IntoResponse, Response};

    type Svc = Option<Arc<ArtifactRenderService>>;

    async fn serve(
        State(svc): State<Svc>,
        method: Method,
        UrlPath((token, slug)): UrlPath<(String, String)>,
    ) -> Response {
        let Some(svc) = svc else {
            return refusal(StatusCode::NOT_FOUND);
        };
        let served = tokio::task::spawn_blocking(move || svc.serve(&token, &slug)).await;
        match served {
            Ok(Ok((html, ancestor))) => {
                let mut response = if method == Method::HEAD {
                    StatusCode::OK.into_response()
                } else {
                    html.into_response()
                };
                let headers = response.headers_mut();
                for (name, value) in frame_headers(&ancestor) {
                    if let Ok(value) = HeaderValue::from_str(&value) {
                        headers.insert(name, value);
                    }
                }
                response
            }
            Ok(Err(RenderError::NotRenderable)) => refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE),
            Ok(Err(RenderError::NotFound | RenderError::InvalidShell)) => {
                refusal(StatusCode::NOT_FOUND)
            }
            _ => refusal(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }

    fn cors(response: &mut Response, origin: &str) {
        let headers = response.headers_mut();
        if let Ok(value) = HeaderValue::from_str(origin) {
            headers.insert("access-control-allow-origin", value);
        }
        headers.insert("vary", HeaderValue::from_static("Origin"));
    }

    async fn preflight(State(svc): State<Svc>, headers: HeaderMap) -> Response {
        let Some(svc) = svc else {
            return refusal(StatusCode::NOT_FOUND);
        };
        let mut response = refusal(StatusCode::NO_CONTENT);
        if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok())
            && is_shell_origin(origin, svc.allow_dev_origins)
        {
            cors(&mut response, origin);
            let h = response.headers_mut();
            h.insert(
                "access-control-allow-methods",
                HeaderValue::from_static("POST, OPTIONS"),
            );
            h.insert(
                "access-control-allow-headers",
                HeaderValue::from_static("authorization, content-type"),
            );
            h.insert("access-control-max-age", HeaderValue::from_static("600"));
        }
        response
    }

    async fn storage(
        State(svc): State<Svc>,
        UrlPath(op): UrlPath<String>,
        headers: HeaderMap,
        body: axum::body::Bytes,
    ) -> Response {
        let Some(svc) = svc else {
            return refusal(StatusCode::NOT_FOUND);
        };
        let bearer = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|v| v.trim().to_owned());
        let request_origin = headers
            .get("origin")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let allow_dev = svc.allow_dev_origins;
        let answered =
            tokio::task::spawn_blocking(move || svc.storage(bearer.as_deref(), &op, &body)).await;
        let (mut response, shell_origin) = match answered {
            Ok(Ok(answer)) => {
                let mut r = axum::Json(answer.value).into_response();
                r.headers_mut()
                    .insert("cache-control", HeaderValue::from_static("no-store"));
                (r, Some(answer.shell_origin))
            }
            Ok(Err(refused)) => {
                let status = StatusCode::from_u16(refused.status)
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut r = (status, axum::Json(json!({ "code": refused.code }))).into_response();
                r.headers_mut()
                    .insert("cache-control", HeaderValue::from_static("no-store"));
                (r, None)
            }
            Err(_) => (refusal(StatusCode::INTERNAL_SERVER_ERROR), None),
        };
        response.headers_mut().insert(
            "x-content-type-options",
            HeaderValue::from_static("nosniff"),
        );
        // CORS: an answer names only the exact shell origin its handle was minted for, and only
        // when the request comes from it. A refusal (no data in it) names a GOAT shell origin that
        // asked, so the shell can read why (`stale_frame` means open the frame again).
        match (shell_origin, request_origin) {
            (Some(shell), Some(origin)) if shell == origin => cors(&mut response, &origin),
            (None, Some(origin)) if is_shell_origin(&origin, allow_dev) => {
                cors(&mut response, &origin)
            }
            _ => {}
        }
        response
    }

    axum::Router::new()
        .route(
            &format!("{ARTIFACT_RENDER_ROUTE}/{{token}}/{{slug}}"),
            axum::routing::get(serve).head(serve),
        )
        .route(
            &format!("{ARTIFACT_STORAGE_ROUTE}/{{op}}"),
            axum::routing::post(storage)
                .options(preflight)
                .layer(axum::extract::DefaultBodyLimit::max(MAX_STORAGE_BODY)),
        )
        .with_state(svc)
}

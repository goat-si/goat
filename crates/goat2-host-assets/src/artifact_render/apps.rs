//! Frames of installed apps. They use the claims, handles and routes of artifact frames, so one sandbox,
//! one storage bridge and one set of checks serve both.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{
    ARTIFACT_RENDER_TTL_MS, ArtifactRender, ArtifactRenderShell, ArtifactVersionId,
    goat_app::GoatAppSlot,
};
use goat2_host_store::apps::{AppRecord, AppStore, AppStoreError, Runner, storage_id};
use serde::Serialize;
use serde_json::Value;

use super::{
    AppPlace, ArtifactRenderService, FrameBridges, Mint, OwnerSession, RelayError, RenderError,
    Source, ToolAnswer, shell_ancestor,
};
use crate::app_bundle::document::{AppPage, Bundle, app_page};

/// Frames opened over HTTP have no socket whose number they could use. Every open is a session of its
/// own, above every socket's number, so two windows of one app do not end each other.
const SESSIONS: u64 = 1 << 63;
/// The number of each frame within [SESSIONS]. It is also the generation its shell closes it by, which a browser
/// reads exactly only while it is small.
static FRAMES: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRender {
    #[serde(flatten)]
    pub render: ArtifactRender,
    pub app_id: String,
    /// Where the frame is, when it is not the app's own page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<GoatAppSlot>,
    /// The frame may put a chip into the composer.
    pub composer_chip: bool,
    /// The frame answers the app's tool calls, so its shell has to wait on the event feed.
    pub tools: bool,
}

/// The app's page inside a page of GOAT's. A sandboxed page may still send itself anywhere, with data in the
/// address, and only the `frame-src` of the page around it forbids that. A shell may have to allow other
/// sites there, so this page, whose policy has `frame-src 'none'`, stands between them. It hands the first
/// hello of the app's page on to `shell`, with its port.
pub(super) fn sealed(page: &str, shell: &str) -> String {
    let page = page.replace('&', "&amp;").replace('"', "&quot;");
    let shell = serde_json::json!(shell).to_string().replace('<', "\\u003c");
    format!(
        "<!doctype html><meta charset=\"utf-8\"><style>html,body,iframe{{margin:0;border:0;width:100%;height:100%;display:block}}body{{overflow:hidden}}</style>\
<script>(function(){{\"use strict\";var done=false;addEventListener(\"message\",function(ev){{var app=document.querySelector(\"iframe\");\
if(done||!app||ev.source!==app.contentWindow||!ev.data||ev.data.type!==\"goat.bridge.hello\")return;done=true;parent.postMessage(ev.data,{shell},ev.ports);}});}})();</script>\
<iframe sandbox=\"allow-scripts allow-forms\" srcdoc=\"{page}\"></iframe>"
    )
}

impl ArtifactRenderService {
    /// Turns the frames of installed apps on. The first call wins.
    pub fn set_apps(&self, apps: Arc<AppStore>) {
        let _ = self.apps.set(apps);
    }

    /// A frame of the app as it is installed now (blocking: reads the store). The one in the sidebar shows another page
    /// and gets no bridge. `place`: whose frame it is, and so which agents reach it.
    pub fn open_app(
        &self,
        app_id: &str,
        shell: &ArtifactRenderShell,
        sidebar: bool,
        place: AppPlace<'_>,
    ) -> Result<AppRender, RenderError> {
        let ancestor = shell_ancestor(shell, self.allow_dev_origins)?;
        let apps = self.apps.get().ok_or(RenderError::NotFound)?;
        let app = apps.get(app_id).map_err(|_| RenderError::NotFound)?;
        let page = if sidebar {
            app.manifest.sidebar_page()
        } else {
            app.manifest.runtime.entry.as_deref()
        };
        let page = page.ok_or(RenderError::NotRenderable)?.to_owned();
        let granted = if sidebar {
            FrameBridges::default()
        } else {
            FrameBridges {
                storage: app.permissions.storage,
                ai: false,
                composer: app.permissions.composer_chip,
                tools: app.runner() == Runner::Page && !app.manifest.tools().is_empty(),
                input: true,
            }
        };
        let frame = FRAMES.fetch_add(1, Ordering::Relaxed);
        let render = self.mint(Mint {
            owner: OwnerSession {
                conn_id: SESSIONS + frame,
                alive: Arc::new(AtomicBool::new(true)),
            },
            ancestor,
            asked: !sidebar,
            granted,
            earlier: frame - 1,
            version: 1,
            version_id: ArtifactVersionId::new(format!(
                "{}{}",
                ArtifactVersionId::PREFIX,
                &app.bundle_id[..32]
            )),
            content_sha256: app.bundle_id.clone(),
            artifact_id: storage_id(app_id),
            source: Source::App {
                app_id: app_id.to_owned(),
                origins: app.origins(),
                bundle_id: app.bundle_id,
                page,
            },
        });
        self.forget_ended_apps();
        if let Some(handle) = &render.bridge_handle {
            self.relay.opened(handle, app_id, place);
        }
        Ok(AppRender {
            composer_chip: granted.composer && render.bridge_handle.is_some(),
            tools: granted.tools && render.bridge_handle.is_some(),
            render,
            app_id: app_id.to_owned(),
            slot: sidebar.then_some(GoatAppSlot::Sidebar),
        })
    }

    pub(super) fn app_page(
        &self,
        app_id: &str,
        bundle_id: &str,
        page: &str,
        origins: &[String],
    ) -> Result<AppPage, RenderError> {
        let apps = self.apps.get().ok_or(RenderError::NotFound)?;
        let app = apps.get(app_id).map_err(|_| RenderError::NotFound)?;
        if app.bundle_id != bundle_id {
            return Err(RenderError::NotFound);
        }
        let bundle = (app.files.iter())
            .map(|(path, file)| Ok((path.clone(), apps.read_file(file)?)))
            .collect::<Result<Bundle, AppStoreError>>()
            .map_err(|_| RenderError::NotRenderable)?;
        app_page(page, &bundle, origins).map_err(|_| RenderError::NotRenderable)
    }

    /// Whether `origin` is the shell that an app's frame was opened for. It reads the page as text when it writes it
    /// into a frame page of its own.
    pub(super) fn is_shell_of_app(&self, token: &str, origin: Option<&str>) -> bool {
        let state = self.state();
        state.claims.get(token).is_some_and(|claim| {
            let shell = claim.ancestor.origin();
            matches!(claim.source, Source::App { .. }) && shell.is_some() && shell == origin
        })
    }

    /// What the frame of an app may do beyond an artifact's: compile the WebAssembly of its bundle and reach the origins
    /// its owner allowed. Where it may go itself does not change.
    pub(super) fn app_policy(&self, token: &str, headers: &mut Vec<(&'static str, String)>) {
        let source = self.state().claims.get(token).map(|c| c.source.clone());
        let Some(Source::App {
            app_id, origins, ..
        }) = source
        else {
            return;
        };
        let Some(app) = self.apps.get().and_then(|apps| apps.get(&app_id).ok()) else {
            return;
        };
        let policy = (headers.iter_mut()).find(|(name, _)| *name == "content-security-policy");
        if let Some((_, policy)) = policy {
            allow(&app, &origins, policy);
        }
        headers.push(("x-dns-prefetch-control", "off".into()));
    }

    /// An app frame lives as long as its shell waits on the feed, not one fixed hour.
    pub(super) fn renew(&self, token: &str) {
        let expires_at_ms = self.now().saturating_add(ARTIFACT_RENDER_TTL_MS);
        if let Some(handle) = self.state().handles.get_mut(token)
            && handle.app_id.is_some()
        {
            handle.expires_at_ms = expires_at_ms;
        }
    }

    /// The person closed one frame of an app.
    pub fn close_app_frame(&self, app_id: &str, generation: u64) {
        let Some(session) = SESSIONS.checked_add(generation) else {
            return;
        };
        let mut state = self.state();
        let of_app = |claimed: Option<&str>| claimed == Some(app_id);
        (state.handles).retain(|_, h| h.owner.conn_id != session || !of_app(h.app_id.as_deref()));
        state.claims.retain(|_, claim| match &claim.source {
            Source::App { app_id, .. } => claim.conn_id != session || !of_app(Some(app_id)),
            _ => true,
        });
        drop(state);
        self.forget_ended_apps();
    }

    /// A window is about to end a frame that may still store something. It gets no more calls, unless the window keeps it after all.
    /// Answers whether the frame is there.
    pub fn finish_app_frame(&self, app_id: &str, generation: u64, is_finishing: bool) -> bool {
        let session = SESSIONS.checked_add(generation);
        let mut is_there = false;
        for (handle, h) in &self.state().handles {
            if Some(h.owner.conn_id) == session && h.app_id.as_deref() == Some(app_id) {
                self.relay.finish(handle, is_finishing);
                is_there = true;
            }
        }
        is_there
    }

    /// Ends every frame of an app that was changed, restricted or removed.
    pub fn end_app(&self, app_id: &str) {
        let of_app = |claimed: Option<&str>| claimed == Some(app_id);
        let mut state = self.state();
        state.handles.retain(|_, h| !of_app(h.app_id.as_deref()));
        state.claims.retain(|_, claim| match &claim.source {
            Source::App { app_id, .. } => !of_app(Some(app_id)),
            _ => true,
        });
        drop(state);
        self.forget_ended_apps();
    }

    fn forget_ended_apps(&self) {
        let mut state = self.state();
        let sessions: std::collections::HashSet<u64> =
            state.handles.values().map(|h| h.owner.conn_id).collect();
        (state.generations)
            .retain(|(session, _), _| *session < SESSIONS || sessions.contains(session));
        // Still under the lock, so that a frame opened right now is not taken for an ended one.
        self.relay
            .retain(|handle| state.handles.contains_key(handle));
    }

    pub fn app_is_open(&self, app_id: &str, place: AppPlace<'_>) -> bool {
        self.relay.is_open(app_id, place)
    }

    /// Whether there is a page at all, also one that only finishes what it stores.
    pub fn app_is_there(&self, app_id: &str, place: AppPlace<'_>) -> bool {
        self.relay.is_there(app_id, place)
    }

    /// Ends the frames whose thread has not been `alive` for longer than `grace`, in which an archive can be undone.
    pub fn end_orphaned_apps(&self, alive: impl Fn(&str) -> bool, grace: Duration) {
        let orphans = self.relay.orphans(alive, grace);
        if orphans.is_empty() {
            return;
        }
        let mut state = self.state();
        let mut sessions = std::collections::HashSet::new();
        for handle in &orphans {
            sessions.extend(state.handles.remove(handle).map(|h| h.owner.conn_id));
        }
        state.claims.retain(|_, c| !sessions.contains(&c.conn_id));
        drop(state);
        self.forget_ended_apps();
    }

    /// Asks the open frame of `app_id` in `place` to run `tool`. The frame is chosen now, the answer comes later.
    pub fn call_app_tool(
        &self,
        app_id: &str,
        place: AppPlace<'_>,
        tool: &str,
        args: Value,
        patience: Duration,
    ) -> Result<impl Future<Output = Result<Value, RelayError>> + Send + '_, RelayError> {
        self.relay.call(app_id, place, tool, args, patience)
    }

    pub fn answer_app_tool(&self, call_id: &str, answer: ToolAnswer) -> bool {
        self.relay.answer(call_id, answer)
    }
}

fn allow(app: &AppRecord, origins: &[String], policy: &mut String) {
    if app.manifest.runtime.wasm {
        *policy = policy.replacen("script-src ", "script-src 'wasm-unsafe-eval' ", 1);
    }
    // Checked when they were set: `https://` and a plain host name each, so none can end the directive.
    for origin in origins {
        *policy = policy.replacen("connect-src ", &format!("connect-src {origin} "), 1);
    }
}

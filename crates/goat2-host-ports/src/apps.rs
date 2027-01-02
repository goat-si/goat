//! The hub of GOAT apps: what a person does with them in a GOAT window ([AppsHub::rpc]), what the owner's agents do
//! with them instead ([AppsHub::manage]), what agents may call of them ([AppsHub::dispatch]) and what their servers
//! send ([AppsHub::webhook]). The registry and the files are in goat2-host-store, the frames in goat2-host-assets, the
//! HTTP routes in goat2-host-ws, and what runs programs and calls servers in goat2-host-mcp.

mod agents;
mod configure;
mod manage;
mod page;
mod pictures;
mod release;
pub mod remote;
mod requests;
pub mod secrets;
pub mod sidecar;
pub mod source;
mod tools;
mod updates;
pub mod webhooks;

pub use tools::{AppUser, ONE_MORE_MESSAGE, caller_of};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use goat2_contracts::goat_app::{GoatAppSlot, GoatAppWindowEvent};
use goat2_host_assets::artifact_render::{AppPlace, ArtifactRenderService, ToolAnswer};
use goat2_host_gateway::gateway::webhooks::WebhookRateLimits;
use goat2_host_kit::primitives::now_ms;
use goat2_host_store::apps::{AppRecord, AppStore, AppStoreError};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{OwnedRwLockWriteGuard, RwLock, Semaphore, broadcast};

use crate::api::{ErrorCode, SurfaceError};
use agents::Agreed;
use remote::RemoteMcp;
use requests::*;
use secrets::AppVault;
use sidecar::SidecarRunner;
use source::AppSource;
use webhooks::AppWaker;

/// Webhook requests that are checked at once. The rest waits.
const WEBHOOK_CHECKS: usize = 4;

/// The parts of the host that apps use.
pub struct AppParts {
    /// None while the artifact store is off: then no app opens a window.
    pub render: Option<Arc<ArtifactRenderService>>,
    pub sidecars: Arc<dyn SidecarRunner>,
    pub servers: Arc<dyn RemoteMcp>,
    pub source: Arc<dyn AppSource>,
    pub vault: AppVault,
    pub waker: Arc<dyn AppWaker>,
}

pub struct AppsHub {
    store: Arc<AppStore>,
    parts: AppParts,
    /// One lock per app. A person's change holds it alone. Opening a window or a program shares it from the
    /// look at the app to the moment a change would end what was opened.
    locks: Mutex<HashMap<String, Arc<RwLock<()>>>>,
    windows: broadcast::Sender<GoatAppWindowEvent>,
    pages: page::PageRequests,
    webhook_checks: Arc<Semaphore>,
    webhook_limits: WebhookRateLimits,
    updates: updates::UpdateChecks,
}

/// The hub of each data folder this process serves. The MCP host finds its own here, because the crates
/// between them do not know apps.
static HUBS: LazyLock<Mutex<HashMap<PathBuf, Weak<AppsHub>>>> = LazyLock::new(Mutex::default);

fn hubs() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Weak<AppsHub>>> {
    HUBS.lock().unwrap_or_else(|p| p.into_inner())
}

fn refusal(code: ErrorCode, reason: &str, message: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(code, reason, message, false))
}

fn invalid(message: impl std::fmt::Display) -> Box<SurfaceError> {
    let message = message.to_string();
    refusal(ErrorCode::InvalidRequest, "invalid_request", &message)
}

fn store_refusal(error: AppStoreError) -> Box<SurfaceError> {
    let (code, reason) = match &error {
        AppStoreError::NotFound => (ErrorCode::NotFound, "app_not_found"),
        AppStoreError::AlreadyInstalled { .. } => (ErrorCode::Conflict, "already_installed"),
        AppStoreError::Invalid(_) => (ErrorCode::InvalidRequest, "invalid_app"),
        AppStoreError::Corrupt | AppStoreError::Io(_) | AppStoreError::Database => {
            (ErrorCode::Internal, "app_store_failed")
        }
    };
    refusal(code, reason, &error.to_string())
}

fn read<T: DeserializeOwned>(body: Value) -> Result<T, Box<SurfaceError>> {
    serde_json::from_value(body).map_err(invalid)
}

impl AppsHub {
    /// Needs a tokio runtime, in which it watches the Vault fence.
    pub fn new(store: Arc<AppStore>, parts: AppParts) -> Arc<Self> {
        if let Some(render) = &parts.render {
            render.set_apps(store.clone());
        }
        let hub = Arc::new(Self {
            store,
            parts,
            locks: Mutex::default(),
            windows: broadcast::Sender::new(64),
            pages: page::PageRequests::default(),
            webhook_checks: Arc::new(Semaphore::new(WEBHOOK_CHECKS)),
            webhook_limits: WebhookRateLimits::default(),
            updates: updates::UpdateChecks::default(),
        });
        hub.watch_fence();
        hub
    }

    /// The hub of a host on `data_dir`. Without its store the host runs without apps.
    pub fn start(data_dir: &Path, parts: AppParts) -> Option<Arc<Self>> {
        let store = AppStore::open(data_dir, Arc::new(now_ms))
            .inspect_err(|error| tracing::warn!(%error, "GOAT apps are not available"))
            .ok()?;
        let hub = Self::new(Arc::new(store), parts);
        hub.serve(data_dir);
        Some(hub)
    }

    /// Ends the programs that hold a secret as soon as the Vault fence comes on. While it is on, every change of the
    /// settings looks again: the fence can have been off for a moment while the programs before were still ending.
    fn watch_fence(self: &Arc<Self>) {
        let mut settings = self.parts.vault.settings.watch();
        let hub = Arc::downgrade(self);
        tokio::spawn(async move {
            while settings.changed().await.is_ok() {
                let on = settings.borrow_and_update().vault_fence_enabled;
                let Some(hub) = hub.upgrade() else {
                    return;
                };
                if on {
                    let sidecars = &hub.parts.sidecars;
                    sidecars.stop_where(|spec| !spec.env.is_empty()).await;
                }
            }
        });
    }

    /// Makes `self` the hub of `data_dir` for as long as somebody holds it.
    pub fn serve(self: &Arc<Self>, data_dir: &Path) {
        let mut hubs = hubs();
        hubs.retain(|_, hub| hub.strong_count() > 0);
        hubs.insert(data_dir.to_owned(), Arc::downgrade(self));
    }

    pub fn of(data_dir: &Path) -> Option<Arc<Self>> {
        hubs().get(data_dir).and_then(Weak::upgrade)
    }

    /// Ends every program of the hub of `data_dir`, before the host itself ends.
    pub async fn stop(data_dir: &Path) {
        if let Some(hub) = Self::of(data_dir) {
            hub.parts.sidecars.close().await;
        }
    }

    /// What the windows of this machine have to hear about apps from now on.
    pub fn window_events(&self) -> broadcast::Receiver<GoatAppWindowEvent> {
        self.windows.subscribe()
    }

    /// Every window hears of a change.
    fn tell_changed(&self, app_id: &str) {
        let app_id = Some(app_id.to_owned());
        // An error only says that no window is open.
        let _ = self.windows.send(GoatAppWindowEvent::Changed { app_id });
    }

    fn lock(&self, app_id: &str) -> Arc<RwLock<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        locks.entry(app_id.to_owned()).or_default().clone()
    }

    /// The lock of an app for one change. What somebody agreed to has to be true still, because another change may have
    /// come in between.
    async fn alone(
        self: &Arc<Self>,
        app_id: &str,
        agreed: Option<&Agreed>,
    ) -> Result<OwnedRwLockWriteGuard<()>, Box<SurfaceError>> {
        let alone = self.lock(app_id).write_owned().await;
        if let Some(Agreed { call, change }) = agreed
            && self.describe(&mut call.clone()).await? != *change
        {
            let message =
                "The app has changed since this was allowed, so nothing was done. Call again.";
            return Err(refusal(ErrorCode::Conflict, "app_changed", message));
        }
        Ok(alone)
    }

    /// Runs `work` where it may block: SQLite, files and archives.
    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T, Box<SurfaceError>> + Send + 'static,
    ) -> Result<T, Box<SurfaceError>> {
        let hub = self.clone();
        let done = tokio::task::spawn_blocking(move || work(&hub)).await;
        done.unwrap_or_else(|_| Err(store_refusal(AppStoreError::Database)))
    }

    /// One request of a GOAT window. The caller has checked that it comes from the person.
    pub async fn rpc(self: &Arc<Self>, op: &str, body: Value) -> Result<Value, Box<SurfaceError>> {
        self.run(op, body, None).await
    }

    async fn run(
        self: &Arc<Self>,
        op: &str,
        body: Value,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        match op {
            "list" => {
                let list = |hub: &Self| hub.store.list().map_err(store_refusal);
                let (apps, revision) = self.blocking(list).await?;
                let apps: Vec<_> = apps.iter().map(AppRecord::info).collect();
                // A window names the thread of a page only to a host that says so. An older one refuses the field.
                Ok(json!({ "apps": apps, "revision": revision, "threads": true }))
            }
            "get" => {
                let AppRef { app_id } = read(body)?;
                let get = move |hub: &Self| hub.store.get(&app_id).map_err(store_refusal);
                Ok(json!({ "app": self.blocking(get).await?.info() }))
            }
            "preview_github" => self.preview_github(read(body)?).await,
            "install_github" => self.install_github(read(body)?).await,
            "preview_release" => self.preview_release(read(body)?).await,
            "check_updates" => self.check_updates(read(body)?).await,
            "install_release" => self.install_release(read(body)?, agreed).await,
            "update_release" => self.update_release(read(body)?, agreed).await,
            "preview_local" => self.preview_local(read(body)?).await,
            "install_local" => self.install_local(read(body)?, agreed).await,
            "update_sha" => self.update(read(body)?, agreed).await,
            "set_permissions" => self.set_permissions(read(body)?, agreed).await,
            "pin_rail" => self.pin(read(body)?, agreed).await,
            "set_bridge" => self.set_bridge(read(body)?, agreed).await,
            "bind_secret" => self.bind_secret(read(body)?, agreed).await,
            "bind_webhook" => self.bind_webhook(read(body)?, agreed).await,
            "remix_local" => self.remix(read(body)?, agreed).await,
            "uninstall" => self.uninstall(read(body)?, agreed).await,
            "publish_prepare" => self.publish_prepare(read(body)?).await,
            "open" => self.open(read(body)?).await,
            "close" => {
                let Close {
                    app_id,
                    frame_generation,
                } = read(body)?;
                if let Some(render) = &self.parts.render {
                    render.close_app_frame(&app_id, frame_generation);
                }
                Ok(json!({ "ok": true }))
            }
            "finish" => {
                let page: Finish = read(body)?;
                let render = self.parts.render.as_ref();
                let is_there = render.is_some_and(|render| {
                    render.finish_app_frame(&page.app_id, page.frame_generation, page.finishing)
                });
                Ok(json!({ "isThere": is_there }))
            }
            "call_tool" => self.call_for_person(read(body)?).await,
            "answer_page" => Ok(self.answer_page(read(body)?)),
            "events" => self.page_events(read(body)?).await,
            "tool_result" => {
                let result: ToolResult = read(body)?;
                let answer = if result.ok {
                    ToolAnswer::Done(result.value)
                } else {
                    ToolAnswer::Failed {
                        code: result.code.unwrap_or_else(|| "tool_failed".into()),
                        message: result.message.unwrap_or_default(),
                    }
                };
                let call_id = result.call_id;
                let render = self.parts.render.as_ref();
                let delivered = render.is_some_and(|r| r.answer_app_tool(&call_id, answer));
                Ok(json!({ "callId": call_id, "delivered": delivered }))
            }
            _ => {
                let message = "GOAT apps have no such request.";
                Err(refusal(ErrorCode::NotFound, "unknown_op", message))
            }
        }
    }

    fn render(&self) -> Result<Arc<ArtifactRenderService>, Box<SurfaceError>> {
        self.parts.render.clone().ok_or_else(|| {
            let message = "Artifacts are turned off on this machine, and apps open the same way.";
            refusal(ErrorCode::Unavailable, "artifacts_disabled", message)
        })
    }

    async fn open(self: &Arc<Self>, request: Open) -> Result<Value, Box<SurfaceError>> {
        let Open {
            app_id,
            shell,
            slot,
            thread_id,
        } = request;
        let sidebar = slot == Some(GoatAppSlot::Sidebar);
        let render = self.render()?;
        if thread_id.as_ref().is_some_and(|id| !self.has_thread(id)) {
            let message = "The thread of this page is archived or deleted.";
            return Err(refusal(ErrorCode::NotFound, "thread_gone", message));
        }
        let lock = self.lock(&app_id);
        let _unchanged = lock.read().await;
        let open = move |hub: &Self| {
            let app = hub.store.get(&app_id).map_err(store_refusal)?;
            let place = match &thread_id {
                Some(thread) => AppPlace::Thread(thread),
                None if slot == Some(GoatAppSlot::RightDock) => AppPlace::Person,
                None => AppPlace::AppsPage,
            };
            let frame = render.open_app(&app_id, &shell, sidebar, place);
            let frame = frame.map_err(|e| {
                let refused = crate::artifact_host::render_error(e);
                refusal(refused.code, &refused.reason, &refused.message)
            })?;
            Ok((app, frame))
        };
        let (app, frame) = self.blocking(open).await?;
        let mut answer = json!(frame);
        // With these rights the page was opened, and the window cannot know them from anywhere else.
        answer["app"] = json!(app.info());
        // A shell reads all rights of a frame in one place.
        answer["capabilities"]["composerChip"] = json!(frame.composer_chip);
        answer["capabilities"]["tools"] = json!(frame.tools);
        Ok(answer)
    }
}

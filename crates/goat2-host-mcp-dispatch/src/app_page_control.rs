//! Who may work in the page of a GOAT App with the mouse and the keyboard. The rules are those of the app's tools
//! ([crate::goat_apps]), asked again for every step.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_host_core::core::{Host, Inner};
use goat2_host_core::screen::engines::app_pages::AppPageAuthorizer;
use goat2_host_ports::apps::AppsHub;
use serde_json::Value;

use crate::api::{Caller, SurfaceError};
use crate::goat_apps;
use crate::screen::app_port::AppImage;

/// Off until all of it is proven, and always on Windows. The desktop that starts this host decides in the same way.
const SWITCH: &str = "GOAT2_APP_PAGE_VIEWS";

struct AppPages(Weak<Inner>);

pub(crate) fn install(host: &Host) {
    if !cfg!(windows) && std::env::var(SWITCH).as_deref() == Ok("1") {
        let inner = Arc::downgrade(&host.inner);
        let router = host.screen_state().engine_router();
        router.set_app_pages(|| Arc::new(AppPages(inner)));
    }
}

fn closed() -> String {
    "app_not_available".to_owned()
}

impl AppPages {
    fn host(&self) -> Result<Host, String> {
        let inner = self.0.upgrade().ok_or_else(closed)?;
        Ok(Host { inner })
    }

    async fn allowed(&self, thread: &ThreadId, app_id: &str) -> Result<Arc<AppsHub>, String> {
        let host = self.host()?;
        let caller = caller(&host, thread).ok_or_else(closed)?;
        let apps = goat_apps::hub(&host).map_err(|e| e.reason.clone())?;
        let user = goat_apps::user_of_page(&host, &apps, &caller, app_id).await;
        let may = apps.may_control(user, app_id).await;
        may.map(|()| apps).map_err(|e| e.reason.clone())
    }
}

/// The run that works in a thread now, if the batch that asks is its own. One that is being stopped, or whose thread is
/// archived, starts nothing more.
pub(crate) fn caller(host: &Host, thread: &ThreadId) -> Option<Caller> {
    let runtime = host.runtime_of(thread)?;
    let run_id = runtime.active_run.clone()?;
    let card = host.store().card(thread)?;
    let goes_on = !runtime.stopping
        && runtime.fenced.is_none()
        && card.archived_at.is_none()
        && crate::screen::claim_run::current().is_some_and(|run| run == run_id.as_str());
    (goes_on && card.active_run_id.as_ref() == Some(&run_id)).then(|| Caller {
        thread_id: thread.clone(),
        run_id,
        process_generation: runtime.process_generation,
        kind: card.kind,
    })
}

#[async_trait]
impl AppPageAuthorizer for AppPages {
    async fn open(&self, thread: &ThreadId, app_id: &str) -> Result<(), String> {
        // First, so that nobody who may not use an app makes a window open it.
        let apps = self.allowed(thread, app_id).await?;
        let opened = apps.open_for_control(app_id, thread.as_str()).await;
        opened.map_err(|e| e.reason.clone())
    }

    async fn check(&self, thread: &ThreadId, app_id: &str) -> Result<(), String> {
        let apps = self.allowed(thread, app_id).await?;
        // What an agent changed now could be lost. Opening the page again keeps it.
        match apps.page_is_finishing(app_id, thread.as_str()) {
            true => Err("app_page_closing".to_owned()),
            false => Ok(()),
        }
    }
}

type Done = Result<(Value, Vec<AppImage>), Box<SurfaceError>>;

/// Names the way into the page itself where the tools of an app end: beside a tool that failed, and beside what an app
/// offers when that is no tool. Only to a caller whom the page is open to.
pub(crate) async fn or_directly(
    host: &Host,
    apps: &Arc<AppsHub>,
    caller: &Caller,
    slug: Option<String>,
    mut done: Done,
) -> Done {
    if !host.screen_state().engine_router().has_app_pages() {
        return done;
    }
    match &mut done {
        Err(refused) if refused.reason.starts_with("app_tool_") => {
            if let Some(slug) = slug
                && let Some(id) = apps.id_of(slug).await
                && may_use(host, apps, caller, &id).await
            {
                let way = directly(&id);
                refused.message.push_str(&format!(" If it stays so, {way}"));
            }
        }
        // A call that names one tool gets that tool or none.
        Ok((value, _)) if slug.is_none() => {
            for app in value["apps"].as_array_mut().into_iter().flatten() {
                let has_tools = app["tools"]
                    .as_array()
                    .is_none_or(|tools| !tools.is_empty());
                let Some(id) = app["id"].as_str().filter(|_| !has_tools) else {
                    continue;
                };
                if may_use(host, apps, caller, id).await {
                    app["note"] = format!("It has no tools. To use it, {}", directly(id)).into();
                }
            }
        }
        _ => {}
    }
    done
}

fn directly(app_id: &str) -> String {
    format!(
        "work in its page yourself: in screen.run, const page = await screen.openTab({{ app: \"{app_id}\" }}), then observe, click, drag and type there."
    )
}

async fn may_use(host: &Host, apps: &Arc<AppsHub>, caller: &Caller, app_id: &str) -> bool {
    let user = goat_apps::user_of_page(host, apps, caller, app_id).await;
    apps.may_control(user, app_id).await.is_ok()
}

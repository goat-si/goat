//! A packaged Mac's grants belong to the signed helper. Only that process can read
//! the protected window names. LaunchServices and Spotlight stay in the host.
use super::*;
use crate::cua::{driver, helper, permissions, status};
use std::sync::Arc;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowReply {
    screen_recording: bool,
    accessibility: bool,
    windows: Vec<WindowRow>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowRow {
    pid: u32,
    window_id: u32,
    title: String,
}

pub(super) struct PackagedProvider(Option<WindowReply>);

impl PackagedProvider {
    pub(super) fn from_reply(reply: serde_json::Value) -> Self {
        Self(serde_json::from_value(reply).ok())
    }

    pub(super) fn apply(&self, snapshot: &mut DesktopAppsSnapshot) {
        snapshot.windows_by_pid.clear();
        snapshot.screen_recording_granted = false;
        snapshot.accessibility_granted = false;
        let Some(reply) = &self.0 else {
            return;
        };
        snapshot.accessibility_granted = reply.accessibility;
        if !reply.screen_recording {
            return;
        }
        snapshot.screen_recording_granted = true;
        for row in &reply.windows {
            if row.pid > 0 && row.window_id > 0 {
                snapshot
                    .windows_by_pid
                    .entry(row.pid)
                    .or_default()
                    .push(DesktopAppWindow {
                        window_id: row.window_id.into(),
                        title: row.title.clone(),
                    });
            }
        }
    }
}

impl DesktopAppsProvider for PackagedProvider {
    fn snapshot(&self, home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        let mut inventory = live::macos::inventory(home_dir);
        self.apply(&mut inventory);
        inventory
    }

    fn helper_available(&self) -> bool {
        self.0.is_some()
    }
}

/// None selects direct collection for unpackaged hosts only. Disabled or unavailable
/// packaged helpers yield inventory only, even if Electron can read window titles.
pub async fn packaged_provider(
    data_dir: &Path,
    enabled: bool,
) -> Option<Arc<dyn DesktopAppsProvider>> {
    let Ok(exe) = std::env::current_exe() else {
        return Some(Arc::new(PackagedProvider(None)));
    };
    driver::enclosing_bundle(&exe)?;
    if !enabled {
        return Some(Arc::new(PackagedProvider(None)));
    }
    let provider = match verified_windows(data_dir).await {
        Some(reply) => PackagedProvider::from_reply(reply),
        None => PackagedProvider(None),
    };
    if !provider.helper_available() {
        tracing::warn!("desktop window inventory unavailable from the verified helper");
    }
    Some(Arc::new(provider))
}

async fn verified_windows(data_dir: &Path) -> Option<serde_json::Value> {
    let host = status::host_tcc().await;
    if !host.is_goat_app() {
        return None;
    }
    let permissions::HostTcc::Responsible {
        bundle_id: Some(bundle),
        ..
    } = host
    else {
        return None;
    };
    let (launch, _) = status::resolve_launch_for(data_dir, driver::is_helper_busy()).await;
    let app = launch?.helper?;
    if !permissions::helper_matches_app_channel(&bundle, &app.bundle_id) {
        return None;
    }
    helper::desktop_windows(&app).await
}

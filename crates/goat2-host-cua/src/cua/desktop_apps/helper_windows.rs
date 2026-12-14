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

impl DesktopAppsSnapshot {
    pub(super) fn apply_helper_windows(&mut self, reply: serde_json::Value) {
        self.windows_by_pid.clear();
        self.screen_recording_granted = false;
        self.accessibility_granted = false;
        let Ok(reply) = serde_json::from_value::<WindowReply>(reply) else {
            return;
        };
        self.accessibility_granted = reply.accessibility;
        if !reply.screen_recording {
            return;
        }
        self.screen_recording_granted = true;
        for row in reply.windows {
            if row.pid > 0 && row.window_id > 0 {
                self.windows_by_pid
                    .entry(row.pid)
                    .or_default()
                    .push(DesktopAppWindow {
                        window_id: row.window_id.into(),
                        title: row.title,
                    });
            }
        }
    }
}

struct PackagedProvider(Option<serde_json::Value>);

impl DesktopAppsProvider for PackagedProvider {
    fn snapshot(&self, home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        let mut snapshot = live::macos::inventory(home_dir);
        if let Some(reply) = &self.0 {
            snapshot.apply_helper_windows(reply.clone());
        }
        snapshot
    }
}

/// None selects direct collection for unpackaged hosts only. A failed packaged
/// lookup must never fall back to a grant held by Electron or its launcher.
pub async fn packaged_provider(data_dir: &Path) -> Option<Arc<dyn DesktopAppsProvider>> {
    let Ok(exe) = std::env::current_exe() else {
        return Some(Arc::new(PackagedProvider(None)));
    };
    driver::enclosing_bundle(&exe)?;
    let reply = verified_windows(data_dir).await;
    if reply.is_none() {
        tracing::warn!("desktop window inventory unavailable from the verified helper");
    }
    Some(Arc::new(PackagedProvider(reply)))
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

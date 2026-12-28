//! [PhoneDeviceTools] of this host: adb for Android, simctl for iOS Simulators and the companion
//! connection for files. A phone none of them serves is refused, never guessed at.

use std::path::{Path, PathBuf};
use std::sync::Weak;

use goat2_phone::{
    ActionEffect, PhoneDeviceTools, PhoneSetting, PhoneToolCall, PhoneToolError, PhoneToolRequest,
};
use serde_json::{Value, json};

use super::android_bridge_client::BridgeError;
use super::android_bridge_session::AndroidBridgeSession;
use super::*;

#[path = "phone_tools_links.rs"]
mod links;
#[path = "phone_tools_log.rs"]
mod log;
#[path = "phone_tools_record.rs"]
mod record;
#[path = "phone_tools_run.rs"]
mod run;
#[path = "phone_tools_settings.rs"]
mod settings;

pub(crate) use run::{SystemRunner, ToolRunner};

type Denies = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What carries out a request for one phone.
enum Target {
    Android(String),
    Simulator(String),
    Companion(Arc<AndroidBridgeSession>),
}

pub struct HostPhoneTools {
    service: Weak<DeviceService>,
    runner: Arc<dyn ToolRunner>,
    recordings: record::Recordings,
    /// Files that came from a phone.
    files: PathBuf,
    changes: Changes,
}

/// One change of a setting at a time for each phone. A change can outlive its call, and the next one
/// must not read the state in the middle of it.
#[derive(Default)]
struct Changes(std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Changes {
    fn of(&self, device_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.0.lock().unwrap_or_else(|p| p.into_inner());
        turns.entry(device_id.to_owned()).or_default().clone()
    }

    /// Runs a change to its end, also when the call that asked for it is dropped: a setting cut off
    /// halfway would never be read back or restored.
    async fn run(
        &self,
        device_id: &str,
        change: impl Future<Output = Result<Value, PhoneToolError>> + Send + 'static,
    ) -> Result<Value, PhoneToolError> {
        let turn = self.of(device_id);
        tokio::spawn(async move {
            let _turn = turn.lock().await;
            change.await
        })
        .await
        .unwrap_or(Err(PhoneToolError::unknown("setting_state_unknown")))
    }
}

/// A read that got no answer changed nothing, whether or not it was sent.
const READ_LOST: &str = "phone_files_unavailable";

fn refused(code: &'static str) -> PhoneToolError {
    PhoneToolError::refused(code)
}

/// A change of a file nobody can confirm ends the cell like every change that may have landed. It is
/// no input to the screen, so it is `Done` and leaves the session of the phone usable. `unknown` is
/// the code that says so.
fn file_error(err: &BridgeError, unknown: &'static str) -> PhoneToolError {
    if err.maybe_sent {
        return PhoneToolError {
            code: unknown,
            effect: ActionEffect::Done,
        };
    }
    refused(match err.code.as_str() {
        "file_not_found" => "file_not_found",
        "file_rejected" => "file_rejected",
        "file_too_large" => "file_too_large",
        "device_locked" => "device_locked",
        "paused" | "revoked" | "control_lost" => "control_paused",
        "unknown_op" => "companion_app_outdated",
        _ => "phone_files_unavailable",
    })
}

impl HostPhoneTools {
    pub fn new(service: &Arc<DeviceService>) -> Self {
        let runner: Arc<dyn ToolRunner> = Arc::new(SystemRunner);
        Self {
            service: Arc::downgrade(service),
            recordings: record::Recordings::new(service.data_dir.join("device/phone-recordings")),
            files: service.data_dir.join("device/phone-files"),
            runner,
            changes: Changes::default(),
        }
    }

    async fn target(
        &self,
        service: &DeviceService,
        device_id: &str,
    ) -> Result<Target, PhoneToolError> {
        if service.is_android_bridge(device_id) {
            return service
                .android_bridge_session(device_id)
                .map(Target::Companion)
                .ok_or(refused("device_not_found"));
        }
        let known = service
            .state()
            .await
            .devices
            .into_iter()
            .find(|d| d.id == device_id);
        let device = match known {
            Some(device) => device,
            None => service
                .resolve_device(None, device_id)
                .await
                .map(|(_, device)| device)
                .map_err(|_| refused("device_not_found"))?,
        };
        match device.platform {
            DevicePlatform::Android => Ok(Target::Android(device.id)),
            DevicePlatform::Ios if !device.physical => Ok(Target::Simulator(device.id)),
            DevicePlatform::Ios => Err(PhoneToolError::UNSUPPORTED),
        }
    }

    async fn files(
        &self,
        session: &AndroidBridgeSession,
        epoch: Option<u64>,
        request: PhoneToolRequest,
    ) -> Result<Value, PhoneToolError> {
        let lease = epoch.ok_or(refused("control_locked"));
        match request {
            PhoneToolRequest::FileList => {
                let files = session
                    .files()
                    .await
                    .map_err(|e| file_error(&e, READ_LOST))?;
                let rows: Vec<Value> = files
                    .iter()
                    .map(|f| {
                        json!({ "id": f.id, "name": f.name, "size": f.size, "sharedAtMs": f.shared_at_ms })
                    })
                    .collect();
                Ok(json!({ "files": rows }))
            }
            PhoneToolRequest::FilePull { id } => {
                let (file, bytes) = session
                    .read_file(&id)
                    .await
                    .map_err(|e| file_error(&e, READ_LOST))?;
                let path = save_private(&self.files, &file.id, &file.name, &bytes)
                    .map_err(|_| refused("file_save_failed"))?;
                Ok(json!({ "path": path, "name": file.name, "size": file.size }))
            }
            PhoneToolRequest::FileRemove { id } => {
                session
                    .remove_file(&id, lease?)
                    .await
                    .map_err(|e| file_error(&e, "file_remove_unknown"))?;
                Ok(json!({ "removed": id }))
            }
            PhoneToolRequest::FilePush { path, name } => {
                let bytes = std::fs::read(path).map_err(|_| refused("file_not_found"))?;
                let saved = session
                    .put_file(&name, &bytes, lease?)
                    .await
                    .map_err(|e| file_error(&e, "file_outcome_unknown"))?;
                Ok(json!({ "savedAs": saved, "size": bytes.len() }))
            }
            _ => Err(PhoneToolError::UNSUPPORTED),
        }
    }
}

/// Writes a file of a phone into a new folder of its own, so its name cannot reach another file.
fn save_private(root: &Path, id: &str, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let folder = root.join(id);
    if folder.exists() {
        std::fs::remove_dir_all(&folder)?;
    }
    prune_files(root);
    run::create_private_dir(&folder)?;
    let leaf: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .collect();
    let leaf = match leaf.trim_start_matches('.').trim() {
        "" => "file",
        leaf => leaf,
    };
    let path = folder.join(leaf);
    run::write_private(&path, bytes)?;
    Ok(path)
}

/// Twice what the inbox of a phone holds, so nobody loses a file of the share they work on.
const KEEP_FILES: usize = 100;

/// Files of phones are copies, so old ones make room.
fn prune_files(root: &Path) {
    let Ok(folders) = std::fs::read_dir(root) else {
        return;
    };
    let held = folders.flatten().filter_map(|folder| {
        let at = folder.metadata().ok()?.modified().ok()?;
        let inside = std::fs::read_dir(folder.path()).ok()?.flatten();
        let size = inside.filter_map(|f| f.metadata().ok()).map(|m| m.len());
        Some((at, size.sum(), folder.path()))
    });
    run::keep_newest(held.collect(), KEEP_FILES);
}

#[async_trait::async_trait]
impl PhoneDeviceTools for HostPhoneTools {
    async fn run(
        &self,
        call: PhoneToolCall,
        request: PhoneToolRequest,
    ) -> Result<Value, PhoneToolError> {
        let service = self.service.upgrade().ok_or(PhoneToolError::UNSUPPORTED)?;
        let target = self.target(&service, &call.device_id).await?;
        let runner = &*self.runner;
        match (target, request) {
            (Target::Companion(session), request) => {
                self.files(&session, call.control_epoch, request).await
            }
            (
                Target::Android(serial),
                PhoneToolRequest::Syslog {
                    bundle_id,
                    lines,
                    since_ms,
                },
            ) => log::android(runner, &serial, &bundle_id, lines, since_ms).await,
            (
                Target::Simulator(udid),
                PhoneToolRequest::Syslog {
                    bundle_id,
                    lines,
                    since_ms,
                },
            ) => log::simulator(runner, &udid, &bundle_id, lines, since_ms).await,
            (Target::Android(serial), PhoneToolRequest::RecordStart { max_ms }) => {
                let guards = service.clone();
                let denies: Denies = Arc::new(move |app| guards.phone_guards.denies(app));
                let source = record::Source::Android { serial, denies };
                self.recordings
                    .start(self.runner.clone(), source, call, max_ms)
                    .await
            }
            (Target::Simulator(udid), PhoneToolRequest::RecordStart { max_ms }) => {
                let source = record::Source::Simulator { udid };
                self.recordings
                    .start(self.runner.clone(), source, call, max_ms)
                    .await
            }
            (_, PhoneToolRequest::RecordStop) => {
                self.recordings.stop(&call.device_id, &call.owner).await
            }
            (Target::Android(serial), PhoneToolRequest::ReadSetting(setting)) => {
                settings::read_android(runner, &serial, setting).await
            }
            (Target::Android(serial), PhoneToolRequest::WriteSetting(setting, on)) => {
                let (runner, fence) = (self.runner.clone(), call.fence.clone());
                let change = async move {
                    settings::write_android(&*runner, &serial, setting, on, &*fence).await
                };
                self.changes.run(&call.device_id, change).await
            }
            (
                Target::Simulator(udid),
                PhoneToolRequest::ReadSetting(PhoneSetting::ScreenReader),
            ) => settings::read_simulator(&service, &udid).await,
            (
                Target::Simulator(udid),
                PhoneToolRequest::WriteSetting(PhoneSetting::ScreenReader, on),
            ) => {
                let fence = call.fence.clone();
                let change =
                    async move { settings::write_simulator(&service, &udid, on, &*fence).await };
                self.changes.run(&call.device_id, change).await
            }
            _ => Err(PhoneToolError::UNSUPPORTED),
        }
    }

    async fn scheme_apps(&self, device_id: &str, scheme: &str) -> Option<Vec<String>> {
        let service = self.service.upgrade()?;
        match self.target(&service, device_id).await.ok()? {
            Target::Simulator(udid) => links::simulator(&*self.runner, &udid, scheme).await,
            Target::Android(serial) => links::android(&*self.runner, &serial, scheme).await,
            Target::Companion(_) => None,
        }
    }
}

#[cfg(all(test, unix))]
#[path = "phone_tools_tests.rs"]
mod tests;

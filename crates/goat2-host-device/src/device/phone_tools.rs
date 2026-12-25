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
}

fn refused(code: &'static str) -> PhoneToolError {
    PhoneToolError::refused(code)
}

/// A file that may have been saved is no input to the screen, so it does not end the session as an
/// unknown touch would. The code says that nobody knows.
fn file_error(err: &BridgeError) -> PhoneToolError {
    if err.maybe_sent {
        return PhoneToolError {
            code: "file_outcome_unknown",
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
                let files = session.files().await.map_err(|e| file_error(&e))?;
                let rows: Vec<Value> = files
                    .iter()
                    .map(|f| {
                        json!({ "id": f.id, "name": f.name, "size": f.size, "sharedAtMs": f.shared_at_ms })
                    })
                    .collect();
                Ok(json!({ "files": rows }))
            }
            PhoneToolRequest::FilePull { id } => {
                let (file, bytes) = session.read_file(&id).await.map_err(|e| file_error(&e))?;
                let path = save_private(&self.files, &file.id, &file.name, &bytes)
                    .map_err(|_| refused("file_save_failed"))?;
                Ok(json!({ "path": path, "name": file.name, "size": file.size }))
            }
            PhoneToolRequest::FileRemove { id } => {
                session
                    .remove_file(&id, lease?)
                    .await
                    .map_err(|e| file_error(&e))?;
                Ok(json!({ "removed": id }))
            }
            PhoneToolRequest::FilePush { path, name } => {
                let bytes = std::fs::read(path).map_err(|_| refused("file_not_found"))?;
                let saved = session
                    .put_file(&name, &bytes, lease?)
                    .await
                    .map_err(|e| file_error(&e))?;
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
                settings::write_android(runner, &serial, setting, on).await
            }
            (
                Target::Simulator(udid),
                PhoneToolRequest::ReadSetting(PhoneSetting::ScreenReader),
            ) => settings::read_simulator(&service, &udid).await,
            (
                Target::Simulator(udid),
                PhoneToolRequest::WriteSetting(PhoneSetting::ScreenReader, on),
            ) => settings::write_simulator(&service, &udid, on).await,
            _ => Err(PhoneToolError::UNSUPPORTED),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "phone_tools_tests.rs"]
mod tests;

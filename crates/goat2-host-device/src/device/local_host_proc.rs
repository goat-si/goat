//! Process lifecycle helpers for `LocalDeviceHost`: loopback port reservation, `/readyz`
//! polling, `hub.json` persistence, orphan reaping, and graceful shutdown.

use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Child;

use super::{DeviceError, LOCAL_DEVICE_HOST_ID};

const HUB_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Persisted loopback hub metadata (`<dataDir>/device/hub.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStateRecord {
    pub pid: u32,
    pub port: u16,
    pub entry_path: String,
    #[serde(default)]
    pub version: Option<String>,
    /// The executable that runs the hub, and when this record was written: on Windows, where
    /// another process's command line cannot be read, a stale hub is recognised by its image
    /// and by having been created before the record (a reused pid was created after it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_at_ms: Option<u64>,
}

pub(crate) fn spawn_output_drain<R>(reader: R, pid: u32, stream_name: &'static str)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                tracing::debug!(
                    pid,
                    stream = stream_name,
                    line = trimmed,
                    "device hub output"
                );
            }
        }
    });
}

pub(crate) fn reserve_loopback_port() -> Result<u16, DeviceError> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| {
        DeviceError::host_unavailable(
            LOCAL_DEVICE_HOST_ID,
            format!("Could not reserve a loopback port for the device hub: {err}"),
        )
    })?;
    let port = listener
        .local_addr()
        .map_err(|err| {
            DeviceError::host_unavailable(
                LOCAL_DEVICE_HOST_ID,
                format!("Could not inspect reserved loopback port: {err}"),
            )
        })?
        .port();
    drop(listener);
    Ok(port)
}

pub async fn wait_for_http_ready(
    http: &reqwest::Client,
    origin: &str,
    path: &str,
    timeout: Duration,
    mut child: Option<&mut Child>,
) -> Result<(), DeviceError> {
    let url = format!("{origin}{path}");
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(ref mut proc) = child
            && let Ok(Some(status)) = proc.try_wait()
        {
            return Err(DeviceError::host_unavailable(
                LOCAL_DEVICE_HOST_ID,
                format!("Device hub exited before becoming ready (status: {status})."),
            ));
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(DeviceError::host_unavailable(
                LOCAL_DEVICE_HOST_ID,
                format!(
                    "Device hub did not answer {path} within {} seconds.",
                    timeout.as_secs()
                ),
            ));
        }

        let probe_timeout = remaining.min(Duration::from_secs(2));
        if let Ok(Ok(resp)) = tokio::time::timeout(probe_timeout, http.get(&url).send()).await
            && resp.status().is_success()
        {
            return Ok(());
        }
        tokio::time::sleep(HUB_POLL_INTERVAL.min(remaining)).await;
    }
}

pub async fn write_hub_state_record(path: &Path, record: &HubStateRecord) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let bytes = serde_json::to_vec_pretty(record)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, bytes).await?;
    if let Err(err) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    Ok(())
}

pub async fn read_hub_state_record(path: &Path) -> Option<HubStateRecord> {
    let raw = tokio::fs::read_to_string(path).await.ok()?;
    serde_json::from_str(&raw).ok()
}

/// Reap an orphaned loopback hub only after confirming its PID is alive AND matches `entry_path`.
pub async fn reap_stale_hub(hub_state_path: &Path) {
    let Some(record) = read_hub_state_record(hub_state_path).await else {
        return;
    };
    #[cfg(windows)]
    if record.pid > 1 && terminate_stale_windows_hub(&record) {
        tracing::warn!(
            pid = record.pid,
            port = record.port,
            "Stopped a device hub left behind by a previous host"
        );
    }
    #[cfg(not(windows))]
    if record.pid > 1
        && is_pid_alive(record.pid)
        && pid_matches_entry_path(record.pid, &record.entry_path).await
    {
        tracing::warn!(
            pid = record.pid,
            port = record.port,
            "Stopping a device hub left behind by a previous host"
        );
        send_sigterm(record.pid);
    }
    let _ = tokio::fs::remove_file(hub_state_path).await;
}

/// Whether a Windows process is the stale hub `record` names: the same executable, created no
/// later than the record was written. Records from older hosts carry neither and match nothing.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn stale_hub_identity_matches(
    record: &HubStateRecord,
    image: &Path,
    created_unix_ms: u64,
) -> bool {
    let (Some(node_path), Some(written_at_ms)) = (&record.node_path, record.written_at_ms) else {
        return false;
    };
    let same_image = if cfg!(windows) {
        image
            .to_string_lossy()
            .eq_ignore_ascii_case(&Path::new(node_path).to_string_lossy())
    } else {
        image == Path::new(node_path)
    };
    same_image && created_unix_ms <= written_at_ms
}

#[cfg(windows)]
fn terminate_stale_windows_hub(record: &HubStateRecord) -> bool {
    goat2_engine_api::windows_process::terminate_if(record.pid, |identity| {
        stale_hub_identity_matches(record, &identity.image, identity.created_unix_ms)
    })
}

/// Check whether a process command line contains `entry_path` without ever logging or returning it.
#[cfg(not(windows))]
async fn pid_matches_entry_path(pid: u32, entry_path: &str) -> bool {
    if entry_path.is_empty() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(bytes) = tokio::fs::read(format!("/proc/{pid}/cmdline")).await {
            let needle = entry_path.as_bytes();
            return bytes.windows(needle.len()).any(|w| w == needle);
        }
        false
    }
    #[cfg(target_os = "macos")]
    {
        let pid_str = pid.to_string();
        let Ok(ps) = goat2_engine_api::vault_fence::program::system("ps") else {
            return false;
        };
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_engine_api::spawn_guard::tokio_output(
                tokio::process::Command::new(ps)
                    .args(["-o", "command=", "-p", &pid_str])
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true),
            ),
        )
        .await;
        match output {
            Ok(Ok(out)) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).contains(entry_path)
            }
            _ => false,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (pid, entry_path);
        false
    }
}

pub(crate) fn is_child_alive(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: `kill(pid, 0)` performs a standard POSIX liveness probe with no signal sent.
        let rc = unsafe { libc::kill(raw_pid, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        goat2_engine_api::windows_process::is_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

fn send_sigterm(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(raw_pid) = i32::try_from(pid)
            && raw_pid > 1
        {
            // SAFETY: Sending SIGTERM to a validated child/orphaned hub PID.
            unsafe {
                libc::kill(raw_pid, libc::SIGTERM);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

/// Stop a spawned child cleanly via SIGTERM -> grace period -> SIGKILL.
pub async fn terminate_child_gracefully(child: &mut Child, pid: u32, grace: Duration) {
    if !is_child_alive(child) {
        return;
    }
    if pid > 1 {
        send_sigterm(pid);
    }
    if tokio::time::timeout(grace, child.wait()).await.is_ok() {
        return;
    }
    let _ = child.kill().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
}

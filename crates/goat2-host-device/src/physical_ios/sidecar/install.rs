//! Python virtual environment provisioning and bridge script staging for [`SidecarBackend`].

use super::super::PhysicalIosError;
use super::{
    EMBEDDED_BRIDGE_SCRIPT, PILLOW_PIN, PMD_PYTCP_PIN, PYAV_PIN, PYMOBILEDEVICE3_PIN,
    SIDECAR_PIP_INSTALL_TIMEOUT, SIDECAR_PROBE_TIMEOUT, SIDECAR_VENV_TIMEOUT, SidecarBackend,
    SidecarResult, digest, sidecar_command, unavailable,
};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;
use uuid::Uuid;

fn venv_python(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    })
}

/// Dependency-only manifest; bridge script updates do not invalidate the venv.
fn deps_manifest(install_mjpeg_fallback: bool) -> Value {
    json!({
        "pymobiledevice3": PYMOBILEDEVICE3_PIN,
        "pmd-pytcp": PMD_PYTCP_PIN,
        "pillow": PILLOW_PIN,
        "av": install_mjpeg_fallback.then_some(PYAV_PIN),
    })
}

pub fn is_sidecar_venv_installed(data_dir: &Path, install_mjpeg_fallback: bool) -> bool {
    let venv = data_dir.join("tools/physical-ios/venv");
    venv_python(&venv).is_file()
        && fs::read(venv.join("manifest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .as_ref()
            == Some(&deps_manifest(install_mjpeg_fallback))
}

struct InstallLock(PathBuf);
impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl SidecarBackend {
    pub(super) fn tools_dir(&self) -> PathBuf {
        self.config.data_dir.join("tools/physical-ios")
    }

    pub fn is_venv_installed(&self) -> bool {
        is_sidecar_venv_installed(&self.config.data_dir, self.config.install_mjpeg_fallback)
    }

    pub fn ensure_bridge_script(&self) -> Result<PathBuf, PhysicalIosError> {
        let dir = self.tools_dir();
        fs::create_dir_all(&dir).map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let script = dir.join("bridge_script.py");
        let want = digest(EMBEDDED_BRIDGE_SCRIPT.as_bytes());
        if fs::read(&script).ok().map(|b| digest(&b)).as_deref() == Some(want.as_str()) {
            return Ok(script);
        }
        let temp = dir.join(format!(".bridge-{}", Uuid::new_v4()));
        fs::write(&temp, EMBEDDED_BRIDGE_SCRIPT)
            .map_err(|_| unavailable("Cannot write bridge script"))?;
        if fs::read(&temp).map(|v| digest(&v)).ok().as_deref() != Some(want.as_str()) {
            let _ = fs::remove_file(&temp);
            return Err(unavailable("Bridge script verification failed"));
        }
        #[cfg(windows)]
        if script.exists() {
            let _ = fs::remove_file(&script);
        }
        fs::rename(&temp, &script).map_err(|_| unavailable("Cannot publish bridge script"))?;
        Ok(script)
    }

    pub async fn ensure_installed(&self) -> Result<PathBuf, PhysicalIosError> {
        let mut rx = self.stop_tx.subscribe();
        self.ensure_installed_cancellable(&mut rx).await
    }

    pub(super) async fn ensure_installed_cancellable(
        &self,
        rx: &mut watch::Receiver<u64>,
    ) -> SidecarResult<PathBuf> {
        if rx.has_changed().unwrap_or(true) {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        let dir = self.tools_dir();
        fs::create_dir_all(&dir).map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let lock_path = dir.join(".install.lock");
        // Recover only clearly stale locks (>30m old) without breaking active installers.
        if let Ok(meta) = fs::metadata(&lock_path)
            && let Ok(modified) = meta.modified()
            && modified
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(30 * 60))
        {
            let _ = fs::remove_file(&lock_path);
        }
        let mut lock = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|_| unavailable("Sidecar installation is locked"))?;
        let _guard = InstallLock(lock_path);
        writeln!(lock, "{}", std::process::id())
            .map_err(|_| unavailable("Cannot write installer lock"))?;
        let venv = dir.join("venv");
        let manifest = deps_manifest(self.config.install_mjpeg_fallback);
        let valid = self.is_venv_installed();
        if !valid {
            let stage = dir.join(format!(".venv-staging-{}", Uuid::new_v4()));
            let result = self.install_venv(&stage, &manifest, rx).await;
            if let Err(e) = result {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            // Atomically replace any mismatched/outdated venv without breaking existing installs.
            let backup = if venv.exists() {
                let old = dir.join(format!(".venv-old-{}", Uuid::new_v4()));
                fs::rename(&venv, &old)
                    .map_err(|_| unavailable("Cannot rotate outdated sidecar environment"))?;
                Some(old)
            } else {
                None
            };
            if fs::rename(&stage, &venv).is_err() {
                if let Some(old) = backup {
                    let _ = fs::rename(&old, &venv);
                }
                let _ = fs::remove_dir_all(&stage);
                return Err(unavailable("Cannot publish sidecar environment"));
            }
            if let Some(old) = backup {
                let _ = fs::remove_dir_all(&old);
            }
        }
        self.ensure_bridge_script()?;
        Ok(venv_python(&venv))
    }

    async fn install_venv(
        &self,
        stage: &Path,
        manifest: &Value,
        rx: &mut watch::Receiver<u64>,
    ) -> SidecarResult<()> {
        if rx.has_changed().unwrap_or(true) {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        let start_epoch = *rx.borrow();
        let candidates = if cfg!(windows) {
            ["python", "py"]
        } else {
            ["python3", "python"]
        };
        let mut selected = None;
        for name in candidates {
            let mut check = sidecar_command(name);
            check.args([
                "-c",
                "import sys; sys.exit(0 if sys.version_info >= (3,10) else 1)",
            ]);
            let status = self
                .run_cancellable(&mut check, start_epoch, rx, SIDECAR_PROBE_TIMEOUT)
                .await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if status.is_ok_and(|s| s.success()) {
                selected = Some(name);
                break;
            }
        }
        let used_uv = if let Some(python) = selected {
            self.execute(
                sidecar_command(python).args(["-m", "venv"]).arg(stage),
                start_epoch,
                rx,
                SIDECAR_VENV_TIMEOUT,
            )
            .await?;
            false
        } else {
            let status = self
                .run_cancellable(
                    sidecar_command("uv").arg("--version"),
                    start_epoch,
                    rx,
                    SIDECAR_PROBE_TIMEOUT,
                )
                .await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if !status.is_ok_and(|s| s.success()) {
                return Err(unavailable("Compatible Python 3.10+ or uv not found"));
            }
            self.execute(
                sidecar_command("uv")
                    .args(["venv", "--no-python-downloads", "--python", ">=3.10"])
                    .arg(stage),
                start_epoch,
                rx,
                SIDECAR_VENV_TIMEOUT,
            )
            .await?;
            true
        };
        let mut pip = if used_uv {
            let mut c = sidecar_command("uv");
            c.args(["pip", "install", "--python"])
                .arg(venv_python(stage));
            c
        } else {
            let mut c = sidecar_command(venv_python(stage));
            c.args(["-m", "pip", "install"]);
            c
        };
        pip.args([PYMOBILEDEVICE3_PIN, PMD_PYTCP_PIN, PILLOW_PIN]);
        if self.config.install_mjpeg_fallback {
            pip.arg(PYAV_PIN);
        }
        self.execute(&mut pip, start_epoch, rx, SIDECAR_PIP_INSTALL_TIMEOUT)
            .await?;
        fs::write(
            stage.join("manifest.json"),
            serde_json::to_vec(manifest)
                .map_err(|_| unavailable("Cannot serialize sidecar manifest"))?,
        )
        .map_err(|_| unavailable("Cannot write sidecar manifest"))?;
        Ok(())
    }
}

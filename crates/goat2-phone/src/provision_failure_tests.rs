//! #5820: a sidecar that cannot start (the Ubuntu 22.04 glibc loader failure) must surface a
//! classified pre-dispatch failure, and a failed install must never wedge the next attempt.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use crate::pin::ArchiveDescriptor;
use crate::provision::{
    ProvisionError, ProvisionOps, ProvisionRequest, SystemProvisionOps, TargetPlatform,
    cache_dir_for, provision_sidecar_with_ops, sha256_file_sync,
};
use crate::{PhoneError, SidecarFailure, SidecarFailureKind};

/// Loader output of the pinned v0.1.0-alpha.14 Linux binary on Ubuntu 22.04 (glibc 2.35).
const JAMMY_LOADER_SCRIPT: &str = "#!/bin/sh
/bin/cat >&2 <<EOF
$0: /lib/x86_64-linux-gnu/libc.so.6: version \\`GLIBC_2.38' not found (required by $0)
$0: /lib/x86_64-linux-gnu/libc.so.6: version \\`GLIBC_2.39' not found (required by $0)
EOF
exit 1
";

fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn version_check_classifies_glibc_loader_failure_from_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("agent-iphone");
    write_executable(&exe, JAMMY_LOADER_SCRIPT);

    let err = SystemProvisionOps
        .read_sidecar_version(&exe)
        .await
        .expect_err("a binary that cannot load must fail the version check");
    let ProvisionError::Unrunnable(failure) = &err else {
        panic!("expected Unrunnable, got {err:?}");
    };
    assert_eq!(failure.kind, SidecarFailureKind::HostAbi);
    assert_eq!(failure.detail(), "glibc_2_39_required");

    let phone: PhoneError = err.into();
    let PhoneError::Transport(message) = &phone else {
        panic!("provisioning failures stay transport errors: {phone:?}");
    };
    assert!(
        !message.contains(dir.path().to_str().unwrap()),
        "the loader's paths must not leak: {message}"
    );
    assert_eq!(
        SidecarFailure::from_phone_error(&phone).map(|f| f.detail().to_owned()),
        Some("glibc_2_39_required".to_owned())
    );
}

#[tokio::test]
async fn version_check_reports_plain_exit_code_and_spawn_failure() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("agent-iphone");
    write_executable(&exe, "#!/bin/sh\necho boom >&2\nexit 3\n");
    let err = SystemProvisionOps
        .read_sidecar_version(&exe)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ProvisionError::Unrunnable(f)
            if f.kind == SidecarFailureKind::Launch && f.detail() == "exit_status_3"),
        "{err:?}"
    );

    let garbage = dir.path().join("not-an-executable");
    write_executable(&garbage, "");
    std::fs::write(&garbage, [0x7f, b'E', b'L', b'F', 0, 0, 0, 0]).unwrap();
    let err = SystemProvisionOps
        .read_sidecar_version(&garbage)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ProvisionError::Unrunnable(f) if f.kind == SidecarFailureKind::HostAbi),
        "a truncated ELF is an executable-format failure: {err:?}"
    );
}

/// Serves a real tar.gz holding `agent-iphone` and fails the version check like Jammy's loader.
struct UnrunnableInstallOps {
    archive: std::path::PathBuf,
    downloads: AtomicUsize,
    version_checks: AtomicUsize,
}

#[async_trait]
impl ProvisionOps for UnrunnableInstallOps {
    async fn download_to_file(
        &self,
        _url: &str,
        dest_file: &Path,
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        std::fs::copy(&self.archive, dest_file).map_err(|e| ProvisionError::Io(e.to_string()))?;
        sha256_file_sync(dest_file)
    }

    async fn read_sidecar_version(&self, _exe: &Path) -> Result<String, ProvisionError> {
        self.version_checks.fetch_add(1, Ordering::SeqCst);
        Err(ProvisionError::Unrunnable(
            crate::sidecar_failure::classify_exit(
                "x: version `GLIBC_2.39' not found (required by x)",
                Some(1),
            ),
        ))
    }
}

#[tokio::test]
async fn failed_version_check_releases_install_lock_and_leaves_no_partial_install() {
    let dir = tempfile::tempdir().unwrap();
    let staging = dir.path().join("staging");
    let payload = staging.join("agent-iphone-test-linux-x86_64");
    std::fs::create_dir_all(&payload).unwrap();
    write_executable(&payload.join("agent-iphone"), JAMMY_LOADER_SCRIPT);
    let archive_path = dir.path().join("agent-iphone-test-linux-x86_64.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive_path)
        .arg("-C")
        .arg(&staging)
        .arg("agent-iphone-test-linux-x86_64")
        .status()
        .unwrap();
    assert!(status.success());
    let sha: &'static str = Box::leak(sha256_file_sync(&archive_path).unwrap().into_boxed_str());

    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let platform = TargetPlatform::LinuxX86_64;
    let req = ProvisionRequest {
        data_dir: &data_dir,
        host_exe: None,
        platform,
        auto_install: true,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: Some(ArchiveDescriptor {
            name: "agent-iphone-test-linux-x86_64.tar.gz",
            sha256: Some(sha),
        }),
    };
    let ops = UnrunnableInstallOps {
        archive: archive_path,
        downloads: AtomicUsize::new(0),
        version_checks: AtomicUsize::new(0),
    };

    for attempt in 1..=2 {
        let err = tokio::time::timeout(
            Duration::from_secs(30),
            provision_sidecar_with_ops(&req, &ops),
        )
        .await
        .unwrap_or_else(|_| panic!("attempt {attempt} wedged on the install lock"))
        .expect_err("an unrunnable sidecar must not install");
        assert!(
            matches!(&err, ProvisionError::Unrunnable(f) if f.detail() == "glibc_2_39_required"),
            "attempt {attempt}: {err:?}"
        );
        assert_eq!(ops.downloads.load(Ordering::SeqCst), attempt);
    }

    let cache_dir = cache_dir_for(&data_dir, platform);
    assert!(
        !cache_dir.join("agent-iphone").exists(),
        "an unrunnable binary must not reach the verified cache"
    );
    let version_dir = cache_dir.parent().unwrap();
    let leftovers: Vec<String> = std::fs::read_dir(version_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".part-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "partial install dirs left: {leftovers:?}"
    );

    let lock_path = version_dir.join(format!("{}.install.lock", platform.key()));
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("lock file exists after an attempt");
    lock.try_lock()
        .expect("the install lock must be released after a failed version check");
}

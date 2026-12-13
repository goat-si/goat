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
    // Written by a separate process: a sibling test thread forking while this process held the
    // file open for writing would make running it fail with "text file busy" (ETXTBSY), which the
    // version check reports as a launch failure instead of the loader's own error.
    let src = path.with_extension("src");
    std::fs::write(&src, body).unwrap();
    let mut cp = std::process::Command::new("cp");
    cp.arg(&src).arg(path);
    let copied = goat2_engine_api::spawn_guard::spawn_locked(|| cp.spawn())
        .and_then(|mut child| child.wait())
        .unwrap();
    assert!(copied.success());
    std::fs::remove_file(&src).unwrap();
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
    write_executable(&garbage, "\u{7f}ELF\0\0\0\0");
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
    /// While true the binary prints the pinned version; while false it fails like Jammy's loader.
    runnable: std::sync::atomic::AtomicBool,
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
        if self.runnable.load(Ordering::SeqCst) {
            return Ok(format!("agent-iphone {}", crate::pin::SIDECAR_VERSION));
        }
        Err(ProvisionError::Unrunnable(
            crate::sidecar_failure::classify_exit(
                "x: version `GLIBC_2.39' not found (required by x)",
                Some(1),
            ),
        ))
    }
}

/// Builds a real tar.gz holding `agent-iphone` and returns it with its SHA-256.
fn test_archive(dir: &Path) -> (std::path::PathBuf, &'static str) {
    let staging = dir.join("staging");
    let payload = staging.join("agent-iphone-test-linux-x86_64");
    std::fs::create_dir_all(&payload).unwrap();
    write_executable(&payload.join("agent-iphone"), JAMMY_LOADER_SCRIPT);
    let archive_path = dir.join("agent-iphone-test-linux-x86_64.tar.gz");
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
    (archive_path, sha)
}

fn test_request<'a>(
    data_dir: &'a Path,
    sha: &'static str,
    auto_install: bool,
) -> ProvisionRequest<'a> {
    ProvisionRequest {
        data_dir,
        host_exe: None,
        platform: TargetPlatform::LinuxX86_64,
        auto_install,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: Some(ArchiveDescriptor {
            name: "agent-iphone-test-linux-x86_64.tar.gz",
            sha256: Some(sha),
        }),
    }
}

/// A verified cached binary that cannot load here reports why instead of "not provisioned"
/// (and without downloading the same bytes again).
#[tokio::test]
async fn verified_cache_that_cannot_load_reports_the_host_abi_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (archive_path, sha) = test_archive(dir.path());
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let ops = UnrunnableInstallOps {
        archive: archive_path,
        downloads: AtomicUsize::new(0),
        version_checks: AtomicUsize::new(0),
        runnable: std::sync::atomic::AtomicBool::new(true),
    };
    provision_sidecar_with_ops(&test_request(&data_dir, sha, true), &ops)
        .await
        .expect("installs while the binary runs");
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 1);

    ops.runnable.store(false, Ordering::SeqCst);
    for auto_install in [false, true] {
        let err = provision_sidecar_with_ops(&test_request(&data_dir, sha, auto_install), &ops)
            .await
            .expect_err("the cached binary cannot load");
        assert!(
            matches!(&err, ProvisionError::Unrunnable(f) if f.detail() == "glibc_2_39_required"),
            "auto_install={auto_install}: {err:?}"
        );
    }
    assert_eq!(
        ops.downloads.load(Ordering::SeqCst),
        1,
        "no re-download of a verified binary that cannot load"
    );
}

#[tokio::test]
async fn failed_version_check_releases_install_lock_and_leaves_no_partial_install() {
    let dir = tempfile::tempdir().unwrap();
    let (archive_path, sha) = test_archive(dir.path());

    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let platform = TargetPlatform::LinuxX86_64;
    let req = test_request(&data_dir, sha, true);
    let ops = UnrunnableInstallOps {
        archive: archive_path,
        downloads: AtomicUsize::new(0),
        version_checks: AtomicUsize::new(0),
        runnable: std::sync::atomic::AtomicBool::new(false),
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

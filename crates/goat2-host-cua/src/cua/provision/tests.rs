use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct MockProvisionOps {
    archive_bytes: Vec<u8>,
    reported_sha_override: Option<String>,
    version_reply: String,
    download_calls: AtomicUsize,
    version_calls: AtomicUsize,
    download_delay: Duration,
}

impl MockProvisionOps {
    fn new(archive_bytes: Vec<u8>) -> Self {
        Self {
            archive_bytes,
            reported_sha_override: None,
            version_reply: expected_version_line(),
            download_calls: AtomicUsize::new(0),
            version_calls: AtomicUsize::new(0),
            download_delay: Duration::ZERO,
        }
    }
}

#[async_trait]
impl ProvisionOps for MockProvisionOps {
    async fn download_to_file(
        &self,
        url: &str,
        dest_file: &Path,
        max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        validate_https_url(url)?;
        self.download_calls.fetch_add(1, Ordering::SeqCst);
        if !self.download_delay.is_zero() {
            tokio::time::sleep(self.download_delay).await;
        }
        if self.archive_bytes.len() as u64 > max_bytes {
            return Err(ProvisionError::DownloadTooLarge { max_bytes });
        }
        let mut file = create_private_file(dest_file)?;
        file.write_all(&self.archive_bytes)
            .map_err(|e| ProvisionError::Io(e.to_string()))?;
        let actual = hex_lower(&Sha256::digest(&self.archive_bytes));
        Ok(self.reported_sha_override.clone().unwrap_or(actual))
    }

    async fn read_driver_version(&self, _driver_exe: &Path) -> Result<String, ProvisionError> {
        self.version_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.version_reply.clone())
    }
}

/// Builds a minimal uncompressed (STORE) ZIP archive in pure Rust for cross-OS unit tests.
fn build_store_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, content, unix_mode) in entries {
        let local_offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let size = content.len() as u32;
        let crc = crc32_ieee(content);

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method = STORE
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(content);

        // Central directory header
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by Unix
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&(unix_mode << 16).to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    // EOCD
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn seed_required_files(root: &Path, platform: TargetPlatform) {
    for rel in platform.required_entries() {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("payload-{rel}")).unwrap();
    }
}

fn write_valid_manifest(root: &Path, platform: TargetPlatform) {
    let mut files = BTreeMap::new();
    for rel in platform.required_entries() {
        files.insert(
            (*rel).to_owned(),
            sha256_file_sync(&root.join(rel)).unwrap(),
        );
    }
    let archive = platform.archive();
    let manifest = VerifiedCacheManifest {
        driver_version: pin::DRIVER_VERSION.to_owned(),
        platform: platform.key().to_owned(),
        archive_name: archive.name.to_owned(),
        archive_sha256: archive.sha256.to_owned(),
        files,
    };
    std::fs::write(
        root.join(VERIFIED_MANIFEST_FILE),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

#[test]
fn url_and_archive_path_validators_reject_traversal_and_non_https() {
    assert_eq!(
        archive_download_url(pin::LINUX_X86_64),
        "https://github.com/goat-si/goat-cu/releases/download/\
             cua-driver-rs-v0.73.1-goat.15/cua-driver-rs-0.73.1-goat.15-linux-x86_64-binary.tar.gz"
    );
    assert_eq!(
        RELEASE_DOWNLOAD_BASE_URL,
        format!(
            "https://github.com/{}/releases/download",
            pin::RELEASES_REPO
        )
    );
    assert!(
        validate_https_url("https://github.com/goat-si/goat-cu/releases/download/tag/a.tar.gz")
            .is_ok()
    );
    for bad_url in [
        "http://github.com/a.tar.gz",
        "file:///etc/passwd",
        "https://",
        "https://example.com/a b",
        "https://example.com/a\nb",
    ] {
        assert!(
            matches!(
                validate_https_url(bad_url),
                Err(ProvisionError::InvalidUrl(_))
            ),
            "{bad_url}"
        );
    }

    assert!(validate_archive_entry_path("cua-driver").is_ok());
    assert!(validate_archive_entry_path("wayland-helper/winrects@cua/metadata.json").is_ok());
    for bad_path in [
        "../evil",
        "a/../../evil",
        "/etc/passwd",
        "C:\\Windows\\system32\\cmd.exe",
        "a\\b",
        "good\0bad",
    ] {
        assert!(
            matches!(
                validate_archive_entry_path(bad_path),
                Err(ProvisionError::UnsafeArchiveEntry(_))
            ),
            "{bad_path}"
        );
    }
}

#[test]
fn zip_validator_rejects_zip_slip_and_symlinks_before_extraction() {
    let dir = tempfile::tempdir().unwrap();

    let slip = dir.path().join("slip.zip");
    std::fs::write(
        &slip,
        build_store_zip(&[("../escape.txt", b"boom", 0o100644)]),
    )
    .unwrap();
    assert!(matches!(
        validate_zip_archive(&slip),
        Err(ProvisionError::UnsafeArchiveEntry(_))
    ));

    let sym = dir.path().join("symlink.zip");
    std::fs::write(
        &sym,
        build_store_zip(&[("cua-driver.exe", b"/etc/passwd", 0o120777)]),
    )
    .unwrap();
    assert!(matches!(
        validate_zip_archive(&sym),
        Err(ProvisionError::UnsafeArchiveEntry(_))
    ));

    let ok = dir.path().join("ok.zip");
    std::fs::write(
        &ok,
        build_store_zip(&[
            ("cua-driver.exe", b"mz-driver", 0o100755),
            ("cua-cursor-theme.exe", b"mz-theme", 0o100755),
            ("cua-driver-uia.exe", b"mz-uia", 0o100755),
        ]),
    )
    .unwrap();
    assert!(validate_zip_archive(&ok).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn tar_gz_validator_rejects_symlinks_and_hardlinks_before_extraction() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("real"), b"hello").unwrap();

    // Symlink inside tar.gz
    std::os::unix::fs::symlink("real", src.join("link")).unwrap();
    let sym_tar = dir.path().join("sym.tar.gz");
    let status = std::process::Command::new("tar")
        .args(["-czf"])
        .arg(&sym_tar)
        .args(["-C"])
        .arg(&src)
        .args(["real", "link"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(matches!(
        validate_tar_gz_archive(&sym_tar).await,
        Err(ProvisionError::UnsafeArchiveEntry(_))
    ));

    // Hardlink inside tar.gz
    std::fs::remove_file(src.join("link")).unwrap();
    std::fs::hard_link(src.join("real"), src.join("hard")).unwrap();
    let hard_tar = dir.path().join("hard.tar.gz");
    let status = std::process::Command::new("tar")
        .args(["-czf"])
        .arg(&hard_tar)
        .args(["-C"])
        .arg(&src)
        .args(["real", "hard"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(matches!(
        validate_tar_gz_archive(&hard_tar).await,
        Err(ProvisionError::UnsafeArchiveEntry(_))
    ));
}

#[tokio::test]
async fn packaged_windows_build_fails_closed_when_cua_driver_uia_companion_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("app/resources/bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let host_exe = bin_dir.join("goat2-host.exe");
    std::fs::write(&host_exe, b"host").unwrap();
    assert!(is_packaged_host(&host_exe));

    // Present driver + cursor theme, but missing required cua-driver-uia.exe.
    std::fs::write(bin_dir.join("cua-driver.exe"), b"driver").unwrap();
    std::fs::write(bin_dir.join("cua-cursor-theme.exe"), b"theme").unwrap();

    let ops = MockProvisionOps::new(Vec::new());
    let req = ProvisionRequest {
        data_dir: &dir.path().join("data"),
        host_exe: Some(&host_exe),
        platform: TargetPlatform::WindowsX86_64,
        packaged: true,
        auto_install: true,
    };
    let err = provision_driver(&req, &ops).await.unwrap_err();
    assert!(
        matches!(&err, ProvisionError::PackagedDriverUnavailable(msg) if msg.contains("cua-driver-uia.exe")),
        "{err:?}"
    );
    // Packaged failure must never trigger network download.
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

    // Once cua-driver-uia.exe is present, bundled resolution succeeds immediately.
    std::fs::write(bin_dir.join("cua-driver-uia.exe"), b"uia").unwrap();
    let ok = provision_driver(&req, &ops).await.unwrap();
    assert_eq!(ok.source, ProvisionSource::Bundled);
    assert_eq!(ok.executable, bin_dir.join("cua-driver.exe"));
}

#[tokio::test]
async fn verified_cache_detects_tampering_and_sha256_mismatch_aborts_before_extraction() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    std::fs::create_dir_all(&cache).unwrap();
    seed_required_files(&cache, TargetPlatform::LinuxX86_64);
    write_valid_manifest(&cache, TargetPlatform::LinuxX86_64);

    let ops = MockProvisionOps::new(b"tampered-archive-bytes".to_vec());
    let req = ProvisionRequest {
        data_dir: &data_dir,
        host_exe: None,
        platform: TargetPlatform::LinuxX86_64,
        packaged: false,
        auto_install: false,
    };
    // Clean verified cache resolves without downloading.
    let resolved = provision_driver(&req, &ops).await.unwrap();
    assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

    // Tamper with cached cua-driver -> rejected when auto_install is false.
    std::fs::write(cache.join("cua-driver"), b"tampered-binary").unwrap();
    let err = provision_driver(&req, &ops).await.unwrap_err();
    assert!(matches!(err, ProvisionError::NotProvisioned(_)), "{err:?}");

    // With auto_install=true, SHA-256 mismatch on downloaded archive aborts BEFORE extraction
    // and leaves zero leftover `.part-*` directories.
    let auto_req = ProvisionRequest {
        auto_install: true,
        ..req
    };
    let err = provision_driver(&auto_req, &ops).await.unwrap_err();
    assert!(
        matches!(err, ProvisionError::Sha256Mismatch { .. }),
        "{err:?}"
    );
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

    let version_dir = data_dir.join("cua-driver").join(pin::DRIVER_VERSION);
    let leftovers: Vec<_> = std::fs::read_dir(&version_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".part-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover part dirs: {leftovers:?}");
}

#[tokio::test]
async fn corrupt_cache_self_heals_and_concurrent_installers_serialize_on_lock() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    std::fs::create_dir_all(&cache).unwrap();
    // Plant corrupt cache missing companions and manifest.
    std::fs::write(cache.join("cua-driver"), b"corrupt").unwrap();

    // Build a valid verified cache manually inside lock test to verify lock serialization +
    // double-check fast path when two callers race on the same target.
    let lock_path = data_dir.join("cua-driver").join(format!(
        ".install-{}-linux-x86_64.lock",
        pin::DRIVER_VERSION
    ));
    ensure_private_dir(lock_path.parent().unwrap()).unwrap();
    let guard = acquire_install_lock(&lock_path).await.unwrap();

    let data_clone = data_dir.clone();
    let cache_clone = cache.clone();
    let waiter = tokio::spawn(async move {
        let ops = MockProvisionOps::new(Vec::new());
        let req = ProvisionRequest {
            data_dir: &data_clone,
            host_exe: None,
            platform: TargetPlatform::LinuxX86_64,
            packaged: false,
            auto_install: true,
        };
        provision_driver(&req, &ops).await
    });

    // While lock is held, populate the valid cache as if installer #1 finished, then release.
    tokio::time::sleep(Duration::from_millis(50)).await;
    std::fs::remove_dir_all(&cache_clone).unwrap();
    std::fs::create_dir_all(&cache_clone).unwrap();
    seed_required_files(&cache_clone, TargetPlatform::LinuxX86_64);
    write_valid_manifest(&cache_clone, TargetPlatform::LinuxX86_64);
    drop(guard);

    let res = waiter.await.unwrap().unwrap();
    assert_eq!(res.source, ProvisionSource::VerifiedCache);
    assert_eq!(res.executable, cache.join("cua-driver"));
}

#[tokio::test]
async fn safe_extract_zip_and_corrupt_cache_atomic_swap_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let zip_path = dir.path().join("driver.zip");
    let zip_bytes = build_store_zip(&[
        ("cua-driver.exe", b"driver-pe", 0o100755),
        ("cua-cursor-theme.exe", b"theme-pe", 0o100755),
        ("cua-driver-uia.exe", b"uia-pe", 0o100755),
    ]);
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    let dest = dir.path().join("out");
    std::fs::create_dir_all(&dest).unwrap();
    safe_extract_archive(&zip_path, true, &dest).await.unwrap();

    let ops = Arc::new(MockProvisionOps::new(zip_bytes));
    let verified = verify_driver_directory(&dest, TargetPlatform::WindowsX86_64, ops.as_ref())
        .await
        .unwrap();
    assert_eq!(verified, dest.join("cua-driver.exe"));
    assert_eq!(ops.version_calls.load(Ordering::SeqCst), 1);

    // Full atomic install + corrupt-cache self-heal end-to-end with matching pinned SHA-256.
    let data_dir = dir.path().join("self-heal-data");
    let cache = cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("cua-driver.exe"), b"corrupted-prior").unwrap();

    let expected_sha: &'static str =
        Box::leak(hex_lower(&Sha256::digest(&ops.archive_bytes)).into_boxed_str());
    let test_archive = pin::Archive {
        name: pin::WINDOWS_X86_64.name,
        sha256: expected_sha,
    };
    let installed = atomic_install_with_archive(
        &data_dir,
        TargetPlatform::WindowsX86_64,
        test_archive,
        ops.as_ref(),
    )
    .await
    .unwrap();
    assert_eq!(installed.source, ProvisionSource::AutoInstalled);
    assert_eq!(installed.executable, cache.join("cua-driver.exe"));
    assert_eq!(std::fs::read(&installed.executable).unwrap(), b"driver-pe");
    assert!(cache.join(VERIFIED_MANIFEST_FILE).is_file());
    // Verify `.previous` rollback backup is retained and zero `.part-*` temp dirs remain.
    let version_dir = data_dir.join("cua-driver").join(pin::DRIVER_VERSION);
    let mut entries: Vec<String> = std::fs::read_dir(&version_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        vec![
            "windows-x86_64".to_owned(),
            "windows-x86_64.previous".to_owned(),
        ]
    );
    let previous = previous_cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
    assert_eq!(
        std::fs::read(previous.join("cua-driver.exe")).unwrap(),
        b"corrupted-prior"
    );
    // Subsequent verify succeeds from cache without another download.
    let cached = verify_cached_driver_with_archive(
        &cache,
        TargetPlatform::WindowsX86_64,
        test_archive,
        ops.as_ref(),
    )
    .await
    .unwrap();
    assert_eq!(cached, cache.join("cua-driver.exe"));
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);
}

struct FailOnActivePathOps {
    fail_prefix: PathBuf,
}

#[async_trait]
impl ProvisionOps for FailOnActivePathOps {
    async fn download_to_file(
        &self,
        _url: &str,
        _dest_file: &Path,
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        unreachable!()
    }

    async fn read_driver_version(&self, driver_exe: &Path) -> Result<String, ProvisionError> {
        if driver_exe.starts_with(&self.fail_prefix) {
            return Err(ProvisionError::VersionMismatch {
                expected: expected_version_line(),
                actual: "post-swap probe failed".into(),
            });
        }
        Ok(expected_version_line())
    }
}

#[tokio::test]
async fn managed_swap_rolls_back_to_previous_when_post_swap_live_probe_fails() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let dest = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    let prev = previous_cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    std::fs::create_dir_all(&dest).unwrap();
    seed_required_files(&dest, TargetPlatform::LinuxX86_64);
    std::fs::write(dest.join("cua-driver"), b"good-previous-binary").unwrap();

    let staged = dir.path().join("staged");
    std::fs::create_dir_all(&staged).unwrap();
    seed_required_files(&staged, TargetPlatform::LinuxX86_64);
    std::fs::write(staged.join("cua-driver"), b"broken-new-binary").unwrap();

    let ops = FailOnActivePathOps {
        fail_prefix: dest.clone(),
    };
    let err = swap_staged_into_cache(&staged, &dest, &prev, TargetPlatform::LinuxX86_64, &ops)
        .await
        .unwrap_err();
    assert!(matches!(err, ProvisionError::VersionMismatch { .. }));
    // Active cache must be rolled back to the prior good binary.
    assert_eq!(
        std::fs::read(dest.join("cua-driver")).unwrap(),
        b"good-previous-binary"
    );
    assert!(!prev.exists());
}

#[tokio::test]
async fn linux_appimage_ephemeral_mount_materializes_into_stable_cache() {
    assert!(is_ephemeral_appimage_mount(Path::new(
        "/tmp/.mount_GOAT2AbCdEf/resources/bin"
    )));
    assert!(is_ephemeral_appimage_mount(Path::new(
        "/var/tmp/.mount_GOAT2XyZ/bin"
    )));
    assert!(!is_ephemeral_appimage_mount(Path::new(
        "/opt/goat2/resources/bin"
    )));
    assert!(!is_ephemeral_appimage_mount(Path::new(
        "/tmp/regular-dir/bin"
    )));

    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("ephemeral-mount/resources/bin");
    let data_dir = dir.path().join("stable-data");
    std::fs::create_dir_all(&bundled).unwrap();
    seed_required_files(&bundled, TargetPlatform::LinuxX86_64);
    std::fs::write(bundled.join("cua-driver"), b"appimage-driver-v1").unwrap();

    let ops = MockProvisionOps::new(Vec::new());
    let first =
        materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
            .await
            .unwrap();
    let expected_cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    assert_eq!(first.source, ProvisionSource::BundledMaterialized);
    assert_eq!(first.root_dir, expected_cache);
    assert_eq!(first.executable, expected_cache.join("cua-driver"));
    assert_eq!(
        std::fs::read(&first.executable).unwrap(),
        b"appimage-driver-v1"
    );
    assert!(expected_cache.join(VERIFIED_MANIFEST_FILE).is_file());
    assert!(
        expected_cache
            .join("wayland-helper/winrects@cua/metadata.json")
            .is_file()
    );

    // Second call with unchanged bundle reuses the materialized cache cleanly.
    let second =
        materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
            .await
            .unwrap();
    assert_eq!(second.source, ProvisionSource::BundledMaterialized);
    assert_eq!(second.executable, expected_cache.join("cua-driver"));

    // Updating the bundled binary swaps atomically and retains `.previous` backup.
    std::fs::write(bundled.join("cua-driver"), b"appimage-driver-v2").unwrap();
    let updated =
        materialize_bundled_to_cache(&bundled, &data_dir, TargetPlatform::LinuxX86_64, &ops)
            .await
            .unwrap();
    assert_eq!(
        std::fs::read(&updated.executable).unwrap(),
        b"appimage-driver-v2"
    );
    let prev = previous_cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    assert_eq!(
        std::fs::read(prev.join("cua-driver")).unwrap(),
        b"appimage-driver-v1"
    );
}

#[test]
fn home_dir_falls_back_to_userprofile_and_homedrive_homepath() {
    use std::ffi::OsStr;
    assert_eq!(
        resolve_home_dir_from(
            Some(OsStr::new("/home/alice")),
            Some(OsStr::new(r"C:\Users\alice")),
            None,
            None,
        ),
        Some(PathBuf::from(if cfg!(windows) {
            r"C:\Users\alice"
        } else {
            "/home/alice"
        }))
    );
    assert_eq!(
        resolve_home_dir_from(None, Some(OsStr::new(r"C:\Users\alice")), None, None),
        Some(PathBuf::from(r"C:\Users\alice"))
    );
    assert_eq!(
        resolve_home_dir_from(
            Some(OsStr::new("")),
            None,
            Some(OsStr::new("C:")),
            Some(OsStr::new(r"\Users\bob")),
        ),
        Some(PathBuf::from(r"C:\Users\bob"))
    );
    assert_eq!(resolve_home_dir_from(None, None, None, None), None);
}

#[test]
fn driver_version_env_preserves_systemroot_and_windir_only() {
    let filtered = driver_version_env([
        ("SystemRoot".to_owned(), r"C:\Windows".to_owned()),
        ("WINDIR".to_owned(), r"C:\Windows".to_owned()),
        ("AWS_SECRET_ACCESS_KEY".to_owned(), "secret".to_owned()),
        ("PATH".to_owned(), "/usr/bin".to_owned()),
    ]);
    assert_eq!(filtered.len(), 2);
    assert!(
        filtered
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("SYSTEMROOT") && v == r"C:\Windows")
    );
    assert!(
        filtered
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("WINDIR") && v == r"C:\Windows")
    );
}

#[test]
fn install_lock_recovers_stale_dead_pid_and_pre_boot_locks_while_keeping_live_locks() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join(".install-live.lock");
    std::fs::write(&live, "1234\n").unwrap();
    assert!(!recover_stale_install_lock_with(&live, |p| p == 1234, || 0));
    assert!(live.is_file());

    let dead = dir.path().join(".install-dead.lock");
    std::fs::write(&dead, "999999\n").unwrap();
    assert!(recover_stale_install_lock_with(&dead, |_| false, || 0));
    assert!(!dead.exists());

    let preboot = dir.path().join(".install-preboot.lock");
    std::fs::write(&preboot, "1234\n").unwrap();
    assert!(recover_stale_install_lock_with(
        &preboot,
        |_| true,
        || u64::MAX - 10_000,
    ));
    assert!(!preboot.exists());
}

#[tokio::test]
async fn packaged_linux_without_bundled_driver_uses_verified_cache_and_opt_in_auto_install() {
    assert!(!platform_bundles_driver_in_package(
        TargetPlatform::LinuxX86_64
    ));
    assert!(!platform_bundles_driver_in_package(
        TargetPlatform::LinuxArm64
    ));
    assert!(platform_bundles_driver_in_package(
        TargetPlatform::WindowsX86_64
    ));
    assert!(platform_bundles_driver_in_package(
        TargetPlatform::WindowsArm64
    ));
    assert!(!platform_bundles_driver_in_package(
        TargetPlatform::DarwinUniversal
    ));

    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("app/resources/bin");
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let host_exe = bin_dir.join("goat2-host");
    std::fs::write(&host_exe, b"host").unwrap();
    assert!(is_packaged_host(&host_exe));

    // 1. Packaged Linux without bundled driver and without cache returns actionable
    //    NotProvisioned (instead of dead-end PackagedDriverUnavailable) when auto_install=false.
    let ops = MockProvisionOps::new(b"not-valid-archive".to_vec());
    let req = ProvisionRequest {
        data_dir: &data_dir,
        host_exe: Some(&host_exe),
        platform: TargetPlatform::LinuxX86_64,
        packaged: true,
        auto_install: false,
    };
    let err = provision_driver(&req, &ops).await.unwrap_err();
    assert!(
        matches!(&err, ProvisionError::NotProvisioned(msg) if msg.contains(AUTO_INSTALL_ENV)),
        "expected actionable NotProvisioned for packaged Linux without cache, got {err:?}"
    );
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

    // 2. With auto_install=true, packaged Linux reaches the pinned SHA-256 HTTPS installer
    //    (and rejects mismatched digests before extraction).
    let auto_req = ProvisionRequest {
        auto_install: true,
        ..req
    };
    let err = provision_driver(&auto_req, &ops).await.unwrap_err();
    assert!(
        matches!(err, ProvisionError::Sha256Mismatch { .. }),
        "expected SHA-256 verification on packaged Linux auto-install, got {err:?}"
    );
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

    // 3. Once the pinned SHA-256 verified cache is populated, packaged Linux resolves it
    //    cleanly without network activity.
    let cache = cache_dir_for(&data_dir, TargetPlatform::LinuxX86_64);
    std::fs::create_dir_all(&cache).unwrap();
    seed_required_files(&cache, TargetPlatform::LinuxX86_64);
    write_valid_manifest(&cache, TargetPlatform::LinuxX86_64);

    let resolved = provision_driver(&req, &ops).await.unwrap();
    assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
    assert_eq!(resolved.executable, cache.join("cua-driver"));
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

    // 4. If a corrupt bundled Linux driver IS present beside host_exe (missing companions),
    //    packaged Linux still fails closed with PackagedDriverUnavailable.
    std::fs::write(bin_dir.join("cua-driver"), b"incomplete-bundle").unwrap();
    let err = provision_driver(&req, &ops).await.unwrap_err();
    assert!(
        matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
        "corrupt bundled Linux driver must still fail closed: {err:?}"
    );

    // 5. Packaged Windows without bundled driver STILL fails closed even if a verified cache
    //    exists and auto_install=true.
    let win_bin = dir.path().join("win/resources/bin");
    std::fs::create_dir_all(&win_bin).unwrap();
    let win_host = win_bin.join("goat2-host.exe");
    std::fs::write(&win_host, b"win-host").unwrap();
    let win_cache = cache_dir_for(&data_dir, TargetPlatform::WindowsX86_64);
    std::fs::create_dir_all(&win_cache).unwrap();
    seed_required_files(&win_cache, TargetPlatform::WindowsX86_64);
    write_valid_manifest(&win_cache, TargetPlatform::WindowsX86_64);

    let win_req = ProvisionRequest {
        data_dir: &data_dir,
        host_exe: Some(&win_host),
        platform: TargetPlatform::WindowsX86_64,
        packaged: true,
        auto_install: true,
    };
    let err = provision_driver(&win_req, &ops).await.unwrap_err();
    assert!(
        matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
        "packaged Windows must fail closed when bundled driver is missing: {err:?}"
    );
}

#[tokio::test]
async fn packaged_macos_server_archive_without_bundled_driver_uses_verified_cache_and_opt_in_auto_install()
 {
    let dir = tempfile::tempdir().unwrap();
    let server_dir = dir.path().join("goat2-host-darwin-arm64");
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&server_dir).unwrap();
    let host_exe = server_dir.join("goat2-host");
    std::fs::write(&host_exe, b"host").unwrap();
    // Server archive layout ships runtime-manifest.json beside goat2-host without cua-driver.
    std::fs::write(server_dir.join("runtime-manifest.json"), b"{}").unwrap();
    assert!(is_packaged_host(&host_exe));

    let ops = MockProvisionOps::new(b"not-valid-archive".to_vec());
    let req = ProvisionRequest {
        data_dir: &data_dir,
        host_exe: Some(&host_exe),
        platform: TargetPlatform::DarwinUniversal,
        packaged: true,
        auto_install: false,
    };

    // 1. Without bundled driver or cache and auto_install=false, returns actionable
    //    NotProvisioned (not dead-end PackagedDriverUnavailable).
    let err = provision_driver(&req, &ops).await.unwrap_err();
    assert!(
        matches!(&err, ProvisionError::NotProvisioned(msg) if msg.contains(AUTO_INSTALL_ENV)),
        "expected actionable NotProvisioned for packaged macOS server archive, got {err:?}"
    );
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 0);

    // 2. With auto_install=true, reaches the pinned SHA-256 HTTPS installer.
    let auto_req = ProvisionRequest {
        auto_install: true,
        ..req
    };
    let err = provision_driver(&auto_req, &ops).await.unwrap_err();
    assert!(
        matches!(err, ProvisionError::Sha256Mismatch { .. }),
        "expected SHA-256 verification on packaged macOS auto-install, got {err:?}"
    );
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

    // 3. Once the pinned SHA-256 verified cache is populated, resolves cleanly without network.
    let cache = cache_dir_for(&data_dir, TargetPlatform::DarwinUniversal);
    std::fs::create_dir_all(&cache).unwrap();
    seed_required_files(&cache, TargetPlatform::DarwinUniversal);
    write_valid_manifest(&cache, TargetPlatform::DarwinUniversal);

    let resolved = provision_driver(&req, &ops).await.unwrap();
    assert_eq!(resolved.source, ProvisionSource::VerifiedCache);
    assert_eq!(resolved.executable, cache.join("cua-driver"));
    assert_eq!(ops.download_calls.load(Ordering::SeqCst), 1);

    // 4. If a bundled macOS driver IS present beside host_exe, still verify it fail-closed
    //    (e.g. a symlink or failing version probe must return PackagedDriverUnavailable).
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(cache.join("cua-driver"), server_dir.join("cua-driver"))
            .unwrap();
        let err = provision_driver(&req, &ops).await.unwrap_err();
        assert!(
            matches!(err, ProvisionError::PackagedDriverUnavailable(_)),
            "symlinked bundled macOS driver must fail closed: {err:?}"
        );
        std::fs::remove_file(server_dir.join("cua-driver")).unwrap();
    }
    seed_required_files(&server_dir, TargetPlatform::DarwinUniversal);
    let bundled = provision_driver(&req, &ops).await.unwrap();
    assert_eq!(bundled.source, ProvisionSource::Bundled);
    assert_eq!(bundled.executable, server_dir.join("cua-driver"));
}

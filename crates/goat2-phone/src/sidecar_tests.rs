use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::pin::{
    self, ArchiveDescriptor, DARWIN_ARM64, LINUX_ARM64, LINUX_X86_64, RELEASE_DOWNLOAD_BASE_URL,
    RELEASES_REPO, SIDECAR_VERSION, WINDOWS_ARM64, WINDOWS_X86_64,
};
use crate::provision::{
    ANDROID_DEX_FILE, ProvisionError, ProvisionOps, ProvisionRequest, ProvisionSource,
    TargetPlatform, VERIFIED_MANIFEST_FILE, cache_dir_for, is_packaged_host,
    provision_sidecar_with_ops, sha256_file_sync, validate_archive_entry_path, validate_https_url,
};
#[cfg(unix)]
use crate::{
    ActionEffect, CommandReceipt, DeviceDescriptor, LiveInputEvent, Orientation, PhoneError,
    Platform,
};
use crate::{
    BatchActionRequest, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand, SnapshotId,
};

struct CountingMockOps {
    downloads: AtomicUsize,
    version_output: String,
}

impl CountingMockOps {
    fn new(version_output: impl Into<String>) -> Self {
        Self {
            downloads: AtomicUsize::new(0),
            version_output: version_output.into(),
        }
    }
}

#[async_trait]
impl ProvisionOps for CountingMockOps {
    async fn download_to_file(
        &self,
        _url: &str,
        _dest_file: &Path,
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        Err(ProvisionError::DownloadFailed(
            "mock should never be called when unpinned".into(),
        ))
    }

    async fn read_sidecar_version(&self, _sidecar_exe: &Path) -> Result<String, ProvisionError> {
        Ok(self.version_output.clone())
    }
}

#[test]
fn pin_metadata_matches_public_releases_repo_and_pins_v0_1_0_alpha_14() {
    // The published v0.1.0-alpha.14 binary prints exactly this line for `--version`; provisioning
    // compares against it, so a suffixed SIDECAR_VERSION would reject every real binary.
    assert_eq!(
        format!("agent-iphone {SIDECAR_VERSION}"),
        "agent-iphone 0.1.0"
    );
    assert_eq!(pin::RELEASE_TAG, "v0.1.0-alpha.14");
    assert_eq!(RELEASES_REPO, "goat-si/agent-iphone-releases");
    assert_eq!(
        RELEASE_DOWNLOAD_BASE_URL,
        "https://github.com/goat-si/agent-iphone-releases/releases/download"
    );
    assert_eq!(pin::archive_for("macos", "aarch64"), Some(DARWIN_ARM64));
    assert_eq!(pin::archive_for("linux", "x86_64"), Some(LINUX_X86_64));
    assert_eq!(pin::archive_for("linux", "aarch64"), Some(LINUX_ARM64));
    assert_eq!(pin::archive_for("windows", "x86_64"), Some(WINDOWS_X86_64));
    assert_eq!(pin::archive_for("windows", "aarch64"), Some(WINDOWS_ARM64));
    assert_eq!(pin::archive_for("linux", "riscv64"), None);
    let expected = [
        (
            DARWIN_ARM64,
            "agent-iphone-v0.1.0-alpha.14-darwin-arm64.tar.gz",
            "bb787d799f74180743d2280515011038e28f1fe271e73b7e05bb4dd9ef12c938",
        ),
        (
            LINUX_ARM64,
            "agent-iphone-v0.1.0-alpha.14-linux-arm64.tar.gz",
            "29237292993d54fb4f1964e571a36afbec37b382ec0303a6009e865524b27150",
        ),
        (
            LINUX_X86_64,
            "agent-iphone-v0.1.0-alpha.14-linux-x86_64.tar.gz",
            "dc886446f06815775d72987877a8a1e0387de03e79f448c469237fda5c33f954",
        ),
        (
            WINDOWS_ARM64,
            "agent-iphone-v0.1.0-alpha.14-windows-arm64.zip",
            "b8898fa2dcf85bfa95c8f1e1bbb54a9f207be995efa47f8abe9a25a17901f87a",
        ),
        (
            WINDOWS_X86_64,
            "agent-iphone-v0.1.0-alpha.14-windows-x86_64.zip",
            "07b45a8efb15bbc4b4d42ee54b7efb0a1bfc91389c12162a2505df2ea9408708",
        ),
        (
            pin::ANDROID_DEX,
            "classes.dex",
            "af111cf830480f27093a19d0a234c6ef20971352db3de95c347bd734938da819",
        ),
    ];
    for (archive, expected_name, expected_sha) in expected {
        assert_eq!(archive.name, expected_name);
        let sha = archive
            .sha256
            .expect("v0.1.0-alpha.14 asset must be pinned");
        assert_eq!(sha, expected_sha);
        assert_eq!(sha.len(), 64);
        assert!(
            sha.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let url = pin::archive_download_url(archive);
        assert_eq!(
            url,
            format!(
                "https://github.com/goat-si/agent-iphone-releases/releases/download/v0.1.0-alpha.14/{expected_name}"
            )
        );
        validate_https_url(&url).unwrap();
    }
}

#[test]
fn provisioner_url_and_archive_path_validation_rejects_unsafe_inputs() {
    assert!(validate_https_url("http://example.com/a.tar.gz").is_err());
    assert!(validate_https_url("https://example.com/a b.tar.gz").is_err());
    assert!(
        validate_https_url("https://github.com/goat-si/agent-iphone-releases/a.tar.gz").is_ok()
    );

    assert!(validate_archive_entry_path("../escape").is_err());
    assert!(validate_archive_entry_path("/etc/passwd").is_err());
    assert!(validate_archive_entry_path("C:\\Windows\\cmd.exe").is_err());
    assert!(validate_archive_entry_path("foo\\bar").is_err());
    assert!(validate_archive_entry_path("agent-iphone").is_ok());
    assert!(validate_archive_entry_path("bin/agent-iphone").is_ok());
}

#[tokio::test]
async fn provisioner_fails_closed_when_unpinned_and_blocks_dev_override_on_packaged_host() {
    let dir = tempfile::tempdir().unwrap();
    let ops = CountingMockOps::new(format!("agent-iphone {SIDECAR_VERSION}"));

    // 1. Unpinned release + auto_install=true MUST fail closed without calling download_to_file.
    let unpinned_override = ArchiveDescriptor {
        name: DARWIN_ARM64.name,
        sha256: None,
    };
    let req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: None,
        platform: TargetPlatform::DarwinArm64,
        auto_install: true,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: Some(unpinned_override),
    };
    let err = provision_sidecar_with_ops(&req, &ops).await.unwrap_err();
    assert!(matches!(err, ProvisionError::UnpinnedRelease { .. }));
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 0);

    // 2. Packaged host (.app bundle) MUST refuse dev_bin_override fail-closed.
    let fake_dev_bin = dir.path().join("dev-agent-iphone");
    std::fs::write(&fake_dev_bin, b"#!/bin/sh\n").unwrap();
    let fake_dex = dir.path().join("custom.dex");
    std::fs::write(&fake_dex, b"dex-bytes").unwrap();

    let packaged_host = dir
        .path()
        .join("GOAT.app")
        .join("Contents")
        .join("MacOS")
        .join("goat2-host");
    assert!(is_packaged_host(&packaged_host));
    let packaged_req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: Some(&packaged_host),
        platform: TargetPlatform::DarwinArm64,
        auto_install: false,
        dev_bin_override: Some(fake_dev_bin.clone()),
        dev_dex_override: Some(fake_dex.clone()),
        archive_override: None,
    };
    let err = provision_sidecar_with_ops(&packaged_req, &ops)
        .await
        .unwrap_err();
    assert!(matches!(err, ProvisionError::NotProvisioned(_)));
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 0);

    // 3. Unpackaged host resolves dev_bin_override + companion dev_dex_override.
    let unpackaged_host = dir.path().join("target").join("debug").join("goat2-host");
    assert!(!is_packaged_host(&unpackaged_host));
    let dev_req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: Some(&unpackaged_host),
        platform: TargetPlatform::DarwinArm64,
        auto_install: false,
        dev_bin_override: Some(fake_dev_bin.clone()),
        dev_dex_override: Some(fake_dex.clone()),
        archive_override: None,
    };
    let resolved = provision_sidecar_with_ops(&dev_req, &ops).await.unwrap();
    assert_eq!(resolved.source, ProvisionSource::DevOverride);
    assert_eq!(resolved.executable, fake_dev_bin);
    assert_eq!(resolved.dex_path.as_deref(), Some(fake_dex.as_path()));

    // 4. Verified cache hit succeeds when manifest & binary SHA-256 match, and fails if tampered.
    let platform = TargetPlatform::LinuxX86_64;
    let cache_dir = cache_dir_for(dir.path(), platform);
    std::fs::create_dir_all(&cache_dir).unwrap();
    let cached_bin = cache_dir.join(platform.binary_file_name());
    std::fs::write(&cached_bin, b"verified-sidecar-binary").unwrap();
    let cached_dex = cache_dir.join(ANDROID_DEX_FILE);
    std::fs::write(&cached_dex, b"dex-payload").unwrap();
    let bin_sha = sha256_file_sync(&cached_bin).unwrap();
    let mut files = BTreeMap::new();
    files.insert(platform.binary_file_name().to_owned(), bin_sha);
    let archive_sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let manifest = json!({
        "sidecar_version": SIDECAR_VERSION,
        "platform": platform.key(),
        "archive_name": platform.archive().name,
        "archive_sha256": archive_sha,
        "files": files,
    });
    std::fs::write(
        cache_dir.join(VERIFIED_MANIFEST_FILE),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let pinned_override = ArchiveDescriptor {
        name: platform.archive().name,
        sha256: Some(archive_sha),
    };
    let cache_req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: None,
        platform,
        auto_install: false,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: Some(pinned_override),
    };
    let hit = provision_sidecar_with_ops(&cache_req, &ops).await.unwrap();
    assert_eq!(hit.source, ProvisionSource::VerifiedCache);
    assert_eq!(hit.executable, cached_bin);
    assert_eq!(hit.dex_path.as_deref(), Some(cached_dex.as_path()));

    // Tampering with the cached binary MUST fail verification.
    std::fs::write(&cached_bin, b"tampered-binary").unwrap();
    let tampered = provision_sidecar_with_ops(&cache_req, &ops)
        .await
        .unwrap_err();
    assert!(matches!(tampered, ProvisionError::NotProvisioned(_)));
}

#[cfg(unix)]
#[tokio::test]
async fn uds_sidecar_end_to_end_drives_devices_observe_act_control_estop_and_fail_closed() {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("agent-iphone.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let seen_methods: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_methods);
    let control_epoch: Arc<AtomicUsize> = Arc::new(AtomicUsize::new(1));
    let epoch_clone = Arc::clone(&control_epoch);

    let server_task = tokio::spawn(async move {
        let dev = DeviceDescriptor {
            device_id: "ios-uds-01".to_owned(),
            host_id: "local".to_owned(),
            platform: Platform::PhysicalIos,
            name: "UDS Mock iPhone".to_owned(),
            os_version: "27.3".to_owned(),
            transport: "usb".to_owned(),
            locked: Some(false),
            orientation: Orientation::Portrait,
            scale_factor: 3.0,
            scale_factor_estimated: false,
        };

        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            seen_clone.lock().unwrap().push(method.clone());

            let resp = match method.as_str() {
                "list_devices" | "refresh_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [dev],
                }),
                "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "status": "ready",
                        "version": SIDECAR_VERSION,
                        "devices": [dev],
                    },
                }),
                "claim_control" => {
                    let next = epoch_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "deviceId": params["deviceId"],
                            "owner": params["owner"],
                            "controlEpoch": next,
                        },
                    })
                }
                "revoke_control" => {
                    let next = epoch_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "deviceId": params["deviceId"],
                            "controlEpoch": next,
                        },
                    })
                }
                "observe" => {
                    let receipt = CommandReceipt {
                        verdict: CommandVerdict::Confirmed,
                        effect: ActionEffect::Done,
                        snapshot_id: Some(SnapshotId::new("snap_uds_0001").unwrap()),
                        error_code: None,
                        nothing_sent: false,
                        detail: json!({
                            "method": "phone.observe",
                            "deviceId": "ios-uds-01",
                            "foregroundBundle": "com.example.app",
                            "locked": false,
                            "secureScreenDetected": false,
                            "elements": [],
                        }),
                    };
                    json!({ "id": id, "ok": true, "result": receipt })
                }
                "act" => {
                    if params.get("controlEpoch").is_none() {
                        json!({
                            "id": id,
                            "ok": false,
                            "error": {
                                "code": "control_locked",
                                "message": "explicit controlEpoch required",
                            }
                        })
                    } else {
                        let receipt = CommandReceipt {
                            verdict: CommandVerdict::Confirmed,
                            effect: ActionEffect::Done,
                            snapshot_id: Some(SnapshotId::new("snap_uds_0001").unwrap()),
                            error_code: None,
                            nothing_sent: false,
                            detail: json!({
                                "method": "phone.button",
                                "button": "home",
                            }),
                        };
                        json!({ "id": id, "ok": true, "result": receipt })
                    }
                }
                "batch" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "completedSteps": 1,
                        "totalSteps": 1,
                        "halted": false,
                        "finalVerdict": "confirmed",
                        "receipts": [{
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": "snap_uds_0001",
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": { "method": "phone.observe" }
                        }]
                    }
                }),
                "live_input" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "effect": "done" }
                }),
                "list_displays" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "displays": [{ "id": 0, "primary": true }] }
                }),
                "set_display_id" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "displayId": params["displayId"] }
                }),
                "emergency_stop_all" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "stoppedDevices": 1,
                        "elapsedMs": 4,
                        "privacyCurtainActive": true,
                        "errors": []
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": "unknown method" }
                }),
            };

            let mut out = serde_json::to_vec(&resp).unwrap();
            out.push(b'\n');
            let _ = write_half.write_all(&out).await;
            let _ = write_half.flush().await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // 1. list_devices & discover_devices (refresh_devices)
    let devices = adapter.list_devices().await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_id, "ios-uds-01");

    let discovered = adapter.discover_devices().await;
    assert_eq!(discovered.devices.len(), 1);
    assert!(discovered.errors.is_empty());

    // 2. status, list_displays, set_display_id
    let status = adapter.sidecar_status().await.unwrap();
    assert_eq!(status["status"], "ready");
    let displays = adapter.list_displays("ios-uds-01").await.unwrap();
    assert_eq!(displays["displays"][0]["id"], 0);
    let set_disp = adapter.set_display_id("ios-uds-01", 0).await.unwrap();
    assert_eq!(set_disp["displayId"], 0);

    // 3. Fail-closed act without controlEpoch propagates Refused + nothing_sent = true
    let refused = adapter
        .act(
            CommandTarget::new("ios-uds-01"),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(refused.verdict, CommandVerdict::Refused);
    assert_eq!(refused.effect, ActionEffect::NotSent);
    assert!(refused.nothing_sent);
    assert_eq!(refused.error_code.as_deref(), Some("control_locked"));

    // 4. claim_control -> observe -> act -> batch -> live_input -> revoke_control
    let lease = adapter
        .claim_control("ios-uds-01", "uds-test-op")
        .await
        .unwrap();
    assert_eq!(lease.control_epoch, 2);

    let obs = adapter
        .observe(CommandTarget::with_epoch("ios-uds-01", lease.control_epoch))
        .await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_uds_0001")
    );

    let acted = adapter
        .act(
            CommandTarget::with_epoch("ios-uds-01", lease.control_epoch),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    assert_eq!(acted.verdict, CommandVerdict::Confirmed);

    let batched = adapter
        .act_batch(
            CommandTarget::with_epoch("ios-uds-01", lease.control_epoch),
            BatchActionRequest::new(vec![PhoneCommand::Observe]),
        )
        .await;
    assert_eq!(batched.final_verdict, CommandVerdict::Confirmed);
    assert_eq!(batched.completed_steps, 1);

    let eff = adapter
        .send_live_input(
            "ios-uds-01",
            lease.control_epoch,
            LiveInputEvent::TouchCancel { contact_id: 0 },
        )
        .await
        .unwrap();
    assert_eq!(eff, ActionEffect::Done);

    let revoked_epoch = adapter.revoke_control("ios-uds-01").await.unwrap();
    assert!(revoked_epoch > lease.control_epoch);

    // 5. emergency_stop_all activates global curtain and reports sidecar stopped count
    let estop = adapter.emergency_stop_all().await;
    assert_eq!(estop.stopped_devices, 1);
    assert!(estop.privacy_curtain_active);
    assert!(adapter.privacy_curtain().is_global_curtain());

    // 6. Symlink socket path MUST be refused fail-closed.
    let sym_sock = dir.path().join("symlink.sock");
    std::os::unix::fs::symlink(&sock_path, &sym_sock).unwrap();
    let sym_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sym_sock);
    let sym_err = sym_adapter.sidecar_status().await.unwrap_err();
    assert!(matches!(sym_err, PhoneError::ControlLocked(_)));

    let methods = seen_methods.lock().unwrap().clone();
    for expected in [
        "list_devices",
        "refresh_devices",
        "status",
        "list_displays",
        "set_display_id",
        "claim_control",
        "observe",
        "act",
        "batch",
        "live_input",
        "revoke_control",
        "emergency_stop_all",
    ] {
        assert!(
            methods.iter().any(|m| m == expected),
            "expected UDS method '{expected}' to be sent, got {methods:?}"
        );
    }

    server_task.abort();
}

/// What the fake daemon's `observe` receipt reports. `None` flags are omitted from the detail.
#[derive(Clone, Copy)]
#[cfg(unix)]
struct FakeObserve {
    locked: Option<bool>,
    secure: Option<bool>,
    curtain: Option<bool>,
    /// List a secure password field carrying a typed value.
    secure_field: bool,
    /// Replace the element list with a malformed shape.
    malformed_elements: Option<MalformedElements>,
    verdict: CommandVerdict,
}

#[derive(Clone, Copy, Debug)]
#[cfg(unix)]
enum MalformedElements {
    /// `elements` is a single secure element object instead of an array.
    SecureObject,
    /// `elements` is null.
    Null,
    /// `elements` is an array holding an entry that is not a valid element.
    BadEntry,
}

#[cfg(unix)]
const CLEAN_OBSERVE: FakeObserve = FakeObserve {
    locked: Some(false),
    secure: Some(false),
    curtain: Some(false),
    secure_field: false,
    malformed_elements: None,
    verdict: CommandVerdict::Confirmed,
};

/// Fake daemon `observe`: honours `includeImage` like agent-iphone's uds.rs (it attaches the
/// PNG regardless of the flags, so the client-side rules are what is tested).
#[cfg(unix)]
async fn spawn_fake_observe_daemon(
    sock_path: &Path,
    fake: FakeObserve,
) -> tokio::task::JoinHandle<()> {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let listener = UnixListener::bind(sock_path).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let include_image = req["params"]["includeImage"].as_bool().unwrap_or(false);
            let mut elements = Vec::new();
            if fake.secure_field {
                elements.push(json!({
                    "elementRef": { "snapshotId": "snap_obs_0001", "refId": "@e1" },
                    "role": "secure_text_field",
                    "label": "Password",
                    "value": "hunter2-typed-secret",
                    "bounds": { "x": 10.0, "y": 10.0, "width": 100.0, "height": 40.0 },
                    "enabled": true,
                    "isSecure": true
                }));
            }
            elements.push(json!({
                "elementRef": { "snapshotId": "snap_obs_0001", "refId": "@e2" },
                "role": "text_field",
                "label": "User",
                "value": "alice",
                "bounds": { "x": 10.0, "y": 60.0, "width": 100.0, "height": 40.0 },
                "enabled": true,
                "isSecure": false
            }));
            let elements = match fake.malformed_elements {
                None => Value::Array(elements),
                Some(MalformedElements::SecureObject) => json!({
                    "role": "secure_text_field",
                    "label": "Password",
                    "value": "hunter2-typed-secret",
                    "isSecure": true
                }),
                Some(MalformedElements::Null) => Value::Null,
                Some(MalformedElements::BadEntry) => {
                    let mut items = elements;
                    items.push(json!({ "isSecure": "yes", "label": "Password" }));
                    Value::Array(items)
                }
            };
            let mut detail = json!({
                "method": "phone.observe",
                "deviceId": "ios-obs-01",
                "snapshotId": "snap_obs_0001",
                "platform": "physical_ios",
                "orientation": "portrait",
                "foregroundBundle": "com.example.bank",
                "elements": elements,
            });
            for (key, flag) in [
                ("locked", fake.locked),
                ("secureScreenDetected", fake.secure),
                ("privacyCurtainActive", fake.curtain),
            ] {
                if let Some(flag) = flag {
                    detail[key] = Value::Bool(flag);
                }
            }
            if include_image {
                detail["screenshotBase64"] =
                    Value::String(base64::engine::general_purpose::STANDARD.encode(FAKE_PNG));
            }
            let receipt = CommandReceipt {
                verdict: fake.verdict,
                effect: ActionEffect::Done,
                snapshot_id: Some(SnapshotId::new("snap_obs_0001").unwrap()),
                error_code: None,
                nothing_sent: false,
                detail,
            };
            let resp = json!({ "id": req["id"].clone(), "ok": true, "result": receipt });
            let mut out = resp.to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    })
}

#[cfg(unix)]
const FAKE_PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-png-body";

#[cfg(unix)]
async fn capture_with(
    fake: FakeObserve,
    include: bool,
) -> Result<crate::ObserveCapture, PhoneError> {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("obs.sock");
    let server = spawn_fake_observe_daemon(&sock, fake).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let cap = adapter
        .physical_ios_driver()
        .observe_capture("ios-obs-01", include)
        .await;
    server.abort();
    cap
}

#[cfg(unix)]
#[tokio::test]
async fn observe_capture_requests_include_image_and_decodes_screenshot_when_clear() {
    let cap = capture_with(CLEAN_OBSERVE, true).await.unwrap();
    assert_eq!(cap.screenshot_png.as_deref(), Some(FAKE_PNG));
    assert_eq!(cap.lock_state, crate::LockStateReport::Unlocked);

    // Without include_screenshot no image is requested or returned.
    let no_img = capture_with(CLEAN_OBSERVE, false).await.unwrap();
    assert_eq!(no_img.screenshot_png, None);
}

#[cfg(unix)]
#[tokio::test]
async fn observe_capture_withholds_screenshot_unless_every_flag_is_explicitly_clear() {
    let cases = [
        (
            "locked",
            FakeObserve {
                locked: Some(true),
                ..CLEAN_OBSERVE
            },
        ),
        (
            "unknown lock",
            FakeObserve {
                locked: None,
                ..CLEAN_OBSERVE
            },
        ),
        (
            "secure screen",
            FakeObserve {
                secure: Some(true),
                ..CLEAN_OBSERVE
            },
        ),
        (
            "secure flag missing",
            FakeObserve {
                secure: None,
                ..CLEAN_OBSERVE
            },
        ),
        (
            "privacy curtain",
            FakeObserve {
                curtain: Some(true),
                ..CLEAN_OBSERVE
            },
        ),
        (
            "curtain flag missing",
            FakeObserve {
                curtain: None,
                ..CLEAN_OBSERVE
            },
        ),
        // Contradictory receipt: flags say clear, but a secure field is on screen.
        (
            "secure field visible",
            FakeObserve {
                secure_field: true,
                ..CLEAN_OBSERVE
            },
        ),
    ];
    for (label, fake) in cases {
        let cap = capture_with(fake, true).await.unwrap();
        assert_eq!(
            cap.screenshot_png, None,
            "{label}: screenshot must be withheld"
        );
    }

    // Malformed element lists with otherwise clear flags: never read as "no secure field".
    for malformed in [
        MalformedElements::SecureObject,
        MalformedElements::Null,
        MalformedElements::BadEntry,
    ] {
        let fake = FakeObserve {
            malformed_elements: Some(malformed),
            ..CLEAN_OBSERVE
        };
        if let Ok(cap) = capture_with(fake, true).await {
            assert_eq!(
                cap.screenshot_png, None,
                "{malformed:?}: screenshot must be withheld"
            );
        }
    }

    let refused = capture_with(
        FakeObserve {
            verdict: CommandVerdict::Refused,
            ..CLEAN_OBSERVE
        },
        true,
    )
    .await;
    assert!(
        refused.is_err(),
        "a refused observe receipt is not a capture"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn observe_capture_and_adapter_observe_redact_secure_element_values() {
    let fake = FakeObserve {
        secure_field: true,
        ..CLEAN_OBSERVE
    };
    let cap = capture_with(fake, true).await.unwrap();
    let secure = cap
        .observation
        .elements
        .iter()
        .find(|e| e.is_secure)
        .unwrap();
    assert_eq!(secure.value, None, "secure field value must be redacted");
    let plain = cap
        .observation
        .elements
        .iter()
        .find(|e| !e.is_secure)
        .unwrap();
    assert_eq!(plain.value.as_deref(), Some("alice"));

    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("obs.sock");
    let server = spawn_fake_observe_daemon(&sock, fake).await;
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let receipt = adapter.observe(CommandTarget::new("ios-obs-01")).await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed);
    let elements = receipt.detail["elements"].as_array().unwrap();
    assert_eq!(
        elements[0]["value"],
        Value::Null,
        "secure value must be cleared"
    );
    assert_eq!(elements[1]["value"], json!("alice"));
    assert!(
        !receipt.detail.to_string().contains("hunter2-typed-secret"),
        "typed secret must not survive anywhere in the receipt"
    );
    server.abort();
}

/// `act(Observe)` and `act_batch` return observation receipts too; they must be redacted the
/// same way as `observe`.
#[tokio::test]
async fn act_observe_and_batch_receipts_redact_secure_element_values() {
    use crate::{BoundingBox, ElementRef, MockPhoneDriver, ObservedElement};
    const SECRET: &str = "batch-typed-secret-9876";
    let driver = std::sync::Arc::new(MockPhoneDriver::new("mock-redact-1"));
    let snap = SnapshotId::new("snap_mock_redact").unwrap();
    driver.set_custom_elements(Some(vec![ObservedElement {
        element_ref: ElementRef::new(snap, "@e1").unwrap(),
        role: "secure_text_field".to_owned(),
        label: "Password".to_owned(),
        value: Some(SECRET.to_owned()),
        bounds: BoundingBox {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 40.0,
        },
        enabled: true,
        is_secure: true,
    }]));
    let adapter = Goat2PhoneAdapter::with_mock(driver);

    let single = adapter
        .act(CommandTarget::new("mock-redact-1"), PhoneCommand::Observe)
        .await;
    assert_eq!(single.verdict, CommandVerdict::Confirmed);
    assert!(
        !single.detail.to_string().contains(SECRET),
        "act(Observe) leaked"
    );

    let batch = adapter
        .act_batch(
            CommandTarget::new("mock-redact-1"),
            BatchActionRequest::new(vec![PhoneCommand::Observe, PhoneCommand::Observe]),
        )
        .await;
    assert_eq!(batch.receipts.len(), 2);
    for receipt in &batch.receipts {
        assert_eq!(receipt.verdict, CommandVerdict::Confirmed);
        assert!(!receipt.detail.to_string().contains(SECRET), "batch leaked");
    }
}

#[test]
fn redact_secure_element_values_clears_only_secure_values_and_drops_malformed_elements() {
    let mut detail = json!({
        "elements": [
            { "isSecure": true, "value": "pin-1234" },
            { "is_secure": true, "value": "pin-5678" },
            { "isSecure": false, "value": "visible" },
            { "value": "no-flag" }
        ]
    });
    crate::redact_secure_element_values(&mut detail);
    assert_eq!(detail["elements"][0]["value"], Value::Null);
    assert_eq!(detail["elements"][1]["value"], Value::Null);
    assert_eq!(detail["elements"][2]["value"], json!("visible"));
    assert_eq!(detail["elements"][3]["value"], json!("no-flag"));

    let mut malformed = json!({ "elements": { "isSecure": true, "value": "leak" } });
    crate::redact_secure_element_values(&mut malformed);
    assert_eq!(malformed["elements"], json!([]));
    assert_eq!(malformed["elementsMalformed"], json!(true));
    assert!(detail.get("elementsMalformed").is_none());
}

#[cfg(unix)]
#[test]
fn sidecar_socket_dir_fits_unix_sun_path_limit_and_binds_real_listener() {
    use std::os::unix::fs::PermissionsExt;

    let dir = crate::sidecar::make_uid_scoped_socket_dir().expect("create socket dir");
    let sock = dir.join("daemon.sock");
    let len = sock.as_os_str().as_encoded_bytes().len();
    let mode = std::fs::symlink_metadata(&dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let bind_res = std::os::unix::net::UnixListener::bind(&sock);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        len < 104,
        "sidecar socket path ({len} bytes) exceeds macOS 104-byte sun_path limit: {}",
        sock.display()
    );
    assert_eq!(mode, 0o700, "socket dir must be owner-only 0700");
    assert!(
        bind_res.is_ok(),
        "real UnixListener::bind failed on {}: {:?}",
        sock.display(),
        bind_res.err()
    );

    // When TMPDIR itself is too long to fit sun_path, fall back to /tmp/g2p-<hex>.
    let deep = std::path::PathBuf::from(format!("/tmp/{}", "a".repeat(80)));
    let fallback_dir =
        crate::sidecar::make_uid_scoped_socket_dir_in(&deep, "daemon.sock").expect("fallback dir");
    let fallback_sock = fallback_dir.join("daemon.sock");
    let fallback_len = fallback_sock.as_os_str().as_encoded_bytes().len();
    let fallback_mode = std::fs::symlink_metadata(&fallback_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let fallback_bind = std::os::unix::net::UnixListener::bind(&fallback_sock);
    let _ = std::fs::remove_dir_all(&fallback_dir);
    assert_eq!(
        fallback_dir.parent(),
        Some(std::path::Path::new("/tmp")),
        "expected /tmp fallback, got {}",
        fallback_dir.display()
    );
    assert!(
        fallback_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("g2p-")),
        "expected g2p-* dir name, got {}",
        fallback_dir.display()
    );
    assert!(
        fallback_len < 104,
        "fallback socket path too long: {fallback_len}"
    );
    assert_eq!(fallback_mode, 0o700);
    assert!(
        fallback_bind.is_ok(),
        "fallback bind failed: {:?}",
        fallback_bind.err()
    );
}

/// Real published `agent-iphone-v0.1.0-alpha.1` Cargo binaries print `agent-iphone 0.1.0`
/// (base semver without `-alpha.1`). The provisioner must accept that base semver after
/// archive/file SHA-256 verification while still rejecting mismatched semver versions.
#[tokio::test]
async fn provisioner_accepts_base_semver_version_for_prerelease_pin_and_rejects_mismatched_semver()
{
    let dir = tempfile::tempdir().unwrap();
    let host_dir = dir.path().join("bin");
    std::fs::create_dir_all(&host_dir).unwrap();
    let host_exe = host_dir.join("goat2-host");
    let platform = TargetPlatform::DarwinArm64;
    let bundled = host_dir.join(platform.binary_file_name());
    std::fs::write(&bundled, b"bundled-binary").unwrap();

    let base_ver = SIDECAR_VERSION.split('-').next().expect("semver has base");
    let base_ops = CountingMockOps::new(format!("agent-iphone {base_ver}"));
    let req = ProvisionRequest {
        data_dir: dir.path(),
        host_exe: Some(&host_exe),
        platform,
        auto_install: false,
        dev_bin_override: None,
        dev_dex_override: None,
        archive_override: None,
    };
    let resolved = provision_sidecar_with_ops(&req, &base_ops)
        .await
        .expect("bundled binary printing base Cargo semver must be accepted");
    assert_eq!(resolved.source, ProvisionSource::Bundled);
    assert_eq!(resolved.executable, bundled);

    let wrong_ops = CountingMockOps::new("agent-iphone 9.9.9");
    let err = provision_sidecar_with_ops(&req, &wrong_ops)
        .await
        .unwrap_err();
    assert!(
        matches!(err, ProvisionError::VersionMismatch { .. }),
        "mismatched semver must still fail closed: {err:?}"
    );
}

/// When `agent-iphone` lists shutdown simulators (`locked: null`) ahead of a booted simulator
/// (`locked: false`), `default_device_id` must prefer the booted simulator instead of returning
/// the first shutdown entry.
#[cfg(unix)]
#[tokio::test]
async fn default_device_id_prefers_booted_simulator_over_shutdown_entries() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("booted-pref.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        let devices = json!({
            "devices": [
                {
                    "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPad Air 13-inch (M4)",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": null,
                    "orientation": "landscape_left",
                    "scaleFactor": 2.0
                },
                {
                    "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPhone 17e",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": false,
                    "orientation": "portrait",
                    "scaleFactor": 3.0
                }
            ]
        });
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let resp = json!({ "id": req["id"], "ok": true, "result": devices });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let default_id = adapter
        .default_device_id()
        .await
        .expect("default_device_id should succeed");
    assert_eq!(default_id, "7F48C86F-2ED9-4006-9172-0D77F2046F44");
    server.abort();
}

#[test]
fn sidecar_config_for_data_dir_and_auto_install_override_parsing() {
    assert_eq!(
        crate::provision::parse_auto_install_override("1"),
        Some(true)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("true"),
        Some(true)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("0"),
        Some(false)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("false"),
        Some(false)
    );
    assert_eq!(
        crate::provision::parse_auto_install_override("off"),
        Some(false)
    );
    assert_eq!(crate::provision::parse_auto_install_override("maybe"), None);

    let cfg = crate::SidecarConfig::for_data_dir("/tmp/goat2-phone-test-data");
    assert_eq!(
        cfg.data_dir.as_deref(),
        Some(Path::new("/tmp/goat2-phone-test-data"))
    );
    if std::env::var_os(crate::AUTO_INSTALL_ENV).is_none() {
        assert!(
            cfg.auto_install,
            "host-rooted SidecarConfig must enable SHA-256 auto-install by default"
        );
    }
}

/// Proves that a lazily spawned `agent-iphone` sidecar (`attach_existing_socket: false`)
/// works end-to-end across `list_devices`, `default_device_id`, `describe_summary`, and
/// `emergency_stop_all` (and accepts base Cargo semver output from `--version`).
#[cfg(unix)]
#[tokio::test]
async fn lazily_spawned_sidecar_supports_list_describe_default_and_estop() {
    use std::os::unix::fs::PermissionsExt;

    let Some(platform) = TargetPlatform::current() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let host_exe = bin_dir.join("goat2-host");
    std::fs::write(&host_exe, b"stub-host").unwrap();
    let base_ver = SIDECAR_VERSION.split('-').next().expect("semver has base");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys

if len(sys.argv) >= 2 and sys.argv[1] == "--version":
    print("agent-iphone {base_ver}", flush=True)
    sys.exit(0)

sock_path = None
for i, arg in enumerate(sys.argv):
    if arg == "--socket" and i + 1 < len(sys.argv):
        sock_path = sys.argv[i + 1]
if not sock_path:
    sys.exit(2)
if os.path.exists(sock_path):
    os.unlink(sock_path)

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)
print(json.dumps({{"ready": True, "socket": sock_path}}), flush=True)

devices = [
    {{
        "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
        "hostId": "local",
        "platform": "ios_simulator",
        "name": "iPad Air 13-inch (M4)",
        "osVersion": "iOS 27.0",
        "transport": "simctl",
        "locked": None,
        "orientation": "landscape_left",
        "scaleFactor": 2.0,
    }},
    {{
        "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
        "hostId": "local",
        "platform": "ios_simulator",
        "name": "iPhone 17e",
        "osVersion": "iOS 27.0",
        "transport": "simctl",
        "locked": False,
        "orientation": "portrait",
        "scaleFactor": 3.0,
    }},
]

while True:
    conn, _ = srv.accept()
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8"))
        method = req.get("method")
        if method in ("list_devices", "refresh_devices"):
            resp = {{"id": req["id"], "ok": True, "result": {{"devices": devices}}}}
        elif method == "status":
            resp = {{"id": req["id"], "ok": False, "error": {{"code": "method_not_found", "message": "use describe"}}}}
        elif method == "describe":
            resp = {{"id": req["id"], "ok": True, "result": {{"source": "lazy-sidecar", "devices": devices}}}}
        elif method == "emergency_stop_all":
            resp = {{"id": req["id"], "ok": True, "result": {{"stoppedDevices": 1, "privacyCurtainActive": True, "errors": []}}}}
        else:
            resp = {{"id": req["id"], "ok": False, "error": {{"code": "method_not_found", "message": method}}}}
        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
"#
    );
    let sidecar_path = bin_dir.join(platform.binary_file_name());
    std::fs::write(&sidecar_path, script).unwrap();
    let mut perms = std::fs::metadata(&sidecar_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&sidecar_path, perms).unwrap();

    let sock_path = dir.path().join("lazy.sock");
    let adapter = Goat2PhoneAdapter::new(crate::Goat2PhoneConfig {
        sidecar: crate::SidecarConfig {
            socket_path: Some(sock_path),
            attach_existing_socket: false,
            data_dir: Some(dir.path().to_path_buf()),
            host_exe: Some(host_exe),
            dex_path: None,
            auto_install: false,
            request_timeout: Duration::from_secs(10),
            daemon_provider: None,
        },
        ..crate::Goat2PhoneConfig::default()
    });

    let listed = adapter.list_devices().await;
    assert_eq!(
        listed.len(),
        2,
        "lazy sidecar must return discovered devices"
    );
    assert_eq!(
        adapter.default_device_id().await.unwrap(),
        "7F48C86F-2ED9-4006-9172-0D77F2046F44",
        "default_device_id must pick booted simulator over shutdown entry"
    );
    let summary = adapter.describe_summary(None).await;
    assert_eq!(summary["source"], json!("lazy-sidecar"));

    let estop = adapter.emergency_stop_all().await;
    assert_eq!(estop.stopped_devices, 1);
    assert!(estop.privacy_curtain_active);

    adapter.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn sim11_and10_sidecar_describe_syncs_orientation_os_version_and_android_emulator_caps() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim11-and10.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_and_0001",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "emulator-5554",
                            "snapshotId": "snap_and_0001",
                            "platform": "android_emulator",
                            "orientation": "landscape_left",
                            "osVersion": "15.0 (API 35)",
                            "foregroundBundle": "com.android.settings",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                        }
                    }
                }),
                "status" | "describe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "devices": [{
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "android",
                            "transport": "adb_smart_socket",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625,
                        }],
                        "driverCapabilities": [{
                            "platform": "physical_android",
                            "supportsAxTree": true,
                            "supportsHevcStream": true,
                            "supportsHidInput": true,
                            "supportsLockState": true,
                            "supportsZeroTouchSecret": true,
                            "implemented": true,
                        }],
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let obs = adapter.observe("emulator-5554").await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);

    let summary = adapter.describe_summary(Some("emulator-5554")).await;
    assert_eq!(
        summary["devices"][0]["orientation"],
        json!("landscape_left"),
        "describe_summary must sync latest observed orientation (SIM-11): {summary}"
    );
    assert_eq!(
        summary["devices"][0]["osVersion"],
        json!("15.0 (API 35)"),
        "describe_summary must surface reported osVersion instead of placeholder 'android' (AND-10): {summary}"
    );
    let caps = summary["driverCapabilities"].as_array().unwrap();
    assert!(
        caps.iter()
            .any(|c| c["platform"] == json!("android_emulator")),
        "driverCapabilities must include android_emulator (AND-10): {summary}"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn sim01_sidecar_tap_fills_cached_snapshot_and_maps_unobserved_ref_to_stale_snapshot() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim01-snap.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let seen_act_params: std::sync::Arc<std::sync::Mutex<Vec<Value>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_srv = std::sync::Arc::clone(&seen_act_params);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let params = req["params"].clone();
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_sim_0007",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "sim-ios-01",
                            "snapshotId": "snap_sim_0007",
                            "platform": "ios_simulator",
                            "orientation": "portrait",
                            "foregroundBundle": "com.example.app",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                        }
                    }
                }),
                "act" => {
                    seen_srv.lock().unwrap().push(params.clone());
                    let snap = params["command"].get("snapshotId").and_then(Value::as_str);
                    if snap.is_none() {
                        // Simulate a sidecar returning invalid_argument or no_active_snapshot when no observe happened.
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "no_active_snapshot", "message": "observe first" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": {
                                "verdict": "confirmed",
                                "effect": "done",
                                "snapshotId": snap,
                                "errorCode": null,
                                "nothingSent": false,
                                "detail": {
                                    "method": "phone.tap",
                                    "refId": params["command"]["refId"],
                                    "snapshotId": snap,
                                }
                            }
                        })
                    }
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // 1. Before any observe(), tapping '@e6' must return Refused with stale_snapshot/no_active_snapshot
    //    (NOT unverifiable/transport_error and NOT tainting the session!).
    let before = adapter
        .act(
            CommandTarget::with_epoch("sim-ios-01", 2),
            PhoneCommand::Tap {
                ref_id: "@e6".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(before.verdict, CommandVerdict::Refused, "{before:?}");
    assert!(before.nothing_sent, "{before:?}");
    assert!(
        matches!(
            before.error_code.as_deref(),
            Some("stale_snapshot" | "no_active_snapshot")
        ),
        "expected stale_snapshot or no_active_snapshot, got: {before:?}"
    );
    assert!(
        !adapter.is_tainted("sim-ios-01").await.unwrap(),
        "no_active_snapshot must not taint the session"
    );

    // 2. After observe(), tapping '@e6' without an explicit snapshot_id must automatically
    //    forward the latest observed snapshotId ('snap_sim_0007') to the sidecar.
    let obs = adapter.observe("sim-ios-01").await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    let after = adapter
        .act(
            CommandTarget::with_epoch("sim-ios-01", 2),
            PhoneCommand::Tap {
                ref_id: "@e6".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(after.verdict, CommandVerdict::Confirmed, "{after:?}");
    let acts = seen_act_params.lock().unwrap();
    let last_act = acts.last().expect("act sent");
    assert_eq!(
        last_act["command"]["snapshotId"],
        json!("snap_sim_0007"),
        "adapter must forward latest cached snapshotId to sidecar: {last_act}"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn sim13_sidecar_emergency_stop_device_pauses_only_target_without_global_estop() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("sim13-sidecar.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = std::sync::Arc::clone(&calls);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "control" if params["action"] == "pause" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "deviceId": params["deviceId"], "controlEpoch": 9 }
                }),
                "control" if params["action"] == "resume" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "deviceId": params["deviceId"], "controlEpoch": 10 }
                }),
                "list_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "sim-ios-01",
                            "hostId": "local",
                            "platform": "ios_simulator",
                            "name": "iPhone 17e",
                            "osVersion": "iOS 27.0",
                            "transport": "simctl",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        },
                        {
                            "deviceId": "usb-iphone-02",
                            "hostId": "local",
                            "platform": "physical_ios",
                            "name": "iPhone USB",
                            "osVersion": "iOS 27.0",
                            "transport": "usb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        }
                    ]
                }),
                "emergency_stop_all" | "estop" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "stoppedDevices": 2,
                        "elapsedMs": 1,
                        "privacyCurtainActive": true,
                        "errors": []
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    assert_eq!(adapter.list_devices().await.len(), 2);

    let report = adapter.emergency_stop_device("sim-ios-01").await;
    assert_eq!(report.stopped_devices, 1);
    assert!(report.privacy_curtain_active);
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(adapter.privacy_curtain().is_active("sim-ios-01"));
    assert!(!adapter.privacy_curtain().is_active("usb-iphone-02"));

    {
        let recorded = calls.lock().unwrap();
        assert!(
            !recorded
                .iter()
                .any(|(m, _)| m == "estop" || m == "emergency_stop_all"),
            "device-scoped emergencyStop must never invoke global estop on sidecar: {recorded:?}"
        );
        assert!(
            recorded.iter().any(|(m, p)| {
                m == "control" && p["action"] == "pause" && p["deviceId"] == "sim-ios-01"
            }),
            "must pause only sim-ios-01 on sidecar: {recorded:?}"
        );
    }

    adapter.resume("sim-ios-01").await.unwrap();
    assert!(!adapter.privacy_curtain().is_active("sim-ios-01"));

    // R1-P1 #1: Global emergency_stop_all() followed by sidecar resume("sim-ios-01") must demote
    // global_curtain so sim-ios-01 is unblocked while usb-iphone-02 stays curtained.
    let all = adapter.emergency_stop_all().await;
    assert_eq!(all.stopped_devices, 2);
    assert!(adapter.privacy_curtain().is_global_curtain());
    adapter.resume("sim-ios-01").await.unwrap();
    assert!(!adapter.privacy_curtain().is_global_curtain());
    assert!(!adapter.privacy_curtain().is_active("sim-ios-01"));
    assert!(adapter.privacy_curtain().is_active("usb-iphone-02"));

    server.abort();
}

/// AND-12: `clear_taint()` forwards `clear_taint` RPC to the sidecar daemon, stays fail-closed on
/// `stale_snapshot`, and gracefully tolerates older daemons returning `method_not_found`.
#[cfg(unix)]
#[tokio::test]
async fn and12_clear_taint_forwards_to_sidecar_and_tolerates_legacy_method_not_found() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_modern = tmp.path().join("modern.sock");
    let sock_legacy = tmp.path().join("legacy.sock");

    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_modern = Arc::clone(&calls);

    let listener_modern = UnixListener::bind(&sock_modern).unwrap();
    let server_modern = tokio::spawn(async move {
        while let Ok((stream, _)) = listener_modern.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_modern
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "clear_taint" => {
                    if params["snapshotId"] == "snap-stale" {
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "stale_snapshot", "message": "snapshot predates taint" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": { "cleared": true, "deviceId": params["deviceId"] }
                        })
                    }
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let listener_legacy = UnixListener::bind(&sock_legacy).unwrap();
    let server_legacy = tokio::spawn(async move {
        while let Ok((stream, _)) = listener_legacy.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let resp = json!({
                "id": req["id"],
                "ok": false,
                "error": { "code": "method_not_found", "message": "unknown method clear_taint" }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let modern = Goat2PhoneAdapter::with_sidecar_socket(&sock_modern);
    // Stale snapshot rejected by daemon must return StaleSnapshot (fail-closed).
    let stale_err = modern
        .clear_taint("emulator-5554", &SnapshotId::new("snap-stale").unwrap())
        .await
        .expect_err("daemon stale_snapshot must fail closed");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "{stale_err:?}"
    );

    // Fresh snapshot clears daemon taint over UDS.
    modern
        .clear_taint("emulator-5554", &SnapshotId::new("snap-fresh-2").unwrap())
        .await
        .expect("fresh post-taint snapshot must clear daemon taint");
    assert!(
        calls.lock().unwrap().iter().any(|(m, p)| {
            m == "clear_taint"
                && p["deviceId"] == "emulator-5554"
                && p["snapshotId"] == "snap-fresh-2"
        }),
        "clear_taint RPC must be forwarded to sidecar: {:?}",
        calls.lock().unwrap()
    );

    // Older daemon returning method_not_found must be tolerated cleanly.
    let legacy = Goat2PhoneAdapter::with_sidecar_socket(&sock_legacy);
    legacy
        .clear_taint("emulator-5554", &SnapshotId::new("snap-fresh-3").unwrap())
        .await
        .expect("legacy daemon method_not_found must not fail local clear_taint");

    server_modern.abort();
    server_legacy.abort();
}

/// SIM-14: `emergency_stop_all()` -> `resume_all()` clears host privacy curtain, reports stopped
/// state accurately, and forwards daemon resume RPCs for all known/listed devices.
#[cfg(unix)]
#[tokio::test]
async fn sim14_adapter_resume_all_clears_global_estop_and_daemon_pause() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("resume-all.sock");
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "list_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "sim-ios-01",
                            "hostId": "local",
                            "platform": "ios_simulator",
                            "name": "iPhone 17e",
                            "osVersion": "27.0",
                            "transport": "simctl",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        },
                        {
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        }
                    ]
                }),
                "emergency_stop_all" | "estop" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "stoppedDevices": 2,
                        "elapsedMs": 1,
                        "privacyCurtainActive": true,
                        "errors": []
                    }
                }),
                "control" if params["action"] == "resume" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "controlEpoch": 9 }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    assert!(!adapter.is_emergency_stopped());
    let _ = adapter.emergency_stop_all().await;
    assert!(adapter.is_emergency_stopped());
    assert!(adapter.is_device_stopped("sim-ios-01"));
    assert!(adapter.is_device_stopped("emulator-5554"));

    let resumed = adapter.resume_all().await.expect("resume_all must succeed");
    assert!(
        resumed >= 2,
        "expected both sidecar devices resumed, got {resumed}"
    );
    assert!(!adapter.is_emergency_stopped());
    assert!(!adapter.is_device_stopped("sim-ios-01"));
    assert!(!adapter.is_device_stopped("emulator-5554"));
    let recorded = calls.lock().unwrap();
    assert!(
        recorded.iter().any(|(m, p)| m == "control"
            && p["action"] == "resume"
            && p["deviceId"] == "sim-ios-01"),
        "expected daemon resume for sim-ios-01: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|(m, p)| m == "control"
            && p["action"] == "resume"
            && p["deviceId"] == "emulator-5554"),
        "expected daemon resume for emulator-5554: {recorded:?}"
    );

    server.abort();
}

/// H2-05 + H2-07 + H2-09 + H3-06:
/// - `claim_control` falls back to `control { action: "claim" }` (never `"grant"`!) and preserves
///   `Paused` / `AlreadyHeld` lock errors instead of collapsing them into `ReadOnly`.
/// - `release_control` forwards `control { action: "release", owner, controlEpoch }` and honors
///   `owner_mismatch` instead of unconditionally revoking another owner's lease.
/// - `act_batch` refuses mutating batches fail-closed when `privacy_curtain` is active.
/// - `swipe_with_options` with `control_epoch: None` refuses with `control_locked` instead of
///   borrowing another owner's active epoch.
#[cfg(unix)]
#[tokio::test]
async fn h2_05_07_09_and_h3_06_claim_release_curtain_batch_and_swipe_epoch_security() {
    use crate::{DigitizerEdge, SwipeMotion, SwipeRequest};
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("security.sock");
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                "control" if params["action"] == "claim" && params["deviceId"] == "paused-dev" => {
                    json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "emergency_stopped", "message": "device is emergency stopped" }
                    })
                }
                "control" if params["action"] == "claim" && params["deviceId"] == "held-dev" => {
                    json!({
                        "id": id,
                        "ok": false,
                        "error": { "code": "already_held", "message": "control lock held by other" }
                    })
                }
                "control" if params["action"] == "release" => {
                    if params["owner"] == "wrong-owner" {
                        json!({
                            "id": id,
                            "ok": false,
                            "error": { "code": "owner_mismatch", "message": "not lock owner" }
                        })
                    } else {
                        json!({
                            "id": id,
                            "ok": true,
                            "result": { "controlEpoch": 11 }
                        })
                    }
                }
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "other-thread",
                        "controlEpoch": 5
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // H2-05: paused/estopped device preserves Paused (not ReadOnly) and never sends action:"grant".
    let paused_err = adapter
        .claim_control("paused-dev", "agent-1")
        .await
        .expect_err("paused-dev claim must fail");
    assert_eq!(paused_err.error_code(), "control_paused", "{paused_err:?}");

    let held_err = adapter
        .claim_control("held-dev", "agent-1")
        .await
        .expect_err("held-dev claim must fail");
    assert_eq!(held_err.error_code(), "control_lock_denied", "{held_err:?}");

    // H2-07: release_control verifies owner/epoch instead of force-revoking.
    let mismatch_err = adapter
        .release_control("held-dev", Some("wrong-owner"), Some(5))
        .await
        .expect_err("wrong owner must not release another owner's lease");
    assert_eq!(
        mismatch_err.error_code(),
        "control_lock_denied",
        "{mismatch_err:?}"
    );
    let epoch = adapter
        .release_control("held-dev", Some("other-thread"), Some(5))
        .await
        .expect("matching owner releases cleanly");
    assert_eq!(epoch, 11);

    // H2-09: act_batch refuses mutating batch when privacy_curtain is active without hitting wire.
    adapter
        .privacy_curtain()
        .set_device_curtain("held-dev", true);
    let batch_before = calls.lock().unwrap().len();
    let batch_receipt = adapter
        .act_batch(
            CommandTarget::with_epoch("held-dev", 5),
            BatchActionRequest {
                steps: vec![PhoneCommand::Button {
                    button: "home".to_owned(),
                }],
                stop_on_failure: true,
            },
        )
        .await;
    assert_eq!(batch_receipt.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_receipt.receipts[0].error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        batch_before,
        "nothing sent under curtain"
    );
    adapter
        .privacy_curtain()
        .set_device_curtain("held-dev", false);

    // H3-06: swipe_with_options(place/edge) without explicit control_epoch MUST fail closed!
    let swipe = adapter
        .swipe_with_options(
            CommandTarget::new("held-dev"),
            SwipeRequest {
                start_x: 100.0,
                start_y: 400.0,
                end_x: 100.0,
                end_y: 200.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(swipe.verdict, CommandVerdict::Refused);
    assert!(swipe.nothing_sent);
    assert_eq!(swipe.error_code.as_deref(), Some("control_locked"));

    let recorded = calls.lock().unwrap();
    assert!(
        !recorded
            .iter()
            .any(|(m, p)| m == "control" && p["action"] == "grant"),
        "claim_control must NEVER fall back to action:'grant': {recorded:?}"
    );
    assert!(
        !recorded.iter().any(|(m, _)| m == "live_input"),
        "read-only swipe must never transmit live_input: {recorded:?}"
    );

    server.abort();
}

/// Review R1 regressions:
/// - Neon P1-3: `release_control` on legacy daemon returning `invalid_argument` verifies
///   `owner` and `expected_epoch` via `lock_state` before calling `revoke_control`.
/// - Neon P1-2: `resume_all` fails closed (keeps `global_curtain` raised and returns `Err`)
///   when an active sidecar fails `list_devices` / `resume_all` with transport error.
/// - Neon P2-6: `act_batch` marks `adapter_tainted` when sidecar returns `Ok` with a tainting step.
#[cfg(unix)]
#[tokio::test]
async fn review_r1_legacy_release_owner_check_resume_all_fail_closed_and_batch_taint() {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("r1-regressions.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let calls: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            calls_srv
                .lock()
                .unwrap()
                .push((method.clone(), params.clone()));
            let resp = match method.as_str() {
                // Older daemon rejects unknown `control.action: "release"` with `invalid_argument`.
                "control" if params["action"] == "release" => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "invalid_argument", "message": "unknown control action" }
                }),
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "owner-a",
                        "controlEpoch": 9
                    }
                }),
                "control" if params["action"] == "revoke" => json!({
                    "id": id,
                    "ok": true,
                    "result": { "controlEpoch": 10 }
                }),
                "revoke_control" | "lock_state" => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_legacy_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": params["deviceId"],
                            "foregroundBundle": "com.example.app",
                            "locked": false,
                            "secureScreenDetected": false,
                            "elements": [],
                        }
                    }
                }),
                "batch" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "completedSteps": 0,
                        "totalSteps": 1,
                        "halted": true,
                        "finalVerdict": "unverifiable",
                        "receipts": [{
                            "verdict": "unverifiable",
                            "effect": "unknown",
                            "errorCode": "hid_timeout",
                            "nothingSent": false,
                            "detail": { "method": "phone.button" }
                        }]
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "internal_error", "message": "simulated transport failure" }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);

    // 1. Legacy daemon lacking atomic `control.action:"release"` refuses scoped release fail-closed
    // without issuing an unconditional `revoke` (no TOCTOU takeover of a newer owner's lease),
    // while unscoped release (`owner: None, expected_epoch: None`) still falls back to `revoke`.
    let scoped_err = adapter
        .release_control("legacy-dev", Some("owner-a"), Some(9))
        .await
        .expect_err("scoped release must fail closed when daemon lacks atomic release");
    assert!(!scoped_err.error_code().is_empty());

    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "control" && p["action"] == "revoke"),
        "scoped release on legacy daemon must never fall back to unconditional revoke"
    );

    let new_epoch = adapter
        .release_control("legacy-dev", None, None)
        .await
        .expect("unscoped release may fall back to legacy revoke");
    assert_eq!(new_epoch, 10);

    // 2. act_batch returning Ok with ActionEffect::Unknown marks adapter_tainted.
    let batch_res = adapter
        .act_batch(
            CommandTarget::with_epoch("legacy-dev", 10),
            BatchActionRequest {
                steps: vec![PhoneCommand::Button {
                    button: "home".to_owned(),
                }],
                stop_on_failure: true,
            },
        )
        .await;
    assert_eq!(batch_res.final_verdict, CommandVerdict::Unverifiable);
    assert!(
        adapter.is_tainted("legacy-dev").await.unwrap(),
        "batch with ActionEffect::Unknown must taint adapter"
    );

    // 3. resume_all fails closed when sidecar list_devices/resume_all errors on empty targets.
    let empty_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    empty_adapter.privacy_curtain().set_global_curtain(true);
    let err = empty_adapter
        .resume_all()
        .await
        .expect_err("sidecar failure during resume_all must not silently clear global_curtain");
    assert!(matches!(err, PhoneError::Transport(_)));
    assert!(
        empty_adapter.is_emergency_stopped(),
        "global_curtain must stay raised on sidecar resume_all failure"
    );

    server.abort();
}

/// P0 parity: UDS `launch_rejected` maps to `PhoneError::PolicyDenied` with a static reason (never
/// echoing raw sidecar text), preserves `error_code = "launch_rejected"` without tainting, and
/// paced swipe events use `contact_id: 1`.
#[cfg(unix)]
#[tokio::test]
async fn launch_rejected_stays_untainted_with_static_reason_and_swipe_uses_contact_id_1() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("launch-rejected.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "act" => json!({
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "launch_rejected",
                        "message": "SECRET_RAW_DIAGNOSTIC_SHOULD_NOT_LEAK"
                    }
                }),
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock_path);
    let receipt = adapter
        .act(
            CommandTarget::with_epoch("sim-01", 3),
            PhoneCommand::OpenApp {
                bundle_id: "com.nonexistent.app".to_owned(),
            },
        )
        .await;
    assert_eq!(receipt.verdict, CommandVerdict::Refused);
    assert_eq!(receipt.effect, ActionEffect::NotSent);
    assert!(receipt.nothing_sent);
    assert_eq!(receipt.error_code.as_deref(), Some("launch_rejected"));
    assert!(
        !receipt.detail.to_string().contains("SECRET_RAW_DIAGNOSTIC"),
        "raw sidecar error message must not leak into receipt detail: {}",
        receipt.detail
    );
    assert!(
        !adapter.is_tainted("sim-01").await.unwrap_or(true),
        "launch_rejected must not taint session"
    );

    let events = crate::swipe::build_paced_swipe_events(
        &crate::SwipeRequest {
            start_x: 100.0,
            start_y: 400.0,
            end_x: 100.0,
            end_y: 120.0,
            duration_ms: 160,
            motion: crate::SwipeMotion::Place,
            edge: crate::DigitizerEdge::None,
        },
        160,
    );
    assert!(!events.is_empty());
    for (_, ev) in events {
        match ev {
            crate::LiveInputEvent::TouchMove { contact_id, .. }
            | crate::LiveInputEvent::TouchEnd { contact_id, .. } => assert_eq!(contact_id, 1),
            other => panic!("unexpected swipe event: {other:?}"),
        }
    }

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn observe_capture_withholds_screenshot_on_password_signals_without_secure_elements() {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("obs-tierb.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let resp = json!({
                "id": id,
                "ok": true,
                "result": {
                    "verdict": "confirmed",
                    "effect": "done",
                    "snapshotId": "snap_pw_sig",
                    "errorCode": null,
                    "nothingSent": false,
                    "detail": {
                        "deviceId": "ios-obs-01",
                        "snapshotId": "snap_pw_sig",
                        "platform": "physical_ios",
                        "orientation": "portrait",
                        "foregroundBundle": "com.example.login",
                        "locked": false,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "hasPasswordField": true,
                        "maskedRegions": [{ "x": 10.0, "y": 20.0, "width": 100.0, "height": 30.0 }],
                        "elements": [],
                        "screenshotBase64": base64::engine::general_purpose::STANDARD.encode(FAKE_PNG)
                    }
                }
            });
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let cap = adapter
        .physical_ios_driver()
        .observe_capture("ios-obs-01", true)
        .await
        .unwrap();
    assert_eq!(
        cap.screenshot_png, None,
        "direct observe_capture without host pixel redaction must withhold PNG when hasPasswordField/maskedRegions are present"
    );
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unlocked_home_button_escapes_secure_screen_with_foreground_binding_and_keeps_other_paths_closed()
 {
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("home-escape.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    #[derive(Clone)]
    struct MockState {
        locked: Option<bool>,
        secure: bool,
        bundle: Option<String>,
        fg_binding_cap: bool,
    }
    let state = Arc::new(StdMutex::new(MockState {
        locked: Some(false),
        secure: true,
        bundle: Some("com.example.secure".to_owned()),
        fg_binding_cap: true,
    }));
    let seen_acts: Arc<StdMutex<Vec<(String, Value)>>> = Arc::new(StdMutex::new(Vec::new()));
    let (state_t, acts_t) = (Arc::clone(&state), Arc::clone(&seen_acts));
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let st = state_t.lock().unwrap().clone();
            let resp = match method {
                "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "capabilities": { "foregroundBinding": st.fg_binding_cap }
                    }
                }),
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_sec_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": "android-sec-01",
                            "platform": "physical_android",
                            "foregroundBundle": st.bundle,
                            "locked": st.locked,
                            "secureScreenDetected": st.secure,
                            "privacyCurtainActive": st.secure,
                            "elements": []
                        }
                    }
                }),
                "act" | "batch" => {
                    acts_t
                        .lock()
                        .unwrap()
                        .push((method.to_owned(), req["params"].clone()));
                    json!({
                        "id": id,
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": null,
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": { "method": method }
                        }
                    })
                }
                _ => json!({ "id": id, "ok": true, "result": {} }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let target = CommandTarget::with_epoch("android-sec-01", 5);
    let home_cmd = || PhoneCommand::Button {
        button: "home".to_owned(),
    };

    // 1) Unlocked FLAG_SECURE screen + foregroundBinding capability + non-denied foreground:
    //    single-action Button("home") succeeds and binds expectedForegroundBundle atomically.
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let ok = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(ok.verdict, CommandVerdict::Confirmed, "{ok:?}");
    let acts = seen_acts.lock().unwrap().clone();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(acts[0].0, "act");
    assert_eq!(
        acts[0].1["expectedForegroundBundle"],
        json!("com.example.secure")
    );
    seen_acts.lock().unwrap().clear();

    // 2) Button("back"), PressKey, and Button("home") inside any batch MUST stay refused.
    for cmd in [
        PhoneCommand::Button {
            button: "back".to_owned(),
        },
        PhoneCommand::PressKey {
            key: "enter".to_owned(),
        },
    ] {
        let r = adapter.act(target.clone(), cmd).await;
        assert_eq!(r.verdict, CommandVerdict::Refused, "{r:?}");
        assert_eq!(r.error_code.as_deref(), Some("secure_screen_detected"));
        assert!(r.nothing_sent);
    }
    let batch_plain = adapter
        .act_batch(
            target.clone(),
            crate::BatchActionRequest::new(vec![home_cmd()]),
        )
        .await;
    assert_eq!(batch_plain.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_plain.receipts[0].error_code.as_deref(),
        Some("secure_screen_detected")
    );
    let batch_with_wait = adapter
        .act_batch(
            target.clone(),
            crate::BatchActionRequest::new(vec![
                home_cmd(),
                PhoneCommand::WaitFor {
                    text: "x".to_owned(),
                    timeout_ms: 200,
                },
            ]),
        )
        .await;
    assert_eq!(batch_with_wait.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        batch_with_wait.receipts[0].error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 3) Locked or unknown lock MUST stay refused for Button("home").
    state.lock().unwrap().locked = Some(true);
    let r_locked = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_locked.error_code.as_deref(), Some("device_locked"));

    state.lock().unwrap().locked = None;
    let r_unknown_lock = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(
        r_unknown_lock.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 4) Hard-denied bundle MUST stay refused even when unlocked.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = Some("com.1password.1password".to_owned());
    }
    let r_denied = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_denied.error_code.as_deref(), Some("hard_denied_app"));

    // 5) Missing/blank foreground MUST stay refused even under a permissive custom PolicyGuard.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = None;
    }
    let neutral_adapter = Goat2PhoneAdapter::new(crate::Goat2PhoneConfig {
        sidecar: crate::SidecarConfig::attach_socket(&sock),
        policy_guard: Some(Arc::new(crate::guards::NeutralPolicyGuard)),
        ..crate::Goat2PhoneConfig::default()
    });
    let r_no_fg = neutral_adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_no_fg.verdict, CommandVerdict::Refused, "{r_no_fg:?}");
    assert_eq!(
        r_no_fg.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 6) Sidecar without foregroundBinding capability MUST stay refused.
    {
        let mut s = state.lock().unwrap();
        s.locked = Some(false);
        s.bundle = Some("com.example.secure".to_owned());
        s.fg_binding_cap = false;
    }
    let no_cap_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let r_no_cap = no_cap_adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(r_no_cap.verdict, CommandVerdict::Refused, "{r_no_cap:?}");
    assert_eq!(
        r_no_cap.error_code.as_deref(),
        Some("secure_screen_detected")
    );

    // 7) Explicit host privacy curtain MUST stay refused.
    state.lock().unwrap().fg_binding_cap = true;
    adapter
        .privacy_curtain()
        .set_device_curtain("android-sec-01", true);
    let r_curtain = adapter.act(target.clone(), home_cmd()).await;
    assert_eq!(
        r_curtain.error_code.as_deref(),
        Some("privacy_curtain_active")
    );
    adapter
        .privacy_curtain()
        .set_device_curtain("android-sec-01", false);

    assert!(
        seen_acts.lock().unwrap().is_empty(),
        "none of the refused cases may dispatch act/batch: {:?}",
        *seen_acts.lock().unwrap()
    );
    server.abort();
}

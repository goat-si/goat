//! Read-only inventory of receipt-backed ACP package installs.

use goat2_contracts::StorageCleanupCandidate;
use std::{path::Path, time::Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn scan(data: &Path, max: usize, deadline: Instant) -> Vec<StorageCleanupCandidate> {
    use goat2_engine_acp::registry::install::{
        PackageInstallReceipt, PackageKind, encode_uri_component,
    };
    use goat2_engine_acp::registry::package::{decode_npm_manifest, parse_npx_package_spec};
    use sha2::{Digest, Sha256};
    use std::{
        ffi::{CStr, CString, OsStr},
        fs::{File, OpenOptions},
        io::Read,
        os::{
            fd::{AsRawFd, FromRawFd, IntoRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{MetadataExt, OpenOptionsExt},
            },
        },
    };

    // Match S1's Darwin mount identity: st_dev alone does not distinguish all mounts.
    #[cfg(target_os = "macos")]
    fn mount_identity(file: &File) -> Option<([i32; 2], Vec<u8>)> {
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) } != 0 {
            return None;
        }
        let fsid = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(stat.f_fsid) };
        let end = stat.f_mntonname.iter().position(|&c| c == 0)?;
        if end == 0 {
            return None;
        }
        Some((
            fsid,
            stat.f_mntonname[..end].iter().map(|&c| c as u8).collect(),
        ))
    }

    struct RootMount {
        dev: u64,
        #[cfg(target_os = "macos")]
        identity: ([i32; 2], Vec<u8>),
    }
    fn child(dir: &File, name: &OsStr, directory: bool, mount: &RootMount) -> Option<File> {
        let name = CString::new(name.as_bytes()).ok()?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if directory { libc::O_DIRECTORY } else { 0 };
        #[cfg(target_os = "linux")]
        #[repr(C)]
        struct OpenHow {
            flags: u64,
            mode: u64,
            resolve: u64,
        }
        #[cfg(target_os = "linux")]
        let how = OpenHow {
            flags: flags as u64,
            mode: 0,
            resolve: 0x01 | 0x04,
        };
        #[cfg(target_os = "linux")]
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir.as_raw_fd(),
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        } as i32;
        #[cfg(target_os = "macos")]
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata().ok()?;
        if meta.dev() != mount.dev
            || (directory && !meta.is_dir())
            || (!directory && !meta.is_file())
        {
            return None;
        }
        #[cfg(target_os = "macos")]
        if mount.identity != mount_identity(&file)? {
            return None;
        }
        Some(file)
    }
    fn component(s: &str, agent: bool) -> bool {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes().next().is_some_and(|b| {
                if agent {
                    b.is_ascii_lowercase() || b.is_ascii_digit()
                } else {
                    b.is_ascii_alphanumeric()
                }
            })
            && s.bytes().all(|b| {
                if agent {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
                } else {
                    b.is_ascii_alphanumeric() || b"._+-".contains(&b)
                }
            })
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let Ok(root) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(data)
    else {
        return vec![];
    };
    let Ok(meta) = root.metadata() else {
        return vec![];
    };
    let mount = RootMount {
        dev: meta.dev(),
        #[cfg(target_os = "macos")]
        identity: match mount_identity(&root) {
            Some(identity) => identity,
            None => return vec![],
        },
    };
    let Some(tools) = child(&root, OsStr::new("tools"), true, &mount) else {
        return vec![];
    };
    let Some(caches) = child(&root, OsStr::new("caches"), true, &mount) else {
        return vec![];
    };
    let Some(registry) = child(&caches, OsStr::new("acp-registry"), true, &mount) else {
        return vec![];
    };
    let Some(receipts) = child(&registry, OsStr::new("package-installs"), true, &mount) else {
        return vec![];
    };
    let Ok(copy) = receipts.try_clone() else {
        return vec![];
    };
    let fd = copy.into_raw_fd();
    let raw = unsafe { libc::fdopendir(fd) };
    if raw.is_null() {
        unsafe {
            libc::close(fd);
        }
        return vec![];
    }
    let dir = Dir(raw);
    let mut out = Vec::new();
    for _ in 0..4096 {
        if out.len() >= max || Instant::now() >= deadline {
            break;
        }
        let entry = unsafe { libc::readdir(dir.0) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        if !name.ends_with(".json") {
            continue;
        }
        let Some(file) = child(&receipts, OsStr::new(name), false, &mount) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(65537).read_to_end(&mut bytes).is_err() || bytes.len() > 65536 {
            continue;
        }
        let Ok(receipt) = serde_json::from_slice::<PackageInstallReceipt>(&bytes) else {
            continue;
        };
        if !component(&receipt.agent_id, true) || !component(&receipt.agent_version, false) {
            continue;
        }
        let kind = match receipt.distribution {
            PackageKind::Npx => "npm",
            PackageKind::Uvx => "python",
        };
        let digest = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}\0{}",
                    receipt.distribution.as_str(),
                    receipt.manager_path
                )
                .as_bytes()
            )
        );
        if name != format!("{}-{}.json", receipt.agent_id, &digest[..16]) {
            continue;
        }
        let version = encode_uri_component(&receipt.agent_version);
        let Some(agent) = child(&tools, OsStr::new(&receipt.agent_id), true, &mount) else {
            continue;
        };
        let Some(version_dir) = child(&agent, OsStr::new(&version), true, &mount) else {
            continue;
        };
        let Some(package) = child(&version_dir, OsStr::new(kind), true, &mount) else {
            continue;
        };
        let path = data.join("tools").join(&receipt.agent_id).join(&version);
        let bin = path.join(kind).join("bin");
        let executable = Path::new(&receipt.executable_path);
        if Path::new(&receipt.bin_directory) != bin
            || executable.parent() != Some(bin.as_path())
            || executable.file_name().is_none()
            || receipt.package_spec.is_empty()
            || receipt.manager_path.is_empty()
        {
            continue;
        }
        let Some(bin_dir) = child(&package, OsStr::new("bin"), true, &mount) else {
            continue;
        };
        if child(&bin_dir, executable.file_name().unwrap(), false, &mount).is_none() {
            continue;
        }
        if receipt.distribution == PackageKind::Npx {
            let identity = parse_npx_package_spec(&receipt.package_spec);
            let names: Vec<_> = identity.name.split('/').collect();
            if names.is_empty()
                || names.len() > 2
                || identity.version.is_empty()
                || names.iter().any(|name| {
                    name.is_empty()
                        || *name == "."
                        || *name == ".."
                        || name.len() > 128
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
                })
                || receipt.package_version.as_deref() != Some(identity.version.as_str())
            {
                continue;
            }
            let expected = names
                .iter()
                .fold(path.join("npm/lib/node_modules"), |p, name| p.join(name));
            if receipt.package_root.as_deref().map(Path::new) != Some(expected.as_path()) {
                continue;
            }
            let Some(lib) = child(&package, OsStr::new("lib"), true, &mount) else {
                continue;
            };
            let Some(mut package_root) = child(&lib, OsStr::new("node_modules"), true, &mount)
            else {
                continue;
            };
            let mut valid = true;
            for name in names {
                match child(&package_root, OsStr::new(name), true, &mount) {
                    Some(next) => package_root = next,
                    None => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }
            let Some(manifest) = child(&package_root, OsStr::new("package.json"), false, &mount)
            else {
                continue;
            };
            let mut bytes = Vec::new();
            if manifest.take(65537).read_to_end(&mut bytes).is_err() || bytes.len() > 65536 {
                continue;
            }
            let Some(manifest) = std::str::from_utf8(&bytes)
                .ok()
                .and_then(decode_npm_manifest)
            else {
                continue;
            };
            if manifest.name != identity.name || manifest.version != identity.version {
                continue;
            }
        }
        let Some(path) = path.to_str() else {
            continue;
        };
        let mut hash = Sha256::new();
        hash.update(b"goat2-storage-acp-package-v1\0");
        hash.update(path.as_bytes());
        let id = format!("{:x}", hash.finalize());
        if out
            .iter()
            .any(|row: &StorageCleanupCandidate| row.item_id == id)
        {
            continue;
        }
        out.push(StorageCleanupCandidate {
            item_id: id,
            kind: "acp_package".into(),
            path: path.into(),
            bytes: None,
            eligible: false,
            reason: "ACP registry package; current, previous and consumer state are unknown".into(),
            thread_id: None,
            snapshot_ref: None,
        });
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn scan(_data: &Path, _max: usize, _deadline: Instant) -> Vec<StorageCleanupCandidate> {
    vec![]
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::symlink, time::Duration};

    #[test]
    fn receipt_backed_versions_are_protected_and_symlinks_are_ignored() {
        let scratch = tempfile::tempdir().unwrap();
        let data = scratch.path().join("data");
        let receipts = data.join("caches/acp-registry/package-installs");
        fs::create_dir_all(&receipts).unwrap();
        let outside = scratch.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("sentinel"), "untouched").unwrap();
        for (version, manager) in [("1.0", "/manager/one"), ("2.0", "/manager/two")] {
            let base = data.join("tools/agent").join(version);
            fs::create_dir_all(base.join("npm/bin")).unwrap();
            fs::write(base.join("npm/bin/agent"), "fixture").unwrap();
            fs::create_dir_all(base.join("npm/lib/node_modules/agent")).unwrap();
            fs::write(
                base.join("npm/lib/node_modules/agent/package.json"),
                serde_json::json!({"name":"agent", "version":version, "bin":"agent"}).to_string(),
            )
            .unwrap();
            let digest = format!("{:x}", Sha256::digest(format!("npx\0{manager}").as_bytes()));
            let bin = base.join("npm/bin");
            let receipt = serde_json::json!({"agentId":"agent", "agentVersion":version, "distribution":"npx", "packageSpec":format!("agent@{version}"), "managerPath":manager, "binDirectory":bin, "executablePath":bin.join("agent"), "packageRoot":base.join("npm/lib/node_modules/agent"), "packageVersion":version});
            fs::write(
                receipts.join(format!("agent-{}.json", &digest[..16])),
                receipt.to_string(),
            )
            .unwrap();
        }
        symlink(&outside, data.join("tools/agent/3.0")).unwrap();
        fs::write(receipts.join("unknown.json"), "{}").unwrap();
        let manager = "/manager/three";
        let digest = format!("{:x}", Sha256::digest(format!("npx\0{manager}").as_bytes()));
        let receipt = serde_json::json!({"agentId":"agent", "agentVersion":"3.0", "distribution":"npx", "packageSpec":"agent", "managerPath":manager, "binDirectory":outside, "executablePath":outside.join("sentinel")});
        fs::write(
            receipts.join(format!("agent-{}.json", &digest[..16])),
            receipt.to_string(),
        )
        .unwrap();
        let rows = scan(&data, 100, Instant::now() + Duration::from_secs(5));
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| !row.eligible && row.bytes.is_none() && row.reason.contains("unknown"))
        );
        assert_eq!(
            fs::read_to_string(outside.join("sentinel")).unwrap(),
            "untouched"
        );
        fs::write(
            data.join("tools/agent/1.0/npm/lib/node_modules/agent/package.json"),
            r#"{"name":"other","version":"1.0","bin":"agent"}"#,
        )
        .unwrap();
        let rows = scan(&data, 100, Instant::now() + Duration::from_secs(5));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].path.ends_with("/2.0"));
        let executable = data.join("tools/agent/2.0/npm/bin/agent");
        fs::remove_file(&executable).unwrap();
        symlink(outside.join("sentinel"), &executable).unwrap();
        symlink(outside.join("sentinel"), receipts.join("external.json")).unwrap();
        assert!(scan(&data, 100, Instant::now() + Duration::from_secs(5)).is_empty());
        assert_eq!(
            fs::read_to_string(outside.join("sentinel")).unwrap(),
            "untouched"
        );
    }

    #[tokio::test]
    async fn host_candidates_never_authorize_acp_packages() {
        use std::{collections::BTreeMap, sync::Arc};
        let scratch = tempfile::tempdir().unwrap();
        let data = scratch.path();
        let receipts = data.join("caches/acp-registry/package-installs");
        let bin = data.join("tools/agent/1.0/python/bin");
        fs::create_dir_all(&receipts).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("agent"), "fixture").unwrap();
        let manager = "/manager/uv";
        let digest = format!("{:x}", Sha256::digest(format!("uvx\0{manager}").as_bytes()));
        let receipt = serde_json::json!({"agentId":"agent", "agentVersion":"1.0", "distribution":"uvx", "packageSpec":"agent==1.0", "managerPath":manager, "binDirectory":bin, "executablePath":bin.join("agent")});
        fs::write(
            receipts.join(format!("agent-{}.json", &digest[..16])),
            receipt.to_string(),
        )
        .unwrap();
        let store = Arc::new(crate::store::LaneAStore::open(data).unwrap().0);
        let host = crate::core::Host::open_with_factories(
            crate::core::HostOptions::new(
                data.to_path_buf(),
                1,
                "test".into(),
                data.display().to_string(),
            ),
            store,
            BTreeMap::new(),
            crate::stall::StallRecorder::open(data).unwrap(),
        )
        .unwrap();
        let inventory = super::super::storage_cleanup::candidates(&host)
            .await
            .unwrap();
        let row = inventory
            .items
            .iter()
            .find(|row| row.kind == "acp_package")
            .unwrap();
        assert!(!row.eligible);
        assert!(row.bytes.is_none());
        assert!(
            super::super::storage_cleanup::resolve_selection(&host, &[row.item_id.clone()])
                .await
                .is_err()
        );
        host.shutdown().await;
    }
}

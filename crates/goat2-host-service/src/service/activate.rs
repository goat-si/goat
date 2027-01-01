//! The activation step of a remote upgrade (`goat2-host service activate`, run by the SSH upgrade
//! in `ssh/host_prepare_upgrade.rs` with the newly installed launcher).
//!
//! `service install` registers the service with the calling shell's PATH and port 0 and has no
//! rollback; an SSH shell's PATH is the bare system one. Activation instead switches an existing
//! owned, managed registration through [super::update] (saved PATH and port kept, the new version
//! verified, the old one restored on failure), installs only where no service is registered, and
//! refuses anything it cannot prove before changing it (#4765).
use serde_json::Value;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

/// What activation does for one data folder, decided from `service status` before any change.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// No service is registered for the data folder: register this launcher's version.
    Install,
    /// The service already runs this version: nothing to switch.
    Current,
    /// An owned registration of a managed version under `prefix`: update it from `old`.
    Update { prefix: PathBuf, old: String },
    /// Anything else; `old` is the registered managed version when one is known.
    Refuse { reason: String, old: Option<String> },
}

/// Decide from a `service status` report what activating `exe` (reporting `version`) does.
#[cfg(unix)]
pub(crate) fn plan(report: &Value, exe: &Path, version: &str) -> Plan {
    use super::stable_install::managed_source;
    let refuse = |reason: String, old: Option<String>| Plan::Refuse { reason, old };
    match report["installed"].as_bool() {
        Some(false) => return Plan::Install,
        Some(true) => {}
        None => {
            return refuse(
                "the service manager did not say whether a service is installed".into(),
                None,
            );
        }
    }
    let old = report["registeredExe"]
        .as_str()
        .and_then(|registered| managed_source(Path::new(registered)));
    let old_version = old.as_ref().map(|old| old.version.clone());
    let Some(source) = managed_source(exe) else {
        return refuse(
            format!("{} is not a managed goat2-host version", exe.display()),
            old_version,
        );
    };
    if source.version != version {
        return refuse(
            format!(
                "the launcher reports version {version} but is installed as {}",
                source.version
            ),
            old_version,
        );
    }
    let Some(old) = old else {
        return refuse(
            "the registered service is not a verified managed goat2-host version".into(),
            None,
        );
    };
    let same_prefix = |a: &Path, b: &Path| {
        std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
    };
    if !same_prefix(&old.prefix, &source.prefix) {
        return refuse(
            "the registered service belongs to another install folder".into(),
            None,
        );
    }
    if old.version == version
        && report["running"] == true
        && report["server"]["version"].as_str() == Some(version)
    {
        return Plan::Current;
    }
    Plan::Update {
        prefix: source.prefix,
        old: old.version,
    }
}

/// Swap two directory entries in one step (the unit and plist code use the same calls).
#[cfg(unix)]
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    #[cfg(target_os = "linux")]
    // SAFETY: both pointers reference live NUL-terminated paths for the call.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both pointers reference live NUL-terminated paths for the call.
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let rc = {
        let _ = (a, b);
        return Err(std::io::ErrorKind::Unsupported.into());
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Point every launcher in `bin` that still names `failed` back at `old`. Each slot is
/// exchanged with a prepared link in one step and the entry it held is checked afterwards: if it
/// was no longer the failed version's link (a newer upgrade or a person changed it meanwhile), it
/// is exchanged back. A launcher that names anything else is left alone.
#[cfg(unix)]
pub(crate) fn restore_launchers(bin: &Path, prefix: &Path, failed: &str, old: &str) -> Vec<String> {
    restore_launchers_with(bin, prefix, failed, old, &|_, _| {})
}

#[cfg(unix)]
fn restore_launchers_with(
    bin: &Path,
    prefix: &Path,
    failed: &str,
    old: &str,
    before_exchange: &dyn Fn(&Path, u8),
) -> Vec<String> {
    let mut notes = Vec::new();
    let versions = prefix.join("versions");
    for name in ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"] {
        let slot = bin.join(name);
        let failed_file = std::fs::canonicalize(versions.join(failed).join(name)).ok();
        let names_failed = |path: &Path| {
            std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
                && std::fs::canonicalize(path).ok() == failed_file
                && failed_file.is_some()
        };
        if !names_failed(&slot) {
            continue;
        }
        let target = versions.join(old).join(name);
        if !target.is_file() {
            notes.push(format!(
                "{} still names {failed}: {old} has no {name}",
                slot.display()
            ));
            continue;
        }
        let tmp = bin.join(format!(".goat2-link.{}", uuid::Uuid::new_v4().simple()));
        if let Err(error) = std::os::unix::fs::symlink(&target, &tmp) {
            notes.push(format!("{} still names {failed}: {error}", slot.display()));
            continue;
        }
        before_exchange(&slot, 1);
        if let Err(error) = exchange(&tmp, &slot) {
            let _ = std::fs::remove_file(&tmp);
            notes.push(format!("{} still names {failed}: {error}", slot.display()));
            continue;
        }
        // tmp now holds what the slot held at the exchange.
        if names_failed(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            continue;
        }
        // Exchange back; tmp is removed only when it then holds the link made above, so an entry
        // that changed again meanwhile is never deleted.
        let ours = |path: &Path| {
            std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
                && std::fs::read_link(path).is_ok_and(|link| link == target)
        };
        before_exchange(&slot, 2);
        match exchange(&tmp, &slot) {
            Ok(()) if ours(&tmp) => {
                let _ = std::fs::remove_file(&tmp);
                notes.push(format!(
                    "{} changed during the restore and was left as it was",
                    slot.display()
                ));
            }
            Ok(()) => notes.push(format!(
                "{} changed twice during the restore; the entry it held last is kept at {}",
                slot.display(),
                tmp.display()
            )),
            Err(error) => notes.push(format!(
                "{} changed during the restore; what it held is kept at {}: {error}",
                slot.display(),
                tmp.display()
            )),
        }
    }
    notes
}

/// `goat2-host service activate`: see the module documentation. `version` is the version this
/// launcher reports.
pub fn run(dir: &Path, version: &str) -> Result<Value, (i32, String)> {
    #[cfg(unix)]
    {
        use super::systemd::ServiceCommand;
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|e| (1, e.to_string()))?;
        let _update_lock = super::stable_install::managed_source(&exe)
            .map(|source| crate::update::activation::lock_update(&source.prefix))
            .transpose()
            .map_err(|error| (1, error))?;
        let report = super::dispatch(ServiceCommand::Status, dir)?;
        let home = super::home();
        let bin = home.as_ref().map(|home| home.join(".local/bin"));
        let restored = |prefix: &Path, old: &str| -> String {
            let Some(bin) = &bin else {
                return String::new();
            };
            let _ended = crate::update::activation::end_or_warn(home.as_deref());
            let notes = restore_launchers(bin, prefix, version, old);
            if notes.is_empty() {
                format!("; launchers that named {version} name {old} again")
            } else {
                format!("; {}", notes.join("; "))
            }
        };
        match plan(&report, &exe, version) {
            Plan::Install => super::dispatch(
                ServiceCommand::Install {
                    no_start: false,
                    allow_dev_binary: false,
                },
                dir,
            ),
            Plan::Current => Ok(report),
            Plan::Update { prefix, old } => {
                #[cfg(target_os = "macos")]
                let updated = super::launchd::update_expecting(dir, &prefix, &exe, version, &old);
                #[cfg(not(target_os = "macos"))]
                let updated = super::systemd::update_expecting(dir, &prefix, &exe, version, &old);
                updated.map_err(|(code, error)| {
                    // Only once the service is back on the old version do launchers follow it.
                    let back = super::dispatch(ServiceCommand::Status, dir)
                        .ok()
                        .and_then(|now| {
                            now["registeredExe"].as_str().and_then(|registered| {
                                super::stable_install::managed_source(Path::new(registered))
                            })
                        })
                        .is_some_and(|now| now.version == old);
                    let note = if back {
                        restored(&prefix, &old)
                    } else {
                        String::new()
                    };
                    (code, format!("{error}{note}"))
                })
            }
            Plan::Refuse { reason, old } => {
                let note = match (old, super::stable_install::managed_source(&exe)) {
                    (Some(old), Some(source)) if old != version => restored(&source.prefix, &old),
                    _ => String::new(),
                };
                let data = dir.display();
                Err((
                    1,
                    format!(
                        "refusing to switch the service: {reason}; nothing was changed. To register this version with this shell's PATH, run: goat2-host service install --data-dir {data}{note}"
                    ),
                ))
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = version;
        super::dispatch(
            super::systemd::ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: false,
            },
            dir,
        )
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    fn layout(root: &Path, versions: &[&str]) -> PathBuf {
        let prefix = root.join("prefix");
        for version in versions {
            let dir = prefix.join("versions").join(version);
            std::fs::create_dir_all(&dir).unwrap();
            for name in ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"] {
                std::fs::write(dir.join(name), version).unwrap();
            }
        }
        std::fs::canonicalize(prefix).unwrap()
    }

    #[test]
    fn activation_switches_only_a_proven_managed_registration() {
        let root = tempfile::tempdir().unwrap();
        let prefix = layout(root.path(), &["old", "new"]);
        let new = prefix.join("versions/new/goat2-host");
        let old = prefix.join("versions/old/goat2-host");
        let running_old =
            json!({"installed":true,"running":true,"registeredExe":old,"server":{"version":"old"}});
        assert_eq!(
            plan(&running_old, &new, "new"),
            Plan::Update {
                prefix: prefix.clone(),
                old: "old".into()
            }
        );
        assert_eq!(
            plan(&json!({"installed":false}), &new, "new"),
            Plan::Install
        );
        let current =
            json!({"installed":true,"running":true,"registeredExe":new,"server":{"version":"new"}});
        assert_eq!(plan(&current, &new, "new"), Plan::Current);
        // Unknown manager state, an unverified or unmanaged registration, another install folder
        // and a launcher whose folder disagrees with its version are refused before any change.
        let other = layout(&root.path().join("other"), &["old"]);
        for (report, exe, version, old) in [
            (json!({"installed":null}), &new, "new", None),
            (
                json!({"installed":true,"registeredExe":null}),
                &new,
                "new",
                None,
            ),
            (
                json!({"installed":true,"registeredExe":"/usr/local/bin/goat2-host"}),
                &new,
                "new",
                None,
            ),
            (
                json!({"installed":true,"registeredExe":other.join("versions/old/goat2-host")}),
                &new,
                "new",
                None,
            ),
            (running_old.clone(), &new, "newer", Some("old")),
        ] {
            match plan(&report, exe, version) {
                Plan::Refuse { old: got, .. } => assert_eq!(got.as_deref(), old, "{report}"),
                plan => panic!("{report}: {plan:?}"),
            }
        }
    }

    #[test]
    fn launchers_that_still_name_the_failed_version_go_back() {
        let root = tempfile::tempdir().unwrap();
        let prefix = layout(root.path(), &["old", "new", "newer"]);
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let link = |name: &str, version: &str| {
            let slot = bin.join(name);
            let _ = std::fs::remove_file(&slot);
            std::os::unix::fs::symlink(prefix.join("versions").join(version).join(name), slot)
                .unwrap();
        };
        link("goat2-host", "new");
        link("goat2", "new");
        // A concurrent, newer upgrade already took this one; it must stay.
        link("goat2-pen", "newer");
        assert!(restore_launchers(&bin, &prefix, "new", "old").is_empty());
        let read = |name: &str| std::fs::read_to_string(bin.join(name)).unwrap();
        assert_eq!(
            (
                read("goat2-host").as_str(),
                read("goat2").as_str(),
                read("goat2-pen").as_str()
            ),
            ("old", "old", "newer")
        );
        // A plain file a person put there is never replaced.
        std::fs::remove_file(bin.join("goat2")).unwrap();
        std::fs::write(bin.join("goat2"), "mine").unwrap();
        link("goat2-host", "new");
        assert!(restore_launchers(&bin, &prefix, "new", "old").is_empty());
        assert_eq!(read("goat2"), "mine");
        assert_eq!(read("goat2-host"), "old");
    }

    #[test]
    fn a_launcher_changed_at_the_exchange_is_put_back() {
        let root = tempfile::tempdir().unwrap();
        let prefix = layout(root.path(), &["old", "new", "newer"]);
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(
            prefix.join("versions/new/goat2-host"),
            bin.join("goat2-host"),
        )
        .unwrap();
        // A newer upgrade switches the launcher between the check and the exchange.
        let newer = prefix.join("versions/newer/goat2-host");
        let notes = restore_launchers_with(&bin, &prefix, "new", "old", &|slot, step| {
            if step == 1 {
                let tmp = slot.with_extension("racing");
                std::os::unix::fs::symlink(&newer, &tmp).unwrap();
                std::fs::rename(&tmp, slot).unwrap();
            }
        });
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("left as it was"), "{notes:?}");
        assert_eq!(
            std::fs::read_to_string(bin.join("goat2-host")).unwrap(),
            "newer"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&bin)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from("goat2-host")]);
    }

    #[test]
    fn an_entry_changed_again_before_the_exchange_back_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let prefix = layout(root.path(), &["old", "new", "newer"]);
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let slot = bin.join("goat2-host");
        std::os::unix::fs::symlink(prefix.join("versions/new/goat2-host"), &slot).unwrap();
        let notes = restore_launchers_with(&bin, &prefix, "new", "old", &|slot, step| {
            // A person's file lands before the first exchange, a newer upgrade's link before the
            // exchange back: neither may be lost.
            let tmp = slot.with_extension("racing");
            if step == 1 {
                std::fs::write(&tmp, "mine").unwrap();
            } else {
                std::os::unix::fs::symlink(prefix.join("versions/newer/goat2-host"), &tmp).unwrap();
            }
            std::fs::rename(&tmp, slot).unwrap();
        });
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("is kept at"), "{notes:?}");
        let kept = notes[0].rsplit("is kept at ").next().unwrap();
        assert_eq!(std::fs::read_to_string(&slot).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "newer");
    }
}

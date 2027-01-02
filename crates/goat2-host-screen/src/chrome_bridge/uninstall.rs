//! Taking one data folder's Chrome bridge registrations away, for `goat2 uninstall`: listed first, then removed.
//!
//! Stricter than [super::installer::uninstall_owned]: a manifest goes only when it reads as one and names this data
//! folder's wrapper, and what stays is reported with the reason. Browsers may share one manifest file (all four do on
//! Windows, where a registry key per browser points at it), so whose it is is settled once per file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::installer::{
    BridgeChannel, BrowserTarget, InstallEnv, NativeMessagingManifest, TargetOs, replaced_wrappers,
    wrapper_owned_by_env,
};

/// The line `install` writes into the macOS and Linux wrapper script.
const WRAPPER_MARK: &str = "# Managed by goat2-host chrome-bridge install.";

/// One file, or on Windows one registry key, of the registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub path: PathBuf,
    pub detail: String,
}

/// This data folder's registrations, and those it must leave alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registrations {
    pub owned: Vec<Registration>,
    pub foreign: Vec<Registration>,
}

/// What [remove] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    pub removed: Vec<Registration>,
    pub foreign: Vec<Registration>,
    pub failed: Vec<Registration>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Every manifest file of both channels, with the browsers that read it.
fn manifests(env: &InstallEnv) -> BTreeMap<PathBuf, Vec<BrowserTarget>> {
    let mut found: BTreeMap<PathBuf, Vec<BrowserTarget>> = BTreeMap::new();
    for channel in [BridgeChannel::Stable, BridgeChannel::Dev] {
        for target in env.browser_targets(channel) {
            found
                .entry(target.manifest_dir.join(channel.manifest_filename()))
                .or_default()
                .push(target);
        }
    }
    found
}

/// Whether the manifest at `path` is this data folder's: None when there is none, Err with why it stays.
fn owned(env: &InstallEnv, path: &Path) -> Option<Result<(), String>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("it cannot be read ({e})"))),
    };
    let Ok(manifest) = serde_json::from_str::<NativeMessagingManifest>(&raw) else {
        return Some(Err("it is not a manifest GOAT writes".into()));
    };
    Some(
        if same_file(Path::new(&manifest.path), &env.wrapper_path()) && wrapper_owned_by_env(env) {
            Ok(())
        } else {
            Err(format!(
                "another GOAT data folder registered it ({})",
                manifest.path
            ))
        },
    )
}

fn browsers(targets: &[BrowserTarget]) -> String {
    let mut names: Vec<&str> = targets.iter().map(|t| t.display_name).collect();
    names.dedup();
    format!("Chrome bridge registration for {}", names.join(", "))
}

/// The wrapper the manifests start, and on Windows the file naming its data folder.
fn wrapper(env: &InstallEnv) -> Vec<PathBuf> {
    let path = env.wrapper_path();
    if env.os == TargetOs::Windows {
        if !wrapper_owned_by_env(env) {
            return Vec::new();
        }
        let sidecar = path.with_file_name(super::shim::WRAPPER_DATA_DIR_SIDECAR);
        let mut files = replaced_wrappers(&path, &["old", "new"]);
        files.extend([path, sidecar].into_iter().filter(|p| p.exists()));
        return files;
    }
    let ours = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
        && std::fs::read_to_string(&path).is_ok_and(|text| text.contains(WRAPPER_MARK));
    if ours { vec![path] } else { Vec::new() }
}

/// Lists the registrations of `env.data_dir`. Changes nothing.
#[must_use]
pub fn plan(env: &InstallEnv) -> Registrations {
    let mut found = Registrations::default();
    for (path, targets) in manifests(env) {
        match owned(env, &path) {
            None => {}
            Some(Ok(())) => found.owned.push(Registration {
                path,
                detail: browsers(&targets),
            }),
            Some(Err(detail)) => found.foreign.push(Registration { path, detail }),
        }
    }
    found
        .owned
        .extend(wrapper(env).into_iter().map(|path| Registration {
            path,
            detail: "Chrome bridge program".into(),
        }));
    found
}

/// Removes what [plan] lists. The wrapper goes last: on Windows the file beside it proves whose the manifest is.
pub fn remove(env: &InstallEnv) -> Removed {
    let mut out = Removed::default();
    let wrapper = wrapper(env);
    for (path, targets) in manifests(env) {
        match owned(env, &path) {
            None => continue,
            Some(Err(detail)) => {
                out.foreign.push(Registration { path, detail });
                continue;
            }
            Some(Ok(())) => {}
        }
        #[cfg(windows)]
        for key in targets
            .iter()
            .filter_map(|t| t.windows_registry_key.as_ref())
        {
            if let Err(e) = super::installer::windows_registry::delete_hkcu_key_naming(key, &path) {
                out.failed.push(Registration {
                    path: PathBuf::from(format!("HKCU\\{key}")),
                    detail: e,
                });
            }
        }
        let detail = browsers(&targets);
        remove_file(path, detail, &mut out);
    }
    let failed_before = out.failed.len();
    for path in wrapper {
        // The data folder file comes last. It proves whose the programs are, so it stays while one of them does.
        if path.ends_with(super::shim::WRAPPER_DATA_DIR_SIDECAR) && out.failed.len() > failed_before
        {
            continue;
        }
        remove_file(path, "Chrome bridge program".into(), &mut out);
    }
    out
}

fn remove_file(path: PathBuf, detail: String, out: &mut Removed) {
    match std::fs::remove_file(&path) {
        Ok(()) => out.removed.push(Registration { path, detail }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => out.failed.push(Registration {
            path,
            detail: format!("it was not removed: {e}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::super::installer::{InstallOptions, install};
    use super::*;

    fn env(home: &Path, data: &str, os: TargetOs) -> InstallEnv {
        let data_dir = home.join(data);
        std::fs::create_dir_all(&data_dir).unwrap();
        let host_binary = home.join("goat2-host-bin");
        std::fs::write(&host_binary, "host").unwrap();
        InstallEnv {
            os,
            home_dir: home.to_path_buf(),
            xdg_config_home: None,
            local_app_data: Some(home.join("local")),
            data_dir,
            host_binary,
        }
    }

    fn register(env: &InstallEnv, channel: BridgeChannel) {
        let opts = InstallOptions {
            channel,
            extension_ids: vec!["a".repeat(32)],
            all_browsers: true,
            browsers: Vec::new(),
        };
        install(env, &opts).unwrap();
    }

    #[test]
    fn a_plan_changes_nothing_and_a_removal_takes_only_this_data_folders_files() {
        let home = tempfile::tempdir().unwrap();
        let mine = env(home.path(), ".goat2", TargetOs::Linux);
        let other = env(home.path(), ".goat2-dev", TargetOs::Linux);
        register(&mine, BridgeChannel::Stable);
        register(&other, BridgeChannel::Dev);
        let before = plan(&mine);
        assert!(!before.owned.is_empty() && !before.foreign.is_empty());
        assert_eq!(plan(&mine), before);
        assert!(before.owned.iter().all(|r| r.path.exists()));

        let done = remove(&mine);
        assert_eq!(done.removed.len(), before.owned.len());
        assert_eq!(done.foreign, before.foreign);
        assert!(done.failed.is_empty());
        assert!(before.owned.iter().all(|r| !r.path.exists()));
        assert!(before.foreign.iter().all(|r| r.path.exists()));
        assert!(!plan(&other).owned.is_empty());
        assert!(other.wrapper_path().exists());
        assert!(plan(&mine).owned.is_empty());
    }

    #[test]
    fn an_unreadable_manifest_or_a_wrapper_without_the_mark_stays() {
        let home = tempfile::tempdir().unwrap();
        let mine = env(home.path(), ".goat2", TargetOs::Linux);
        register(&mine, BridgeChannel::Stable);
        let manifest = plan(&mine).owned[0].path.clone();
        std::fs::write(&manifest, "{").unwrap();
        std::fs::write(mine.wrapper_path(), "#!/bin/sh\n").unwrap();
        let done = remove(&mine);
        assert!(done.foreign.iter().any(|r| r.path == manifest));
        assert!(manifest.exists() && mine.wrapper_path().exists());
    }

    #[test]
    fn a_manifest_shared_by_every_windows_browser_is_judged_once() {
        let home = tempfile::tempdir().unwrap();
        let mine = env(home.path(), ".goat2", TargetOs::Windows);
        let shared = manifests(&mine);
        assert_eq!(shared.len(), 2, "one file per channel");
        assert!(shared.values().all(|targets| targets.len() == 10));
        // The install itself writes registry keys on Windows, so there only the grouping is checked.
        if cfg!(not(windows)) {
            register(&mine, BridgeChannel::Stable);
            let wrapper = mine.wrapper_path();
            let named = |suffix: &str| wrapper.with_extension(format!("exe{suffix}"));
            let (running, unrelated) = (named(".old-17"), named(".old-notes"));
            std::fs::write(&running, "running").unwrap();
            std::fs::write(&unrelated, "mine").unwrap();
            let done = remove(&mine);
            assert_eq!(done.removed.len(), 4, "{done:?}");
            assert!(done.failed.is_empty());
            assert!(!running.exists() && unrelated.exists());

            // An update puts the new program in place, and one that cannot be copied keeps the old.
            register(&mine, BridgeChannel::Stable);
            std::fs::write(&mine.host_binary, "newer").unwrap();
            let running = std::fs::File::open(&wrapper).unwrap();
            register(&mine, BridgeChannel::Stable);
            assert_eq!(std::fs::read_to_string(&wrapper).unwrap(), "newer");
            assert_eq!(
                std::io::read_to_string(running).unwrap(),
                "host",
                "overwritten in place"
            );
            std::fs::remove_file(&mine.host_binary).unwrap();
            register(&mine, BridgeChannel::Stable);
            assert_eq!(std::fs::read_to_string(&wrapper).unwrap(), "newer");
            assert!(replaced_wrappers(&wrapper, &["old", "new"]).is_empty());
        }
    }
}

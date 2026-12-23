//! Policy checks and exact mount plans, on real folders in a temporary home.

use std::ffi::OsString;
use std::os::unix::fs::symlink;

use super::*;
use crate::linux::bwrap::build_vault_fence_bwrap_args;

pub(crate) struct Home {
    _dir: tempfile::TempDir,
    pub(crate) path: PathBuf,
}

impl Home {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(dir.path()).unwrap().join("home");
        std::fs::create_dir(&path).unwrap();
        Self { _dir: dir, path }
    }

    pub(crate) fn dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    pub(crate) fn file(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret").unwrap();
        path
    }

    fn plan(&self, policy: &VaultFencePolicy) -> Result<FencePlan, FenceRefusal> {
        plan_for_homes(policy, std::slice::from_ref(&self.path))
    }

    fn policy(&self, data_dir: &Path) -> VaultFencePolicy {
        VaultFencePolicy::for_host(&self.inputs(data_dir)).unwrap()
    }

    fn inputs<'a>(&'a self, data_dir: &'a Path) -> FenceInputs<'a> {
        FenceInputs {
            data_dir,
            home: Some(&self.path),
            runtime_dir: None,
            state_home: None,
            session_bus_address: None,
            host_port: Some(4100),
            session_dirs: &[],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
        }
    }
}

fn cover(path: &Path) -> FenceMount {
    FenceMount::Cover { path: path.into() }
}

fn show(path: PathBuf, read_only: bool) -> FenceMount {
    FenceMount::Show {
        path,
        read_only,
        create: true,
    }
}

fn refused(result: Result<FencePlan, FenceRefusal>, reason: FenceUnavailable, text: &str) {
    let refusal = result.expect_err(text);
    assert_eq!(refusal.reason, reason, "{refusal}");
    assert!(refusal.detail.contains(text), "{refusal}");
}

#[test]
fn only_an_enforced_fence_allows_automatic_use() {
    assert!(FenceStatus::Enforced.vault_auto_use_allowed());
    assert!(!FenceStatus::Bypassed.vault_auto_use_allowed());
    for reason in FenceUnavailable::ALL {
        assert!(!FenceStatus::Unavailable { reason }.vault_auto_use_allowed());
        assert!(!reason.remediation().is_empty());
        assert_eq!(
            FenceUnavailable::from_status(&reason.status_line()),
            Some(reason)
        );
        assert_eq!(serde_json::to_value(reason).unwrap(), reason.code());
    }
    for text in [
        "",
        "exec\n",
        "fence:",
        "fence:other\n",
        "exec\nfence:unsupported\n",
        "fence:unsupported\nexec\n",
    ] {
        assert_eq!(FenceUnavailable::from_status(text), None, "{text:?}");
    }
    let status = FenceStatus::Unavailable {
        reason: FenceUnavailable::ModeChanged,
    };
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"state":"unavailable","reason":"mode_changed"}"#
    );
}

#[test]
fn a_policy_with_anything_unexpected_is_refused() {
    let good = r#"{"version":1,"data_dirs":["/data"]}"#;
    let policy = VaultFencePolicy::from_json_slice(good.as_bytes()).unwrap();
    let again = serde_json::to_vec(&policy).unwrap();
    assert_eq!(VaultFencePolicy::from_json_slice(&again).unwrap(), policy);

    for bad in [
        "{}",
        r#"{"version":2,"data_dirs":["/data"]}"#,
        r#"{"version":1,"data_dirs":[]}"#,
        r#"{"version":1,"data_dirs":["data"]}"#,
        r#"{"version":1,"data_dirs":["/data/../etc"]}"#,
        r#"{"version":1,"data_dirs":["/data\u0000"]}"#,
        r#"{"version":1,"data_dirs":["/data"],"bypass":true}"#,
        r#"{"version":1,"data_dirs":["/data"],"denied_loopback_port":0}"#,
        r#"{"version":1,"data_dirs":["/data"],"hidden_sockets":["bus"]}"#,
    ] {
        let refusal = VaultFencePolicy::from_json_slice(bad.as_bytes()).expect_err(bad);
        assert_eq!(refusal.reason, FenceUnavailable::Unsupported, "{bad}");
    }
}

#[test]
fn a_data_folder_is_covered_and_only_listed_folders_come_back() {
    let home = Home::new();
    let data = home.dir(".goat2");
    // Only the folder itself.
    assert_eq!(
        home.plan(&home.policy(&data)).unwrap().mounts,
        [cover(&data)]
    );

    for name in ["secrets/a.bin", "claude-home/x", "added-later/x"] {
        home.file(&format!(".goat2/{name}"));
    }
    for name in FENCE_CONTROL_NAMES {
        home.file(&format!(".goat2/{name}"));
    }
    for name in FENCE_WRITABLE_DIRS.iter().chain(FENCE_READ_ONLY_DIRS) {
        home.dir(&format!(".goat2/{name}"));
    }
    let plan = home.plan(&home.policy(&data)).unwrap();
    assert_eq!(
        plan.mounts,
        [
            cover(&data),
            show(data.join("agent-downloads"), false),
            show(data.join("builtin-skills"), true),
            show(data.join("claude-processes"), true),
            show(data.join("projects"), false),
            show(data.join("repos"), false),
            show(data.join("skills"), true),
            show(data.join("threads"), true),
            show(data.join("worktrees"), false),
        ]
    );
    // The launcher checks each of these afterwards.
    let hidden: Vec<&Path> = plan.hidden.iter().map(|hidden| &*hidden.path).collect();
    for name in [
        "",
        "secrets",
        "settings.json",
        "host.json",
        "statev2.sqlite-wal",
    ] {
        let path = if name.is_empty() {
            data.clone()
        } else {
            data.join(name)
        };
        assert!(hidden.contains(&&*path), "{path:?}");
    }
}

#[test]
fn a_session_gets_its_own_folders_and_no_others() {
    let home = Home::new();
    let data = home.dir(".goat2");
    home.file(".goat2/provider-homes/claude-2/.credentials.json");
    home.file(".goat2/claude-home/.credentials.json");
    home.file(".goat2/secret-files/thr_1/a");
    home.file(".goat2/secret-files/thr_2/a");
    home.dir(".goat2/threads/thr_1");
    let session = [
        data.join("provider-homes/claude-2"),
        data.join("threads/thr_1"),
    ];
    let delivered = [data.join("secret-files/thr_1")];
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        session_dirs: &session,
        session_read_only_dirs: &delivered,
        ..home.inputs(&data)
    })
    .unwrap();
    assert_eq!(
        home.plan(&policy).unwrap().mounts,
        [
            cover(&data),
            show(data.join("threads"), true),
            show(data.join("provider-homes/claude-2"), false),
            show(data.join("secret-files/thr_1"), true),
            // Its place exists in the shown folder.
            FenceMount::Show {
                path: data.join("threads/thr_1"),
                read_only: false,
                create: false,
            },
        ]
    );
}

#[test]
fn other_default_data_folders_and_a_custom_one_are_covered() {
    let home = Home::new();
    let custom = home.dir("elsewhere/goat");
    let default = home.dir(".goat2");
    home.file("elsewhere/goat/secrets/a");
    home.file(".goat2/secrets/a");
    home.dir(".goat2/worktrees");
    let plan = home.plan(&home.policy(&custom)).unwrap();
    assert_eq!(
        plan.mounts,
        [
            cover(&default),
            show(default.join("worktrees"), false),
            cover(&custom),
        ]
    );
}

#[test]
fn a_linked_data_folder_is_covered_where_it_really_is() {
    let home = Home::new();
    let real = home.dir("disk/goat");
    home.file("disk/goat/settings.json");
    home.dir("disk/goat/worktrees");
    let given = home.path.join(".goat2");
    symlink(&real, &given).unwrap();
    let plan = home.plan(&home.policy(&given)).unwrap();
    assert_eq!(
        plan.mounts,
        [cover(&real), show(real.join("worktrees"), false)]
    );
    assert_eq!(plan.aliases, [(given.clone(), real.clone())]);
    for path in [given.join("settings.json"), real.join("settings.json")] {
        assert!(plan.denied.contains(&path), "{path:?}");
    }
}

#[test]
fn a_data_folder_in_a_worktree_is_covered_after_the_worktree_is_shown() {
    let home = Home::new();
    let outer = home.dir(".goat2");
    let inner = home.dir(".goat2/worktrees/w1/dev-data");
    home.file(".goat2/worktrees/w1/dev-data/secrets/a");
    home.dir(".goat2/worktrees/w1/dev-data/worktrees");
    let plan = home.plan(&home.policy(&inner)).unwrap();
    assert_eq!(
        plan.mounts,
        [
            cover(&outer),
            show(outer.join("worktrees"), false),
            cover(&inner),
            show(inner.join("worktrees"), false),
        ]
    );
}

#[test]
fn a_home_or_system_folder_is_never_a_data_folder() {
    let home = Home::new();
    symlink(&home.path, home.path.join("to-home")).unwrap();
    symlink("/", home.path.join("to-root")).unwrap();
    symlink("/usr", home.path.join("to-usr")).unwrap();
    for data in [
        home.path.clone(),
        home.path.parent().unwrap().to_path_buf(),
        home.path.join("to-home"),
        home.path.join("to-root"),
        home.path.join("to-usr"),
        PathBuf::from("/"),
    ] {
        refused(
            home.plan(&home.policy(&data)),
            FenceUnavailable::Unsupported,
            "home or system folder",
        );
    }
    symlink("nowhere", home.path.join("dangling")).unwrap();
    refused(
        home.plan(&home.policy(&home.path.join("dangling"))),
        FenceUnavailable::Unsupported,
        "does not exist",
    );
    refused(
        home.plan(&home.policy(&home.path.join("missing"))),
        FenceUnavailable::Unsupported,
        "no data folder exists",
    );
}

#[test]
fn a_visible_folder_that_overlaps_a_hidden_one_is_refused() {
    let home = Home::new();
    let data = home.dir(".goat2");
    home.file(".goat2/secrets/deep/a");
    home.dir(".goat2/bots");
    home.dir("other");
    let with = |visible: PathBuf| {
        let mut policy = home.policy(&data);
        policy.visible_subdirs = vec![visible];
        home.plan(&policy)
    };
    for visible in ["secrets", "secrets/deep"] {
        refused(
            with(data.join(visible)),
            FenceUnavailable::Unsupported,
            "overlaps",
        );
    }
    let mut policy = home.policy(&data);
    policy.secret_paths = vec![data.join("bots/key")];
    policy.visible_subdirs = vec![data.join("bots")];
    refused(
        home.plan(&policy),
        FenceUnavailable::Unsupported,
        "overlaps",
    );
    for outside in [data.clone(), home.path.join("other")] {
        refused(
            with(outside),
            FenceUnavailable::Unsupported,
            "not inside a data folder",
        );
    }

    // The same through links, also to a folder that is hidden only because nothing lists it.
    for (name, target) in [
        ("a", data.join("secrets")),
        ("b", data.join("secrets/deep")),
        ("c", data.clone()),
        ("d", home.path.clone()),
        ("e", data.join("bots")),
    ] {
        symlink(&target, data.join(name)).unwrap();
        refused(
            with(data.join(name)),
            FenceUnavailable::Unsupported,
            "overlaps",
        );
    }
}

#[test]
fn a_listed_folder_on_another_disk_stays_reachable_through_its_link() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let disk = home.dir("disk/worktrees");
    symlink(&disk, data.join("worktrees")).unwrap();
    assert_eq!(
        home.plan(&home.policy(&data)).unwrap().mounts,
        [
            cover(&data),
            FenceMount::Link {
                path: data.join("worktrees"),
                target: disk,
            },
        ]
    );
}

#[test]
fn a_secret_with_a_name_elsewhere_makes_the_fence_unavailable() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let secret = home.file(".goat2/secrets/sub/a.bin");
    let settings = home.file(".goat2/settings.json");
    // A crash of the secret store leaves two names, both hidden.
    std::fs::hard_link(&secret, data.join("secrets/a.tmp")).unwrap();
    home.plan(&home.policy(&data)).unwrap();

    for file in [secret, settings] {
        let other = home.path.join("copy");
        std::fs::hard_link(&file, &other).unwrap();
        refused(
            home.plan(&home.policy(&data)),
            FenceUnavailable::HardLinkedSecret,
            "names",
        );
        std::fs::remove_file(other).unwrap();
    }

    let outside = home.file("outside.key");
    symlink(outside, data.join("secrets/linked")).unwrap();
    refused(
        home.plan(&home.policy(&data)),
        FenceUnavailable::Unsupported,
        "stays visible",
    );
}

#[test]
fn sockets_and_secrets_outside_the_data_folder_are_hidden_one_by_one() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let runtime = home.dir("run");
    home.file("run/bus");
    home.file("run/systemd/private");
    home.file("run/pipewire-0");
    let state = home.dir(".local/state/herdr-core");
    let bus = home.file("odd bus");
    // A secrets folder that is a link is hidden where it really is.
    let vault = home.dir("vault");
    home.file("vault/a.bin");
    symlink(&vault, data.join("secrets")).unwrap();

    let address = format!(
        "unix:abstract=/tmp/x,guid=1;unix:path={},guid=2",
        bus.display().to_string().replace(' ', "%20")
    );
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        runtime_dir: Some(&runtime),
        session_bus_address: Some(&address),
        ..home.inputs(&data)
    })
    .unwrap();
    for name in FENCE_RUNTIME_NAMES {
        assert!(policy.hidden_sockets.contains(&runtime.join(name)));
    }
    let plan = home.plan(&policy).unwrap();
    let hide = |path: PathBuf, directory| FenceMount::Hide { path, directory };
    assert_eq!(
        plan.mounts,
        [
            cover(&data),
            hide(bus, false),
            hide(vault, true),
            hide(runtime.join("bus"), false),
            hide(runtime.join("systemd"), true),
            hide(state, true),
        ]
    );
}

#[test]
fn bubblewrap_gets_the_same_steps() {
    let home = Home::new();
    let data = home.dir(".goat2");
    home.dir(".goat2/worktrees");
    home.dir(".goat2/threads");
    let bus = home.file("bus");
    let disk = home.dir("disk");
    symlink(&disk, data.join("projects")).unwrap();
    let mut policy = home.policy(&data);
    policy.hidden_sockets = vec![bus.clone()];
    let args = build_vault_fence_bwrap_args(&home.plan(&policy).unwrap(), 9, &home.path);
    let (worktrees, threads) = (data.join("worktrees"), data.join("threads"));
    let expected: Vec<OsString> = [
        "--dev-bind".as_ref(),
        "/".as_ref(),
        "/".as_ref(),
        "--tmpfs".as_ref(),
        data.as_os_str(),
        "--ro-bind".as_ref(),
        "/dev/null".as_ref(),
        bus.as_os_str(),
        "--symlink".as_ref(),
        disk.as_os_str(),
        data.join("projects").as_os_str(),
        "--ro-bind".as_ref(),
        threads.as_os_str(),
        threads.as_os_str(),
        "--bind".as_ref(),
        worktrees.as_os_str(),
        worktrees.as_os_str(),
        "--remount-ro".as_ref(),
        data.as_os_str(),
        "--chdir".as_ref(),
        home.path.as_os_str(),
        "--seccomp".as_ref(),
        "9".as_ref(),
    ]
    .into_iter()
    .map(std::ffi::OsStr::to_os_string)
    .collect();
    assert_eq!(args, expected);
}

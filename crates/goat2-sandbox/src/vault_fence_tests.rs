//! Policy checks and exact mount plans, on real folders in a temporary home.

use std::ffi::OsString;
use std::os::unix::fs::symlink;

use super::*;
use crate::linux::bwrap::build_vault_fence_bwrap_args;

pub(crate) struct Home {
    _dir: tempfile::TempDir,
    pub(crate) path: PathBuf,
    install: [PathBuf; 1],
    pub(crate) host: PathBuf,
    pub(crate) terminal: [PathBuf; 1],
}

impl Home {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let install = path.join("install");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(install.join("launcher"), "program").unwrap();
        let host = install.join("goat2-host");
        std::fs::write(&host, "program").unwrap();
        let terminal = path.with_file_name("herdr-core");
        std::fs::create_dir(&terminal).unwrap();
        Self {
            _dir: dir,
            path,
            install: [install],
            host,
            terminal: [terminal],
        }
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

    pub(crate) fn plan(&self, policy: &VaultFencePolicy) -> Result<FencePlan, FenceRefusal> {
        plan_for_homes(policy, std::slice::from_ref(&self.path))
    }

    /// As a host that starts now would see it.
    pub(crate) fn recorded(&self, data_dir: &Path) -> Vec<FenceDataDir> {
        FenceDataDir::record_all(data_dir, Some(&self.path)).unwrap()
    }

    pub(crate) fn policy(&self, data_dir: &Path) -> VaultFencePolicy {
        VaultFencePolicy::for_host(&self.inputs(&self.recorded(data_dir))).unwrap()
    }

    pub(crate) fn inputs<'a>(&'a self, data_dirs: &'a [FenceDataDir]) -> FenceInputs<'a> {
        FenceInputs {
            data_dirs,
            install_paths: &self.install,
            host_program: &self.host,
            terminal_folders: &self.terminal,
            home: Some(&self.path),
            runtime_dir: None,
            state_home: None,
            session_bus_address: None,
            host_ports: &[4100],
            thread_dir: None,
            session_dirs: &[],
            session_read_only_dirs: &[],
            extra_hidden_sockets: &[],
            hidden_prefixes: &[],
            workspaces: &[],
            zdotdir: None,
            settings_paths: &[],
            tmux_tmpdir: None,
            display: None,
            wayland_display: None,
        }
    }

    /// The plan without the parts every plan has: the read-only install folder, the terminal folder, the pins and what
    /// this machine has at the fixed places outside the home folder.
    fn steps(&self, policy: &VaultFencePolicy) -> Vec<FenceMount> {
        let of_machine = machine_places();
        let mut mounts = self.plan(policy).unwrap().mounts;
        mounts.retain(|step| match step {
            FenceMount::Pin { .. } => false,
            FenceMount::Protect { path } => *path != self.install[0],
            FenceMount::Hide { path, .. } => {
                *path != self.terminal[0] && !of_machine.contains(path)
            }
            _ => true,
        });
        mounts
    }

    /// The pins in the home folder, and whether each is a link.
    fn pins(&self, policy: &VaultFencePolicy) -> Vec<(String, bool)> {
        (self.plan(policy).unwrap().mounts.iter())
            .filter_map(|step| match step {
                FenceMount::Pin { path, link } => {
                    Some((path.strip_prefix(&self.path).ok()?, *link))
                }
                _ => None,
            })
            .map(|(path, link)| (path.display().to_string(), link))
            .collect()
    }
}

pub(crate) fn hide(path: PathBuf, kind: HiddenKind) -> FenceMount {
    FenceMount::Hide { path, kind }
}

/// The sockets and devices at fixed places that exist here, resolved. A desktop has the folder of its X11 server, for
/// example, and a build machine often has nothing.
fn machine_places() -> Vec<PathBuf> {
    (places::service_sockets(None, None).into_iter())
        .chain(places::input_paths(None, None, None).unwrap())
        .filter_map(|path| match paths::find(&path).unwrap() {
            paths::Found::At(path) | paths::Found::BrokenLink(path) => Some(path),
            paths::Found::Missing => None,
        })
        .collect()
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

pub(crate) fn refused(
    result: Result<FencePlan, FenceRefusal>,
    reason: FenceUnavailable,
    text: &str,
) {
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
    let good = serde_json::json!({
        "version": 5,
        "data_dirs": [{"path": "/data", "found": {"real": "/disk/data", "dev": 1, "ino": 2}}],
        "read_only_paths": ["/install"],
        "host_program": "/install/goat2-host",
        "required_folders": ["/run/herdr-core"],
        "hidden_sockets": ["/run/herdr-core"],
        "denied_loopback_ports": [4100, 4101],
    });
    let read =
        |json: &serde_json::Value| VaultFencePolicy::from_json_slice(json.to_string().as_bytes());
    let policy = read(&good).unwrap();
    assert_eq!(
        read(&serde_json::to_value(&policy).unwrap()).unwrap(),
        policy
    );

    let folder = |path: &str| serde_json::json!([{"path": path, "found": null}]);
    for (field, value) in [
        ("version", serde_json::json!(3)),
        ("workspaces", serde_json::json!(["work"])),
        ("startup_paths", serde_json::json!([".zshrc"])),
        ("host_program", serde_json::json!("goat2-host")),
        ("required_folders", serde_json::json!([])),
        ("required_folders", serde_json::json!(["herdr-core"])),
        // Required and not hidden.
        ("required_folders", serde_json::json!(["/other"])),
        ("version", serde_json::json!(null)),
        ("data_dirs", serde_json::json!([])),
        ("data_dirs", serde_json::json!(["/data"])),
        // What the host found must be said, also when it is nothing.
        ("data_dirs", serde_json::json!([{"path": "/data"}])),
        (
            "data_dirs",
            serde_json::json!([{"path": "/data", "found": {"real": "data", "dev": 1, "ino": 2}}]),
        ),
        ("data_dirs", folder("data")),
        ("data_dirs", folder("/data/../etc")),
        ("data_dirs", folder("/data\0")),
        ("bypass", serde_json::json!(true)),
        ("read_only_paths", serde_json::json!([])),
        ("read_only_paths", serde_json::json!(["install"])),
        ("denied_loopback_ports", serde_json::json!([4100, 0])),
        (
            "denied_loopback_ports",
            serde_json::json!(vec![1; MAX_VAULT_FENCE_PATHS + 1]),
        ),
        (
            "hidden_sockets",
            serde_json::json!(["bus", "/run/herdr-core"]),
        ),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        let refusal = read(&bad).expect_err(&bad.to_string());
        assert_eq!(refusal.reason, FenceUnavailable::Unsupported, "{bad}");
    }
    for field in ["read_only_paths", "host_program", "required_folders"] {
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(read(&missing).is_err(), "{field}");
    }
}

#[test]
fn only_what_the_machine_cannot_do_allows_a_start_without_the_fence() {
    let allowed: Vec<&str> = (FenceUnavailable::ALL.into_iter())
        .filter(|reason| reason.allows_unfenced_start())
        .map(FenceUnavailable::code)
        .collect();
    assert_eq!(
        allowed,
        [
            "user_namespace_blocked",
            "launcher_missing",
            "kernel_too_old",
            "keychain_sign_in",
            "access_mode",
            "provider_unsupported",
            "system_unsupported"
        ]
    );
}

#[test]
fn a_data_folder_is_covered_and_only_listed_folders_come_back() {
    let home = Home::new();
    let data = home.dir(".goat2");
    // Only the folder itself.
    assert_eq!(home.steps(&home.policy(&data)), [cover(&data)]);

    for name in ["secrets/a.bin", "claude-home/x", "added-later/x"] {
        home.file(&format!(".goat2/{name}"));
    }
    for name in FENCE_CONTROL_NAMES {
        home.file(&format!(".goat2/{name}"));
    }
    for name in FENCE_WRITABLE_DIRS.iter().chain(FENCE_READ_ONLY_DIRS) {
        home.dir(&format!(".goat2/{name}"));
    }
    let policy = home.policy(&data);
    let plan = home.plan(&policy).unwrap();
    assert_eq!(
        home.steps(&policy),
        [
            cover(&data),
            show(data.join("agent-downloads"), true),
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
    home.dir(".goat2/threads/thr_1/artifacts");
    let session = [data.join("provider-homes/claude-2")];
    let delivered = [data.join("secret-files/thr_1")];
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        thread_dir: Some(&data.join("threads/thr_1")),
        session_dirs: &session,
        session_read_only_dirs: &delivered,
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    assert_eq!(
        home.steps(&policy),
        [
            cover(&data),
            show(data.join("threads"), true),
            show(data.join("provider-homes/claude-2"), false),
            show(data.join("secret-files/thr_1"), true),
            // Its place exists in the shown folder.
            FenceMount::Show {
                path: data.join("threads/thr_1/artifacts"),
                read_only: false,
                create: false,
            },
        ]
    );
}

#[test]
fn a_thread_folder_is_never_writable_as_a_whole() {
    let home = Home::new();
    let data = home.dir(".goat2");
    home.file(".goat2/threads/thr_1/goat.jsonl");
    home.dir(".goat2/threads/thr_1/artifacts");
    let linked = home.path.join("linked");
    symlink(&data, &linked).unwrap();
    let recorded = home.recorded(&data);
    for dir in [
        data.join("threads"),
        data.join("threads/thr_1"),
        linked.join("threads/thr_1"),
    ] {
        let policy = VaultFencePolicy::for_host(&FenceInputs {
            session_dirs: std::slice::from_ref(&dir),
            ..home.inputs(&recorded)
        })
        .unwrap();
        refused(home.plan(&policy), FenceUnavailable::Unsupported, "log");
    }

    let policy = VaultFencePolicy::for_host(&FenceInputs {
        thread_dir: Some(&data.join("threads/thr_1")),
        ..home.inputs(&recorded)
    })
    .unwrap();
    let plan = home.plan(&policy).unwrap();
    assert!(plan.protects(&data.join("threads/thr_1/goat.jsonl")));
    assert!(plan.protects(&data.join("threads/thr_1/new")));
    assert!(!plan.protects(&data.join("threads/thr_1/artifacts/new")));
}

#[test]
fn other_default_data_folders_and_a_custom_one_are_covered() {
    let home = Home::new();
    let custom = home.dir("elsewhere/goat");
    let default = home.dir(".goat2");
    home.file("elsewhere/goat/secrets/a");
    home.file(".goat2/secrets/a");
    home.dir(".goat2/worktrees");
    assert_eq!(
        home.steps(&home.policy(&custom)),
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
    let policy = home.policy(&given);
    let plan = home.plan(&policy).unwrap();
    assert_eq!(
        home.steps(&policy),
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
    let policy = home.policy(&inner);
    assert_eq!(
        home.steps(&policy),
        [
            cover(&outer),
            show(outer.join("worktrees"), false),
            cover(&inner),
            show(inner.join("worktrees"), false),
        ]
    );
    // The folder above it stays in its place, in the shown folder.
    assert_eq!(
        home.pins(&policy),
        [
            (String::new(), false),
            (".goat2/worktrees/w1".to_owned(), false),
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
    // A host always has its own data folder.
    symlink("nowhere", home.path.join("dangling")).unwrap();
    for data in ["dangling", "missing"] {
        let recorded = home.recorded(&home.path.join(data));
        assert_eq!(recorded[0].found, None);
        let refusal = VaultFencePolicy::for_host(&home.inputs(&recorded)).unwrap_err();
        assert!(refusal.detail.contains("not recorded"), "{refusal}");
    }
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
        home.steps(&home.policy(&data)),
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
fn a_read_only_folder_stays_read_only_behind_a_link() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let skills = home.dir("disk/skills");
    let threads = home.dir("disk/threads");
    let artifacts = home.dir("disk/threads/thr_1/artifacts");
    symlink(&skills, data.join("skills")).unwrap();
    symlink(&threads, data.join("threads")).unwrap();
    let link = |name: &str, target: &Path| FenceMount::Link {
        path: data.join(name),
        target: target.into(),
    };
    let protect = |path: &Path| FenceMount::Protect { path: path.into() };
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        thread_dir: Some(&data.join("threads/thr_1")),
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    assert_eq!(
        home.steps(&policy),
        [
            cover(&data),
            link("skills", &skills),
            link("threads", &threads),
            protect(&skills),
            protect(&threads),
            // The one place an agent writes to, also there.
            FenceMount::Show {
                path: artifacts,
                read_only: false,
                create: false,
            },
        ]
    );
    // Nobody can put another folder in place of the target.
    assert!(home.pins(&policy).contains(&("disk".to_owned(), false)));

    // A link to a folder that is listed as writable: the agent must not get around it by the other name.
    std::fs::remove_file(data.join("skills")).unwrap();
    home.dir(".goat2/projects");
    symlink("projects", data.join("skills")).unwrap();
    let steps = home.steps(&home.policy(&data));
    assert!(
        steps.contains(&show(data.join("projects"), true)),
        "{steps:#?}"
    );

    let mut elsewhere = home.policy(&data);
    std::fs::remove_file(data.join("skills")).unwrap();
    symlink(&home.path, data.join("skills")).unwrap();
    elsewhere.data_dirs.truncate(1);
    refused(
        home.plan(&elsewhere),
        FenceUnavailable::Unsupported,
        "overlaps",
    );
}

/// An agent of an earlier session can make these where a data folder or socket does not exist yet.
#[test]
fn what_an_agent_plants_at_an_unused_name_does_not_stop_the_next_session() {
    type Plant = (&'static str, fn(&Path), HiddenKind);
    let plants: [Plant; 7] = [
        (
            "dangling",
            |at| symlink("nowhere", at).unwrap(),
            HiddenKind::Link,
        ),
        (
            "dangling chain",
            |at| {
                symlink("nowhere", at.with_extension("next")).unwrap();
                symlink(at.with_extension("next"), at).unwrap();
            },
            HiddenKind::Link,
        ),
        ("loop", |at| symlink(at, at).unwrap(), HiddenKind::Link),
        (
            "too long",
            |at| symlink("x".repeat(300), at).unwrap(),
            HiddenKind::Link,
        ),
        ("root", |at| symlink("/", at).unwrap(), HiddenKind::Link),
        (
            "home",
            |at| symlink(at.parent().unwrap(), at).unwrap(),
            HiddenKind::Link,
        ),
        (
            "file",
            |at| std::fs::write(at, "").unwrap(),
            HiddenKind::File,
        ),
    ];
    for (what, plant, kind) in plants {
        // Before and after the host recorded that nothing is there.
        for early in [true, false] {
            let home = Home::new();
            let data = home.dir(".goat2");
            home.dir(".goat2/worktrees");
            let release = home.path.join(".goat2-release");
            if early {
                plant(&release);
            }
            let policy = home.policy(&data);
            if release.symlink_metadata().is_err() {
                plant(&release);
            }
            assert_eq!(
                home.steps(&policy),
                [
                    cover(&data),
                    hide(release.clone(), kind),
                    show(data.join("worktrees"), false),
                ],
                "{what}"
            );
            let plan = home.plan(&policy).unwrap();
            assert!(plan.denied.contains(&release), "{what}");
            assert!(plan.hidden.iter().any(|hidden| hidden.path == release));
        }
    }

    for (what, plant, kind) in plants.into_iter().take(4) {
        let home = Home::new();
        let data = home.dir(".goat2");
        let socket = home.dir(".local/state").join("herdr-core");
        plant(&socket);
        let policy = home.policy(&data);
        assert_eq!(
            home.steps(&policy),
            [cover(&data), hide(socket, kind)],
            "{what}"
        );
        let pins = home.pins(&policy);
        for path in [".local", ".local/state"] {
            assert!(pins.contains(&(path.to_owned(), false)), "{what} {path}");
        }
    }

    // A whole folder with a trap in it.
    let home = Home::new();
    let data = home.dir(".goat2");
    let policy = home.policy(&data);
    let release = home.dir(".goat2-release");
    symlink("nowhere", release.join("secrets")).unwrap();
    assert_eq!(home.steps(&policy), [cover(&data), cover(&release)]);

    // The same in a folder the host knows. In the host's own, a secret saved through such a link would be visible.
    let known = home.policy(&data);
    assert_eq!(home.steps(&known), [cover(&data), cover(&release)]);
    symlink("nowhere", data.join("secrets")).unwrap();
    refused(
        home.plan(&known),
        FenceUnavailable::Unsupported,
        "does not exist",
    );
}

#[test]
fn a_data_folder_that_was_moved_or_replaced_is_refused() {
    fn swap(home: &Home) {
        std::fs::rename(home.path.join("disk/goat"), home.path.join("away")).unwrap();
        home.dir("disk/goat");
    }
    type Change = (&'static str, fn(&Home));
    let changes: [Change; 6] = [
        ("swapped", swap),
        ("parent swapped", |home| {
            std::fs::rename(home.path.join("disk"), home.path.join("away")).unwrap();
            home.dir("disk/goat");
        }),
        ("removed", |home| {
            std::fs::remove_dir_all(home.path.join("disk")).unwrap();
        }),
        ("another link", |home| {
            std::fs::remove_file(home.path.join(".goat2")).unwrap();
            symlink(home.dir("empty"), home.path.join(".goat2")).unwrap();
        }),
        ("the same folder elsewhere", |home| {
            std::fs::rename(home.path.join("disk/goat"), home.path.join("away")).unwrap();
            std::fs::remove_file(home.path.join(".goat2")).unwrap();
            symlink(home.path.join("away"), home.path.join(".goat2")).unwrap();
        }),
        ("link removed", |home| {
            std::fs::remove_file(home.path.join(".goat2")).unwrap();
        }),
    ];
    for (what, change) in changes {
        let home = Home::new();
        let given = home.path.join(".goat2");
        symlink(home.dir("disk/goat"), &given).unwrap();
        let policy = home.policy(&given);
        assert_eq!(home.steps(&policy).len(), 1);
        change(&home);
        let refusal = home.plan(&policy).expect_err(what);
        assert_eq!(
            refusal.reason,
            FenceUnavailable::DataFolderChanged,
            "{what}"
        );
    }

    // One of the other data folders counts as well.
    let home = Home::new();
    let data = home.dir(".goat2");
    let other = home.dir(".goat2-dev");
    let policy = home.policy(&data);
    std::fs::rename(&other, home.path.join("away")).unwrap();
    refused(
        home.plan(&policy),
        FenceUnavailable::DataFolderChanged,
        ".goat2-dev",
    );
}

#[test]
fn links_and_folders_that_lead_to_a_data_folder_stay_in_place() {
    let home = Home::new();
    home.dir("disk/a/goat");
    symlink("disk", home.path.join("to-disk")).unwrap();
    symlink("to-disk/a/goat", home.path.join(".goat2")).unwrap();
    let policy = home.policy(&home.path.join(".goat2"));
    assert_eq!(
        home.pins(&policy),
        [
            ("", false),
            (".goat2", true),
            ("disk", false),
            ("to-disk", true),
            ("disk/a", false),
        ]
        .map(|(path, link)| (path.to_owned(), link))
    );
    // Nothing is gained by pinning what this user cannot move.
    let plan = home.plan(&policy).unwrap();
    // SAFETY: infallible query.
    if unsafe { libc::geteuid() } != 0 {
        let root = |step: &FenceMount| matches!(step, FenceMount::Pin { path, .. } if path == "/tmp" || path == "/");
        assert!(!plan.mounts.iter().any(root));
    }
}

#[test]
fn the_installed_programs_are_read_only_wherever_they_are() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let launcher = home.install[0].join("launcher");
    let policy = home.policy(&data);
    let plan = home.plan(&policy).unwrap();
    assert!(plan.mounts.contains(&FenceMount::Protect {
        path: home.install[0].clone()
    }));
    assert!(plan.protects(&launcher));
    assert!(!plan.protects(&home.path.join("project")));
    plan.require_protected(Ok(launcher.clone())).unwrap();

    // A launcher outside the listed folders, and one that was deleted or replaced while it runs.
    let other = home.file("other/launcher");
    for path in [other, home.path.join("install/launcher (deleted)")] {
        let refusal = plan.require_protected(Ok(path)).unwrap_err();
        assert_eq!(refusal.reason, FenceUnavailable::Unsupported);
    }

    // A development build in a worktree.
    let build = home.dir(".goat2/worktrees/w1/target/debug");
    let mut in_worktree = home.policy(&data);
    in_worktree.read_only_paths = vec![build.clone()];
    let plan = home.plan(&in_worktree).unwrap();
    assert!(plan.protects(&build.join("launcher")));
    assert!(!plan.protects(&data.join("worktrees/w1/src")));
    assert_eq!(
        home.pins(&in_worktree),
        ["", ".goat2/worktrees/w1", ".goat2/worktrees/w1/target"]
            .map(|path| (path.to_owned(), false))
    );

    // A link that starts the host: the link stays, and so does the file it leads to.
    symlink(&launcher, home.dir(".local/bin").join("goat2-host")).unwrap();
    let mut linked = home.policy(&data);
    linked.read_only_paths = vec![home.path.join(".local/bin/goat2-host")];
    let plan = home.plan(&linked).unwrap();
    assert!(plan.protects(&launcher));
    assert!(
        home.pins(&linked)
            .contains(&(".local/bin/goat2-host".to_owned(), true))
    );

    for (path, text) in [
        (home.path.join("missing"), "does not exist"),
        (home.path.clone(), "holds the home folder"),
        (PathBuf::from("/"), "holds the home folder"),
    ] {
        let mut policy = home.policy(&data);
        policy.read_only_paths.push(path);
        refused(home.plan(&policy), FenceUnavailable::Unsupported, text);
    }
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
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    for name in FENCE_RUNTIME_NAMES {
        assert!(policy.hidden_sockets.contains(&runtime.join(name)));
    }
    assert_eq!(
        home.steps(&policy),
        [
            cover(&data),
            hide(bus, HiddenKind::File),
            hide(vault, HiddenKind::Folder),
            hide(runtime.join("bus"), HiddenKind::File),
            hide(runtime.join("systemd"), HiddenKind::Folder),
            hide(state, HiddenKind::Folder),
        ]
    );
    // Moved away, the terminal's folder would be reachable, and the next session would not find it.
    assert_eq!(
        home.pins(&policy),
        ["", ".local", "run", ".local/state"].map(|path| (path.to_owned(), false))
    );
}

#[test]
fn what_this_machine_has_at_the_fixed_places_is_hidden() {
    let home = Home::new();
    let plan = home.plan(&home.policy(&home.dir(".goat2"))).unwrap();
    for path in machine_places() {
        let is_hidden = |step: &FenceMount| matches!(step, FenceMount::Hide { path: hidden, .. } if *hidden == path);
        assert!(plan.mounts.iter().any(is_hidden), "{path:?}");
        assert!(plan.hidden.iter().any(|hidden| hidden.path == path));
    }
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
    let terminal = home.terminal[0].clone();
    policy.hidden_sockets = vec![bus.clone(), terminal.clone()];
    let mut plan = home.plan(&policy).unwrap();
    let args = build_vault_fence_bwrap_args(&plan, 9, &home.path).unwrap();
    // The folders above the home folder differ between machines.
    let above = (plan.mounts.iter())
        .filter(|step| matches!(step, FenceMount::Pin { path, .. } if home.path.starts_with(path) && *path != home.path))
        .count();
    let args = [&args[..3], &args[3 + 3 * above..]].concat();
    let install = home.install[0].as_os_str();
    let (worktrees, threads) = (data.join("worktrees"), data.join("threads"));
    let expected: Vec<OsString> = [
        "--dev-bind".as_ref(),
        "/".as_ref(),
        "/".as_ref(),
        "--tmpfs".as_ref(),
        terminal.as_os_str(),
        "--bind".as_ref(),
        home.path.as_os_str(),
        home.path.as_os_str(),
        "--tmpfs".as_ref(),
        data.as_os_str(),
        "--ro-bind".as_ref(),
        "/dev/null".as_ref(),
        bus.as_os_str(),
        "--ro-bind".as_ref(),
        install,
        install,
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
        terminal.as_os_str(),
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

    let link = home.path.join("link");
    for step in [
        hide(link.clone(), HiddenKind::Link),
        FenceMount::Pin {
            path: link,
            link: true,
        },
    ] {
        plan.mounts = vec![step];
        assert!(build_vault_fence_bwrap_args(&plan, 9, &home.path).is_err());
    }
}

/// The name of a container service can be a link. When it leads to a folder that the session needs, hiding the service
/// would take that folder away. On Linux an agent can make such a link to stop later sessions, so only the link is hidden,
/// and no session there counts as enforced. On macOS the session is refused, because the service would stay reachable.
#[test]
fn a_socket_name_that_leads_to_a_needed_folder() {
    for target in [
        "",
        "work",
        "/",
        ".goat2",
        ".goat2/worktrees",
        ".goat2/threads",
    ] {
        let home = Home::new();
        let data = home.dir(".goat2");
        home.dir(".goat2/worktrees");
        home.dir(".goat2/threads");
        let work = home.dir("work/project");
        let planted = home.path.join(".colima");
        symlink(home.path.join(target), &planted).unwrap();
        let mut policy = home.policy(&data);
        policy.workspaces = vec![work];
        policy.hidden_sockets.push(planted.clone());
        let plan = home.plan(&policy);
        if cfg!(target_os = "linux") {
            let mounts = plan.unwrap().mounts;
            let hidden = hide(planted.clone(), HiddenKind::Link);
            assert!(mounts.contains(&hidden), "{target:?}: {mounts:#?}");
        } else {
            assert!(plan.is_err(), "{target:?}: {plan:#?}");
        }
    }
}

#[test]
fn many_planted_display_names_do_not_stop_a_session() {
    let home = Home::new();
    let runtime = home.dir("run");
    std::fs::write(runtime.join("wayland-0"), "").unwrap();
    for i in 0..300 {
        std::fs::write(runtime.join(format!("wayland-!{i}")), "").unwrap();
    }
    std::fs::write(runtime.join("own"), "").unwrap();
    let found = display_sockets(Some(&runtime), None, Some("own")).unwrap();
    assert!(found.len() < MAX_VAULT_FENCE_PATHS / 2, "{}", found.len());
    for name in ["wayland-0", "own"] {
        assert!(found.contains(&runtime.join(name)), "{name}");
    }
}

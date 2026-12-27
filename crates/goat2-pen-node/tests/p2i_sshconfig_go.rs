//! Go versus Rust for `ssh-config`: the Go oracle's `goat2-pen ssh-config [--write|--install|--uninstall]` and the Rust
//! verb (`goat2_pen_node::dashboard::verbs::ssh_config`, which `goat2-pen-cli` calls after its flags) run on the same
//! scratch home and ssh folder, one after the other from the same starting files; exit code, stdout, stderr and every
//! file left under the ssh folder (contents, symlinks and modes) must be equal. The Rust verb is given the Go binary as
//! its own path, so the `ProxyCommand` lines compare byte for byte. Nothing touches the user's `~/.ssh`.
#![cfg(unix)]

#[path = "p2i_support.rs"]
mod p2i_support;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use goat2_pen_node::dashboard::sshconfig::{self, SshEnv, SshHost};
use goat2_pen_node::dashboard::verbs::{self, Io, SshConfigFlags};
use goat2_pen_proto::mesh::record::{self, RecordFields, TYPE_HOST_KEYS};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;
use p2i_support::{capture_home, go_pen, previous_recording, restore_home, save_recording};
use serde_json::json;

const SUITE: &str = "p2i_sshconfig";

fn normalized(outcome: Outcome, root: &Path) -> Outcome {
    let mask = |s: String| {
        s.replace(root.to_str().unwrap(), "ROOT")
            .replace(go_pen().to_str().unwrap(), "EXE")
    };
    (
        outcome.0,
        mask(outcome.1),
        mask(outcome.2),
        outcome.3.into_iter().map(|(p, s)| (p, mask(s))).collect(),
    )
}

/// What one run left: exit code, stdout, stderr, and the files under the watched folders.
type Outcome = (i32, String, String, BTreeMap<String, String>);

fn snapshot(root: &Path, dirs: &[&str]) -> BTreeMap<String, String> {
    fn walk(base: &Path, p: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(rd) = std::fs::read_dir(p) else { return };
        for e in rd.map(Result::unwrap) {
            let path = e.path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let mode = meta.permissions().mode() & 0o777;
            if meta.file_type().is_symlink() {
                out.insert(
                    rel,
                    format!("-> {}", std::fs::read_link(&path).unwrap().display()),
                );
            } else if meta.is_dir() {
                out.insert(rel.clone(), format!("dir {mode:o}"));
                walk(base, &path, out);
            } else {
                out.insert(
                    rel,
                    format!(
                        "{mode:o} {}",
                        String::from_utf8_lossy(&std::fs::read(&path).unwrap())
                    ),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    for d in dirs {
        walk(root, &root.join(d), &mut out);
    }
    out
}

/// A scenario: its name, flags, whether `GOAT2_PEN_HOME` is set, and the files it starts from.
struct Scenario {
    name: &'static str,
    flags: SshConfigFlags,
    home_env: bool,
    setup: fn(&Path),
}

fn flags(write: bool, install: bool, uninstall: bool) -> SshConfigFlags {
    SshConfigFlags {
        write,
        install,
        uninstall,
    }
}

fn reset(root: &Path) {
    for d in ["ssh", "dotfiles"] {
        let _ = std::fs::remove_dir_all(root.join(d));
    }
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn go(root: &Path, s: &Scenario, home: &Path) -> Outcome {
    let mut cmd = Command::new(go_pen());
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("GOAT2_PEN_SSH_DIR", root.join("ssh"))
        .arg("ssh-config");
    if s.home_env {
        cmd.env("GOAT2_PEN_HOME", home);
    }
    for (on, f) in [
        (s.flags.write, "--write"),
        (s.flags.install, "--install"),
        (s.flags.uninstall, "--uninstall"),
    ] {
        if on {
            cmd.arg(f);
        }
    }
    let o = cmd.output().unwrap();
    let files = snapshot(root, &["ssh", "dotfiles"]);
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
        files,
    )
}

fn rust(root: &Path, s: &Scenario, home: &Path) -> Outcome {
    let ssh = root.join("ssh").to_str().unwrap().to_owned();
    let env = SshEnv {
        channel: ChannelTag::Release,
        known_hosts: format!("{ssh}/known_hosts"),
        dir: ssh,
        home_env: if s.home_env {
            home.to_str().unwrap().to_owned()
        } else {
            String::new()
        },
        exe: String::new(),
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let home = home.to_path_buf();
    let open = move || {
        Home::open_dir_with(ChannelTag::Release, &home, Some(root)).map_err(|e| e.to_string())
    };
    let exe = go_pen().to_str().unwrap().to_owned();
    let code = verbs::ssh_config(
        s.flags,
        &env,
        Ok(exe),
        &open,
        &mut Io {
            out: &mut out,
            err: &mut err,
        },
    );
    let files = snapshot(root, &["ssh", "dotfiles"]);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
        files,
    )
}

/// A home with a founded mesh whose member published a host key and an ssh login.
fn founded(dir: &Path, root: &Path) {
    let home = Home::open_dir_with(ChannelTag::Release, dir, Some(root)).unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut mf = MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "studio",
        1_700_000_000_000,
    )
    .unwrap();
    let fields = RecordFields {
        keys: Some(vec!["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKey".into()]),
        user: "ubuntu".into(),
        ..RecordFields::default()
    };
    mf.set
        .append(&id, TYPE_HOST_KEYS, 1_700_000_000_001, &fields)
        .unwrap();
    mf.save(&home).unwrap();
}

#[test]
fn ssh_config_prints_writes_installs_and_uninstalls_as_go_does() {
    let tmp = tempfile::Builder::new()
        .prefix("p2i-ssh-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let meshed = root.join("pen");
    let default_home = root.join(".goat2/pen");
    if let Some(seed) = previous_recording(SUITE) {
        restore_home(&meshed, &seed["home"]);
        restore_home(&default_home, &seed["defaultHome"]);
    } else {
        founded(&meshed, &root);
        founded(&default_home, &root);
    }
    let mut recording =
        json!({"home": capture_home(&meshed), "defaultHome": capture_home(&default_home)});
    let mut answers = Vec::new();
    let empty = root.join("empty");
    let scenarios = [
        Scenario {
            name: "print",
            flags: flags(false, false, false),
            home_env: true,
            setup: |_| {},
        },
        Scenario {
            name: "print, default home",
            flags: flags(false, false, false),
            home_env: false,
            setup: |_| {},
        },
        Scenario {
            name: "write",
            flags: flags(true, false, false),
            home_env: true,
            setup: |_| {},
        },
        Scenario {
            name: "install, no config",
            flags: flags(false, true, false),
            home_env: true,
            setup: |_| {},
        },
        Scenario {
            name: "install below v1, replacing an older include",
            flags: flags(false, true, false),
            home_env: true,
            setup: |r| {
                let ssh = r.join("ssh");
                let s = ssh.to_str().unwrap();
                write(
                    &ssh.join("config"),
                    &format!(
                        "Include \"{s}/pen/config\"\nHost a\n    User b\nInclude {s}/goat2-pen/config\nHost *\n"
                    ),
                );
                std::fs::set_permissions(
                    ssh.join("config"),
                    std::fs::Permissions::from_mode(0o644),
                )
                .unwrap();
            },
        },
        Scenario {
            name: "install again",
            flags: flags(false, true, false),
            home_env: true,
            setup: |r| {
                let s = r.join("ssh");
                let s = s.to_str().unwrap();
                write(
                    &r.join("ssh/config"),
                    &format!("Include \"{s}/goat2-pen/config\"\nHost x\n"),
                );
            },
        },
        Scenario {
            name: "install through a symlink",
            flags: flags(false, true, false),
            home_env: true,
            setup: |r| {
                write(&r.join("dotfiles/ssh_config"), "Host y\n");
                std::fs::create_dir_all(r.join("ssh")).unwrap();
                std::os::unix::fs::symlink(r.join("dotfiles/ssh_config"), r.join("ssh/config"))
                    .unwrap();
            },
        },
        Scenario {
            name: "uninstall",
            flags: flags(false, false, true),
            home_env: true,
            setup: |r| {
                let s = r.join("ssh");
                let s = s.to_str().unwrap();
                write(
                    &r.join("ssh/config"),
                    &format!("Host a\nInclude \"{s}/goat2-pen/config\"\nHost b\n"),
                );
                write(&r.join("ssh/goat2-pen/config"), "# old\n");
                write(&r.join("ssh/known_hosts"), "kept\n");
            },
        },
        Scenario {
            name: "uninstall, nothing there",
            flags: flags(false, false, true),
            home_env: true,
            setup: |_| {},
        },
    ];
    let mut compared = 0;
    for s in &scenarios {
        let home = if s.home_env { &meshed } else { &default_home };
        reset(&root);
        (s.setup)(&root);
        let g = go(&root, s, home);
        reset(&root);
        (s.setup)(&root);
        let r = rust(&root, s, home);
        assert_eq!(r, g, "{}", s.name);
        assert_eq!(g.0, 0, "{}: {}", s.name, g.2);
        answers.push(json!([s.name, normalized(g, &root)]));
        compared += 1;
    }
    assert_eq!(compared, scenarios.len());
    // what was compared: the member's two blocks and the fallback, and an install that kept a backup
    reset(&root);
    let printed = go(&root, &scenarios[0], &meshed).1;
    assert!(
        printed.contains("Host goat2-pen-studio\n    User ubuntu\n"),
        "{printed}"
    );
    assert!(printed.contains(" --node "), "{printed}");
    assert!(printed.contains("Host goat2-pen-* \"!*'*\"\n"), "{printed}");
    assert!(
        printed.contains(&format!("env GOAT2_PEN_HOME='{}' ", meshed.display())),
        "{printed}"
    );
    reset(&root);
    (scenarios[4].setup)(&root);
    let installed = go(&root, &scenarios[4], &meshed);
    assert!(
        installed.1.contains("previous config kept in"),
        "{}",
        installed.1
    );

    // no mesh yet: the fallback block alone; a mesh file that does not load is an error, not an empty mesh
    let s = Scenario {
        name: "print, no mesh",
        flags: flags(false, false, false),
        home_env: true,
        setup: |_| {},
    };
    reset(&root);
    let (g, r) = (go(&root, &s, &empty), rust(&root, &s, &empty));
    assert_eq!(r, g);
    assert_eq!(g.1.matches("Host ").count(), 1, "{}", g.1);
    answers.push(json!([s.name, normalized(g, &root)]));
    std::fs::write(empty.join("mesh.json"), "{").unwrap();
    let s = Scenario {
        name: "write, broken mesh",
        flags: flags(true, false, false),
        home_env: true,
        setup: |_| {},
    };
    reset(&root);
    let (g, r) = (go(&root, &s, &empty), rust(&root, &s, &empty));
    assert_eq!(
        (r.0, &r.1, &r.3),
        (g.0, &g.1, &g.3),
        "Go: {} Rust: {}",
        g.2,
        r.2
    );
    assert_eq!(g.0, 1);
    assert!(
        r.2.starts_with("pen: ") && g.2.starts_with("pen: "),
        "{} / {}",
        r.2,
        g.2
    );
    answers.push(json!([s.name, normalized(g, &root)]));
    recording["scenarios"] = json!(answers);
    save_recording(SUITE, &recording);
}

#[test]
fn the_config_text_is_channel_aware_and_leaves_reuse_out_when_the_socket_path_would_not_fit() {
    let hosts = [SshHost {
        name: "sbx".into(),
        ..SshHost::default()
    }];
    let dev = sshconfig::config_text(
        ChannelTag::Dev,
        "'/bin/pen' pipe",
        "/k/known_hosts",
        "/k",
        &hosts,
    );
    assert!(
        dev.starts_with("# Written by goat2-pen ssh-config."),
        "{dev}"
    );
    assert!(dev.contains("Host goat2-dev-pen-sbx\n"), "{dev}");
    assert!(dev.contains("Host goat2-dev-pen-* \"!*'*\"\n"), "{dev}");
    assert!(dev.contains("    ControlPath \"/k/cm-%C\"\n"), "{dev}");
    let long = "/k".to_owned() + &"x".repeat(60);
    let text = sshconfig::config_text(
        ChannelTag::Release,
        "'/bin/pen' pipe",
        "/k/known_hosts",
        &long,
        &hosts,
    );
    assert!(!text.contains("ControlMaster"), "{text}");
    let quoted = sshconfig::config_text(
        ChannelTag::Release,
        "'/a b/it'\\''s/pen' pipe",
        "/k 100%/known_hosts",
        "/k 100%",
        &[],
    );
    assert_eq!(
        quoted,
        "# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\nHost goat2-pen-* \"!*'*\"\n    ProxyCommand '/a b/it'\\''s/pen' pipe '%n' 22\n    UserKnownHostsFile \"/k 100%%/known_hosts\"\n    StrictHostKeyChecking yes\n    ControlMaster auto\n    ControlPath \"/k 100%%/cm-%C\"\n    ControlPersist 10m\n"
    );
    assert_eq!(sshconfig::quote_arg(r#"C:\a b\"x\"#), r#""C:\a b\\\"x\\""#);
    let _: PathBuf = PathBuf::new();
}

/// Rust-only hardening: an existing backup that is a symlink is replaced by a new private file, never written
/// through (Go's os.WriteFile follows it).
#[test]
fn install_replaces_a_symlinked_backup_instead_of_writing_through_it() {
    let tmp = tempfile::Builder::new()
        .prefix("p2i-bak-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let ssh = root.join("ssh");
    write(&ssh.join("config"), "Host a\n");
    write(&root.join("elsewhere"), "precious\n");
    std::os::unix::fs::symlink(root.join("elsewhere"), ssh.join("config.goat2-pen-backup"))
        .unwrap();
    let s = ssh.to_str().unwrap().to_owned();
    let env = SshEnv {
        channel: ChannelTag::Release,
        known_hosts: format!("{s}/known_hosts"),
        dir: s,
        home_env: String::new(),
        exe: "/bin/pen".into(),
    };
    let backup = sshconfig::install_include(&env).unwrap();
    assert_eq!(backup, format!("{}/config.goat2-pen-backup", ssh.display()));
    assert_eq!(
        std::fs::read_to_string(root.join("elsewhere")).unwrap(),
        "precious\n"
    );
    let meta = std::fs::symlink_metadata(&backup).unwrap();
    assert!(
        meta.file_type().is_file(),
        "the backup is a file of its own now"
    );
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), "Host a\n");
}

/// A folder name that is not UTF-8 is refused, never read as unset (which would send the edits to ~/.ssh).
#[test]
fn non_utf8_folders_are_refused_before_anything_is_written() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;
    let bad = OsString::from_vec(b"/tmp/\xffssh".to_vec());
    let home = Some(PathBuf::from("/home/u"));
    let var = |k: &str| (k == "GOAT2_PEN_SSH_DIR").then(|| bad.clone());
    assert_eq!(
        SshEnv::paths_from(ChannelTag::Release, &var, home.clone()),
        Err("GOAT2_PEN_SSH_DIR is not valid UTF-8; this ssh config cannot name it".into())
    );
    let var = |k: &str| (k == "GOAT2_DEV_PEN_HOME").then(|| bad.clone());
    assert!(SshEnv::paths_from(ChannelTag::Dev, &var, home.clone()).is_err());
    assert!(
        SshEnv::paths_from(
            ChannelTag::Release,
            &|_| None,
            Some(PathBuf::from(bad.clone()))
        )
        .is_err()
    );
    let ok = SshEnv::paths_from(ChannelTag::Dev, &|_| None, home).unwrap();
    assert_eq!(
        (ok.dir.as_str(), ok.known_hosts.as_str()),
        ("/home/u/.ssh", "/home/u/.ssh/goat2-dev-pen/known_hosts")
    );
}

/// Go's SSHFilesFor and RunSSHConfig (P0 2026-12-22): only the user's own node, or GOAT2_PEN_SSH_DIR, puts the daemon's
/// files in ~/.ssh. A person's ssh-config may still point ~/.ssh at a lasting node elsewhere (its known_hosts is that
/// node's own), never at a temporary one.
#[test]
fn only_the_users_own_node_keeps_its_ssh_files_in_the_users_folder() {
    let home = Some(PathBuf::from("/home/u"));
    for (ch, var_name, default, known) in [
        (
            ChannelTag::Release,
            "GOAT2_PEN_HOME",
            "/home/u/.goat2/pen",
            "/home/u/.ssh/goat2-pen/known_hosts",
        ),
        (
            ChannelTag::Dev,
            "GOAT2_DEV_PEN_HOME",
            "/home/u/.goat2-dev/pen",
            "/home/u/.ssh/goat2-dev-pen/known_hosts",
        ),
    ] {
        let at = |state: &'static str| move |k: &str| (k == var_name).then(|| state.into());
        let env = SshEnv::paths_from(ch, &at(default), home.clone()).unwrap();
        assert_eq!(
            (env.dir.as_str(), env.known_hosts.as_str()),
            ("/home/u/.ssh", known)
        );
        for state in ["/tmp/t/pen", "/srv/data/pen", "/home/u/scratch/pen"] {
            let env = SshEnv::paths_from(ch, &at(state), home.clone()).unwrap();
            assert_eq!(
                (env.dir, env.known_hosts),
                (format!("{state}/ssh"), format!("{state}/ssh/known_hosts"))
            );
        }
        let (env, state) =
            SshEnv::for_command_from(ch, true, &at("/srv/data/pen"), home.clone()).unwrap();
        assert_eq!(
            (env.dir.as_str(), env.known_hosts.as_str()),
            ("/home/u/.ssh", "/srv/data/pen/ssh/known_hosts")
        );
        assert_eq!(state.as_deref(), Some("/srv/data/pen"));
        assert!(SshEnv::for_command_from(ch, true, &at("/tmp/t/pen"), home.clone()).is_err());
        assert!(SshEnv::for_command_from(ch, false, &at("/tmp/t/pen"), home.clone()).is_ok());
    }
}

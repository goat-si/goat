//! Every path is under a scratch home. [apply] itself takes the update lock of the real account, so it is driven only by
//! the goat2-host integration test (tests/uninstall_keepalive.rs), which runs the binaries with a scratch HOME.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::*;
use crate::config::HostOwner;
use crate::host_process::{HostJson, process_identity, write_host_json};

struct NoExtra;
impl Extra for NoExtra {
    fn plan(&self, _: &Request, _: &mut Plan) {}
    fn apply(&self, _: &Request, _: &mut Report) {}
}

struct Account {
    home: tempfile::TempDir,
}

impl Account {
    fn new() -> Self {
        let a = Self {
            home: tempfile::tempdir().unwrap(),
        };
        for version in ["v1", "v2"] {
            let dir = a.prefix().join("versions").join(version);
            std::fs::create_dir_all(&dir).unwrap();
            for name in ["goat2-host", "goat2", "goat2-pen"] {
                std::fs::write(dir.join(name), "x").unwrap();
            }
        }
        std::fs::create_dir_all(a.bin()).unwrap();
        a
    }
    fn home(&self) -> &Path {
        self.home.path()
    }
    fn prefix(&self) -> PathBuf {
        self.home().join(".local/share/goat2-host")
    }
    fn bin(&self) -> PathBuf {
        self.home().join(".local/bin")
    }
    fn link(&self, name: &str, target: impl AsRef<Path>) -> PathBuf {
        let path = self.bin().join(name);
        symlink(target, &path).unwrap();
        path
    }
    fn install_launchers(&self) {
        for name in ["goat2-host", "goat2"] {
            self.link(name, self.prefix().join("versions/v2").join(name));
        }
    }
    /// A data folder as a host leaves it.
    fn data(&self, name: &str) -> PathBuf {
        let dir = self.home().join(name);
        std::fs::create_dir_all(dir.join("threads")).unwrap();
        for file in ["store.lock", "generation"] {
            std::fs::write(dir.join(file), "1\n").unwrap();
        }
        dir
    }
    fn unit(&self, name: &str, text: &str) -> PathBuf {
        let dir = self.home().join(".config/systemd/user");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
    fn request(&self, data: &str, purge_data: bool) -> Request {
        Request {
            data_dir: self.home().join(data),
            home: self.home().to_path_buf(),
            prefix: self.prefix(),
            keepalive_prefixes: vec![self.prefix()],
            bin: self.bin(),
            app: None,
            purge_data,
        }
    }
    /// An unpacked Linux desktop app and the path of its CLI.
    fn desktop(&self, name: &str, exe: &str) -> (PathBuf, PathBuf) {
        let app = self.home().join(name);
        let cli = app.join("resources/bin/goat2");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(app.join(exe), "x").unwrap();
        std::fs::write(&cli, "x").unwrap();
        (std::fs::canonicalize(&app).unwrap(), cli)
    }
}

/// Every path under `dir` with what it is.
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let meta = std::fs::symlink_metadata(entry.path()).unwrap();
        out.push(format!("{} {}", entry.path().display(), meta.len()));
        if meta.is_dir() {
            out.extend(tree(&entry.path()));
        }
    }
    out.sort();
    out
}

fn paths(entries: &[Entry], kind: Kind) -> Vec<PathBuf> {
    entries
        .iter()
        .filter(|e| e.kind == kind)
        .filter_map(|e| e.path.clone())
        .collect()
}

fn detail_of<'a>(entries: &'a [Entry], path: &Path) -> &'a str {
    entries
        .iter()
        .find(|e| e.path.as_deref() == Some(path))
        .map_or("", |e| e.detail.as_str())
}

#[test]
fn a_plan_lists_the_install_keeps_the_data_and_changes_nothing() {
    let a = Account::new();
    a.install_launchers();
    let data = a.data(".goat2");
    let before = tree(a.home());
    let plan = plan(&a.request(".goat2", false), &NoExtra);
    assert_eq!(tree(a.home()), before);
    assert_eq!(plan.blockers, Vec::<String>::new());
    assert_eq!(
        paths(&plan.remove, Kind::Launcher),
        [a.bin().join("goat2-host"), a.bin().join("goat2")]
    );
    assert_eq!(paths(&plan.remove, Kind::Version).len(), 2);
    assert_eq!(paths(&plan.kept, Kind::Data), [data]);
    assert!(paths(&plan.remove, Kind::Data).is_empty());
}

#[test]
fn launchers_and_files_of_others_are_skipped_with_the_reason() {
    let a = Account::new();
    a.data(".goat2");
    let app = a.home().join("app/goat2");
    std::fs::create_dir_all(app.parent().unwrap()).unwrap();
    std::fs::write(&app, "x").unwrap();
    let app_link = a.link("goat2", &app);
    let own_file = a.bin().join("goat2-host");
    std::fs::write(&own_file, "x").unwrap();
    // A launcher whose version is gone is still this install's; one that climbs out of versions is not.
    let dangling = a.link("goat2-pen", a.prefix().join("versions/v0/goat2-pen"));
    let climbing = a.link(
        "goat2-pen-rust",
        a.prefix().join("versions/../../elsewhere/goat2-pen-rust"),
    );
    let notes = a.prefix().join("notes.txt");
    std::fs::write(&notes, "mine").unwrap();
    std::fs::create_dir_all(a.prefix().join("versions/empty")).unwrap();
    let request = a.request(".goat2", false);
    let found = plan(&request, &NoExtra);
    assert_eq!(
        paths(&found.remove, Kind::Launcher),
        std::slice::from_ref(&dangling)
    );
    for path in [&app_link, &own_file, &climbing, &notes] {
        assert!(!detail_of(&found.skipped, path).is_empty(), "{path:?}");
    }

    let mut report = Report::default();
    install::apply(&request, &[], &mut report);
    assert!(report.failed.is_empty(), "{report:?}");
    assert!(std::fs::symlink_metadata(&dangling).is_err());
    for path in [&app_link, &own_file, &climbing] {
        assert!(std::fs::symlink_metadata(path).is_ok(), "{path:?}");
    }
    assert!(notes.exists(), "a file GOAT does not know stays");
    assert!(a.prefix().join("versions/empty").exists());
    assert!(!a.prefix().join("versions/v1").exists());
}

#[test]
fn the_desktop_apps_goat2_link_goes_with_its_own_app_only() {
    let a = Account::new();
    a.data(".goat2");
    // Another data folder holds the server install; the desktop's link is no part of that.
    a.link("goat2-host", a.prefix().join("versions/v2/goat2-host"));
    a.unit(
        "goat2-host-0123abcd.service",
        "ExecStart=%h/.local/bin/goat2-host serve",
    );
    let users = |request: &Request| users::other_users(request);
    let (nightly, cli) = a.desktop("nightly", "goat2-desktop-nightly");
    let (release, _) = a.desktop("release", "goat2-desktop");
    let link = a.link("goat2", &cli);
    let request = |app: Option<&PathBuf>| Request {
        app: app.cloned(),
        ..a.request(".goat2", false)
    };
    // Run from the server's CLI or from another app: the link stays, and the answer says whose it is.
    for other in [None, Some(&release)] {
        let request = request(other);
        let found = plan(&request, &NoExtra);
        assert!(paths(&found.remove, Kind::Launcher).is_empty(), "{found:?}");
        let why = detail_of(&found.skipped, &link);
        assert!(why.contains(&nightly.display().to_string()), "{why}");
        install::apply(&request, &users(&request), &mut Report::default());
        assert!(std::fs::symlink_metadata(&link).is_ok());
    }
    let own = request(Some(&nightly));
    let found = plan(&own, &NoExtra);
    assert_eq!(
        paths(&found.remove, Kind::Launcher),
        std::slice::from_ref(&link)
    );
    let mut report = Report::default();
    install::apply(&own, &users(&own), &mut report);
    assert_eq!(
        paths(&report.removed, Kind::Launcher),
        std::slice::from_ref(&link)
    );
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert!(cli.exists() && a.prefix().join("versions/v1").exists());

    // The app folder was deleted: whoever uninstalls takes the dead link along.
    a.link("goat2", &cli);
    std::fs::remove_dir_all(&nightly).unwrap();
    install::apply(&request(None), &users(&own), &mut Report::default());
    assert!(std::fs::symlink_metadata(&link).is_err());
}

#[test]
fn only_a_desktop_apps_own_cli_counts_as_one() {
    let a = Account::new();
    a.data(".goat2");
    let (app, cli) = a.desktop("app", "goat2-desktop");
    let host = app.join("resources/bin/goat2-host");
    std::fs::write(&host, "x").unwrap();
    let (_, lookalike) = a.desktop("lookalike", "readme");
    let request = Request {
        app: Some(app.clone()),
        ..a.request(".goat2", false)
    };
    // A link of another name, a folder that only looks alike, and dead links to anything else are not the app's.
    let host_link = a.link("goat2-host", &host);
    for target in [
        lookalike,
        PathBuf::from("/mnt/usb/goat2"),
        a.home().join("gone/../x/resources/bin/goat2"),
    ] {
        let link = a.link("goat2", &target);
        let found = plan(&request, &NoExtra);
        assert!(
            paths(&found.remove, Kind::Launcher).is_empty(),
            "{target:?}"
        );
        assert!(!detail_of(&found.skipped, &link).is_empty(), "{target:?}");
        std::fs::remove_file(&link).unwrap();
    }
    let relative = a.link("goat2", "../../app/resources/bin/goat2");
    assert_eq!(
        paths(&plan(&request, &NoExtra).remove, Kind::Launcher),
        [relative]
    );
    assert!(host_link.exists() && cli.exists());
}

#[test]
fn an_install_another_data_folder_uses_stays_whole() {
    let a = Account::new();
    a.install_launchers();
    a.data(".goat2");
    for text in [
        format!(
            "ExecStart=\"{}/versions/v1/goat2-host\" serve",
            a.prefix().display()
        ),
        "ExecStart=%h/.local/bin/goat2-host serve".to_owned(),
    ] {
        let unit = a.unit("goat2-host-0123abcd.service", &text);
        let request = a.request(".goat2", false);
        let found = plan(&request, &NoExtra);
        assert!(paths(&found.remove, Kind::Version).is_empty(), "{text}");
        assert!(paths(&found.remove, Kind::Launcher).is_empty(), "{text}");
        let why = detail_of(&found.skipped, &a.prefix().join("versions/v1"));
        assert!(why.contains(&unit.display().to_string()), "{why}");
        let before = tree(a.home());
        let mut report = Report::default();
        install::apply(&request, &users::other_users(&request), &mut report);
        assert_eq!(tree(a.home()), before);
        assert!(report.removed.is_empty());
    }
    // A service that starts another install does not hold this one.
    a.unit(
        "goat2-host-0123abcd.service",
        "ExecStart=/opt/goat2-host serve",
    );
    assert!(users::other_users(&a.request(".goat2", false)).is_empty());
}

#[test]
fn the_folders_own_services_are_its_own_and_a_foreign_unit_is_skipped() {
    let a = Account::new();
    a.install_launchers();
    a.data(".goat2");
    let pen = a.unit(
        "goat2-pen.service",
        &format!(
            "ExecStart=\"{}/versions/v2/goat2-pen\" up",
            a.prefix().display()
        ),
    );
    let found = plan(&a.request(".goat2", false), &NoExtra);
    assert_eq!(
        paths(&found.remove, Kind::PenService),
        std::slice::from_ref(&pen)
    );
    assert_eq!(paths(&found.remove, Kind::Version).len(), 2);
    // To any other data folder the same Pen service is someone else's.
    a.data(".goat2-release");
    let other = plan(&a.request(".goat2-release", false), &NoExtra);
    assert!(paths(&other.remove, Kind::PenService).is_empty());
    assert!(paths(&other.remove, Kind::Version).is_empty());

    std::fs::remove_file(&pen).unwrap();
    let data = a.data("d");
    let name = &format!("{}.service", crate::service::unit_base(&data));
    let unit = a.unit(name, "ExecStart=/opt/mine");
    let found = plan(&a.request("d", false), &NoExtra);
    assert_eq!(paths(&found.skipped, Kind::Service), [unit]);
    assert!(paths(&found.remove, Kind::Service).is_empty());
}

#[test]
fn a_young_installer_folder_stays_and_old_leftovers_go() {
    let a = Account::new();
    a.data(".goat2");
    let versions = a.prefix().join("versions");
    let (young, old) = (
        versions.join(".install.aaaa"),
        versions.join(".install.bbbb"),
    );
    for dir in [&young, &old] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::File::open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
        .unwrap();
    std::fs::write(a.prefix().join("host.log"), "x").unwrap();
    let mut report = Report::default();
    install::apply(&a.request(".goat2", false), &[], &mut report);
    assert!(young.exists() && !old.exists());
    assert!(!a.prefix().join("host.log").exists());

    std::fs::remove_dir(&young).unwrap();
    install::apply(&a.request(".goat2", false), &[], &mut Report::default());
    assert!(!a.prefix().exists(), "an empty install folder goes");
}

fn record(data: &Path, pid: u32, owner: HostOwner) {
    let record = HostJson {
        pid,
        owner,
        identity: process_identity(pid),
        data_dir: data.to_string_lossy().into_owned(),
        ..serde_json::from_value(serde_json::json!({
            "pid": pid, "pgid": 0, "port": 1, "generation": 1,
        }))
        .unwrap()
    };
    write_host_json(&data.join("host.json"), &record).unwrap();
}

#[test]
fn a_running_app_and_a_command_inside_the_host_block_a_real_run() {
    let a = Account::new();
    let data = a.data(".goat2");
    record(&data, std::process::id(), HostOwner::App);
    let found = plan(&a.request(".goat2", false), &NoExtra);
    assert!(
        found.blockers.iter().any(|b| b.contains("quit the app")),
        "{found:?}"
    );
    // SAFETY: getppid has no preconditions.
    let parent = u32::try_from(unsafe { libc::getppid() }).unwrap();
    record(&data, parent, HostOwner::Service);
    let found = plan(&a.request(".goat2", false), &NoExtra);
    assert_eq!(found.blockers.len(), 1, "{found:?}");
    assert!(found.blockers[0].contains("inside the GOAT host"));
}

#[test]
fn a_purge_refuses_whatever_may_hold_more_than_goats_data() {
    let a = Account::new();
    let blocker = |data: &str| {
        let found = plan(&a.request(data, true), &NoExtra);
        assert_eq!(
            paths(&found.remove, Kind::Data).is_empty(),
            !found.blockers.is_empty()
        );
        found.blockers.join("\n")
    };
    std::fs::create_dir_all(a.home().join("projects/app")).unwrap();
    assert!(blocker("projects").contains("does not look like"));
    // A host that once ran there does not make a person's folder GOAT's.
    a.data("projects");
    assert!(
        blocker("projects").contains("(app)"),
        "{}",
        blocker("projects")
    );
    a.data("custom");
    assert_eq!(blocker("custom"), "");
    a.data("custom/worktrees");
    assert!(blocker("custom").contains("worktrees"));
    let own = a.data(".goat2");
    assert_eq!(blocker(".goat2"), "");
    std::fs::create_dir_all(own.join(".git")).unwrap();
    assert!(blocker(".goat2").contains(".git"));
    symlink(a.home().join("custom"), a.home().join("link")).unwrap();
    assert!(blocker("link").contains("is a link"));
    assert!(!blocker("").is_empty(), "the home folder is never purged");
}

#[test]
fn a_purge_accepts_the_shell_cache_and_only_its_exact_temporary_names() {
    let a = Account::new();
    let data = a.data("custom");
    let request = a.request("custom", true);
    let nonce = "0123456789abcdef0123456789abcdef";
    std::fs::write(data.join("shell-env-cache.json"), "{}").unwrap();
    std::fs::write(data.join(format!("shell-env-cache.json.tmp.{nonce}")), "").unwrap();
    let mut report = Report::default();
    data::apply(&request, &[], &mut report);
    assert!(!data.exists(), "{report:?}");

    for name in [
        "shell-env-cache.json-wal".to_owned(),
        format!("shell-env-cache.json.tmp.{}", &nonce[..31]),
        format!("shell-env-cache.json.tmp.{nonce}0"),
        format!("shell-env-cache.json.tmp.{}", nonce.to_ascii_uppercase()),
        format!("shell-env-cache.json.tmp.{}g", &nonce[..31]),
        format!("shell-env-cache.json.tmp.{nonce}-wal"),
        format!("other-shell-env-cache.json.tmp.{nonce}"),
    ] {
        let file = a.data("custom").join(&name);
        std::fs::write(&file, "mine").unwrap();
        let found = plan(&request, &NoExtra);
        assert!(
            found.blockers.iter().any(|b| b.contains(&name)),
            "{found:?}"
        );
        assert!(paths(&found.remove, Kind::Data).is_empty());
        std::fs::remove_file(file).unwrap();
    }
}

/// The lazy MCP cache key, secrets delivered as files and the appearance settings: each folder is there only once its
/// feature was used, so a data folder from a short test run has none of them.
#[test]
fn a_purge_takes_the_folders_a_host_makes_on_first_use() {
    let a = Account::new();
    let request = a.request("custom", true);
    let with = |files: &[&str]| {
        let data = a.data("custom");
        for file in files {
            let path = data.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        data
    };
    for files in [
        &["keys/mcp-lazy.key", "keys/.mcp-lazy.key.7.a1.tmp"][..],
        &["secret-files/thr_a/0123"],
        &["goat2-decommission-cc-11-42-a1.go"],
        &[
            "settings/client.json",
            "settings/client.initialized",
            "settings/.client.json.7.0123456789ab4def8123456789abcdef.tmp",
            "settings/theme-backgrounds/a.png",
        ],
        &[
            "apps/apps.sqlite-wal",
            "apps/assets/a",
            "apps/kv/a",
            "apps/run/a",
        ],
        &[
            "project-servers.sqlite-wal",
            "usage-ledger-cursor.sqlite3-journal",
        ],
    ] {
        let data = with(files);
        let blockers = plan(&request, &NoExtra).blockers;
        assert!(blockers.is_empty(), "{files:?}: {blockers:?}");
        let mut report = Report::default();
        data::apply(&request, &[], &mut report);
        assert!(report.failed.is_empty(), "{files:?}: {report:?}");
        assert!(!data.exists(), "{files:?}");
    }
    // A person's own files under the same or a similar name stay, whatever GOAT keeps beside them.
    for (files, named) in [
        (&["keys/mcp-lazy.key", "keys/id_ed25519"][..], "(keys)"),
        (&["settings/client.json", "settings/mine"], "(settings)"),
        (&["keys"], "(keys)"),
        (&["apps/apps.sqlite", "apps/mine/a"], "(apps)"),
        (&["secret-files-mine/x"], "(secret-files-mine)"),
        (&["apps-wal/a", "logs-journal"], "(apps-wal, logs-journal)"),
        (&["apps/.run.notes.tmp"], "(apps)"),
        (&["keys/.mcp-lazy.key.0.a1.tmp"], "(keys)"),
        (&["keys/.mcp-lazy.key.7.0a1.tmp"], "(keys)"),
        (&["keys/.mcp-lazy.key.7.a1.tmp/id_ed25519"], "(keys)"),
        (&["settings/.client.json.notes.tmp"], "(settings)"),
        (
            &["settings/.client.json.7.0123456789abcdef0123456789abcdef.tmp"],
            "(settings)",
        ),
    ] {
        let data = with(files);
        let blockers = plan(&request, &NoExtra).blockers;
        assert!(blockers[0].contains(named), "{files:?}: {blockers:?}");
        let mut report = Report::default();
        data::apply(&request, &[], &mut report);
        assert_eq!(report.failed.len(), 1, "{files:?}: {report:?}");
        assert!(data.join(files[0]).exists(), "{files:?}");
        std::fs::remove_dir_all(data).unwrap();
    }
    // Nor does one that cannot be looked into (root can look into every folder).
    use std::os::unix::fs::PermissionsExt;
    let keys = with(&["keys/id_ed25519"]).join("keys");
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o000)).unwrap();
    let blockers = plan(&request, &NoExtra).blockers;
    std::fs::set_permissions(&keys, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(blockers[0].contains("(keys)"), "{blockers:?}");
}

#[test]
fn a_purge_keeps_what_every_data_folder_shares_while_another_exists() {
    let a = Account::new();
    let data = a.data(".goat2");
    for shared in ["workspace-leases", "update-locks"] {
        std::fs::create_dir_all(data.join(shared)).unwrap();
        std::fs::write(data.join(shared).join("x"), "x").unwrap();
    }
    a.data(".goat2-dev");
    let request = a.request(".goat2", true);
    let mut report = Report::default();
    data::apply(&request, &[], &mut report);
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(
        paths(&report.removed, Kind::Data),
        std::slice::from_ref(&data)
    );
    assert_eq!(paths(&report.kept, Kind::Data).len(), 2);
    let left: Vec<String> = tree(&data);
    assert_eq!(left.len(), 4, "{left:?}");

    // A live server of a data folder nobody can name holds its lease lock.
    std::fs::remove_dir_all(a.home().join(".goat2-dev")).unwrap();
    a.data(".goat2");
    let holder = std::fs::File::create(data.join("workspace-leases/a.holder")).unwrap();
    holder.lock().unwrap();
    data::apply(&request, &[], &mut Report::default());
    assert!(data.join("workspace-leases/a.holder").exists());
    // Dropping the file is not enough: a program that another test starts right now holds a copy of it for a moment.
    holder.unlock().unwrap();

    a.data(".goat2");
    data::apply(&request, &[], &mut Report::default());
    assert!(!data.exists(), "alone, the whole folder goes");
}

#[test]
fn a_purge_never_deletes_the_folder_of_a_pen_node_that_stays() {
    let a = Account::new();
    let data = a.data("data");
    std::fs::create_dir_all(data.join("pen")).unwrap();
    let node = std::fs::File::create(data.join("pen/daemon.lock")).unwrap();
    node.lock().unwrap();
    // Nothing answers and no service of this install starts it, so the uninstall would not stop it.
    let plan_now = |purge| plan(&a.request("data", purge), &NoExtra);
    let blocked = plan_now(true).blockers;
    assert!(
        blocked.iter().any(|b| b.contains("Pen 2 node")),
        "{blocked:?}"
    );
    assert!(data::pen_lock(&data, std::time::Duration::ZERO).is_err());
    assert_eq!(plan_now(false).blockers, Vec::<String>::new());
    node.unlock().unwrap();
    assert_eq!(plan_now(true).blockers, Vec::<String>::new());
}

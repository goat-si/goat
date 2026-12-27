use super::*;

mod delta_tests;
mod pq_stage_tests;
mod release_tests;
use std::io::Write;

fn archive(path: &Path, malicious: bool) {
    let source = path.parent().unwrap().join("archive-input");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("goat2-host"),
        b"#!/bin/sh\necho '{\"version\":\"1\"}'\n",
    )
    .unwrap();
    let pieces = write_server_pieces(&source);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut command = std::process::Command::new("tar");
    command.no_console_window();
    if malicious {
        fs::write(source.join("escape"), b"bad").unwrap();
        #[cfg(target_os = "linux")]
        command.arg("--transform=s@^escape$@../escape@");
        #[cfg(target_os = "macos")]
        command.args(["-s", ",^escape$,../escape,"]);
    }
    command
        .arg("-czf")
        .arg(path)
        .arg("-C")
        .arg(&source)
        .arg("goat2-host")
        .args(&pieces);
    if malicious {
        command.arg("escape");
    }
    assert!(command.status().unwrap().success());
}

/// Stubs of every piece a server archive must hold here beside goat2-host: the sidecars, and on
/// Linux every required entry (release-types.ts requiredServerArchiveEntries). Returns the
/// top-level names to archive besides goat2-host.
fn write_server_pieces(source: &Path) -> Vec<String> {
    write_test_server_pieces(source).unwrap()
}

#[test]
fn update_checksum_required_and_verified_before_unpacking() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("release.tar.gz");
    archive(&file, false);
    assert!(stage_archive(&dir.path().join("versions"), &file, None).is_err());
    assert!(
        stage_archive(&dir.path().join("versions"), &file, Some(&"0".repeat(64)))
            .unwrap_err()
            .contains("checksum mismatch")
    );
    let sum = digest(&file).unwrap();
    writeln!(
        fs::File::create(dir.path().join("SHA256SUMS")).unwrap(),
        "{sum}  release.tar.gz"
    )
    .unwrap();
    let stage = stage_archive(&dir.path().join("versions"), &file, None).unwrap();
    assert!(stage.root.join("version/goat2-host").is_file());
    assert_eq!(stage.version().unwrap(), "1");
}

/// The Linux server pieces as scripts/install-goat2-server.sh lists them (its own test keeps the
/// list equal to scripts/release/release-types.ts requiredServerArchiveEntries).
fn installer_linux_pieces() -> Vec<String> {
    let script = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-goat2-server.sh"),
    )
    .unwrap();
    let line = script
        .lines()
        .find_map(|line| line.strip_prefix("linux_server_pieces='"))
        .expect("install-goat2-server.sh lists linux_server_pieces");
    line.trim_end_matches('\'')
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// A complete server archive (every Linux piece, under one folder as the packager makes it),
/// without the pieces in `omit`. Folders get one file inside; the host reports `version`.
fn server_archive(path: &Path, version: &str, omit: &[&str]) {
    server_archive_with(path, version, omit, |_| {});
}

/// [server_archive] with `edit` applied to the archive folder before it is packed.
fn server_archive_with(path: &Path, version: &str, omit: &[&str], edit: impl Fn(&Path)) {
    let parent = path
        .parent()
        .unwrap()
        .join(format!("server-src-{}", uuid::Uuid::new_v4().simple()));
    let stem = parent.join("goat2-host-linux-x64");
    // The Linux archive is staged on the machine running the test; a macOS host also requires its own speech
    // engine library name (server_archive::required_entries), which the Linux list names libtranscribe.so.
    if cfg!(target_os = "macos") && !omit.contains(&"speech-engine/libtranscribe.so") {
        let library = stem.join("speech-engine/libtranscribe.dylib");
        fs::create_dir_all(library.parent().unwrap()).unwrap();
        fs::write(library, "#!/bin/sh\n").unwrap();
    }
    for piece in installer_linux_pieces() {
        if omit.contains(&piece.as_str()) {
            continue;
        }
        let target = stem.join(&piece);
        if let Some(dir) = piece.strip_suffix('/') {
            let file = stem.join(dir).join("pkg/index.js");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, format!("module {dir}")).unwrap();
            continue;
        }
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let body = if piece == "goat2-host" {
            format!("#!/bin/sh\necho '{{\"version\":\"{version}\"}}'\n")
        } else {
            format!("#!/bin/sh\necho {piece}\n")
        };
        fs::write(&target, body).unwrap();
        // Programs ship runnable, as in the packager's archive.
        if matches!(piece.as_str(), "hc" | "goat2-pen") {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    edit(&stem);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let status = std::process::Command::new("tar")
        .no_console_window()
        .arg("-czf")
        .arg(path)
        .arg("-C")
        .arg(&parent)
        .arg("goat2-host-linux-x64")
        .status()
        .unwrap();
    assert!(status.success());
}

fn stage_server_archive(dir: &Path, version: &str, omit: &[&str]) -> Result<Stage, String> {
    let file = dir.join(format!("server-{}.tar.gz", uuid::Uuid::new_v4().simple()));
    server_archive(&file, version, omit);
    let sum = digest(&file).unwrap();
    stage_archive(&dir.join("versions"), &file, Some(&sum))
}

/// The whole archive folder becomes the version: goat2-host finds the helpers and hc
/// beside itself (install-goat2-server.sh copies the archive root the same way). Before, the
/// updater kept only the four binaries, so an updated host lost the helpers again.
#[test]
fn update_stages_the_whole_server_archive_folder() {
    let dir = tempfile::tempdir().unwrap();
    let stage = stage_server_archive(dir.path(), "7", &[]).unwrap();
    let version = stage.root.join("version");
    for piece in installer_linux_pieces() {
        let path = match piece.strip_suffix('/') {
            Some(folder) => version.join(folder).join("pkg/index.js"),
            None => version.join(&piece),
        };
        let meta = fs::symlink_metadata(&path).unwrap_or_else(|_| panic!("staged {piece}"));
        assert!(meta.is_file(), "{piece}");
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(version.join("hc"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "a bundled program stays runnable");
    assert_eq!(stage.version().unwrap(), "7");
}

/// An older archive may contain a retired helper (the browser helper, retired in NE-3, and the
/// forge helper, retired in Forge Step 6B); switching to a new version without it leaves the old
/// version intact and does not carry its files into the active version.
#[test]
fn update_accepts_old_and_new_archives_across_helper_retirements() {
    for retired in ["browser-helper", "forge-helper"] {
        let dir = tempfile::tempdir().unwrap();
        let versions = dir.path().join("versions");
        let bin = dir.path().join("bin");
        let old_archive = dir.path().join("old.tar.gz");
        server_archive_with(&old_archive, "7", &[], |stem| {
            let helper = stem.join(retired).join("dist/main.js");
            fs::create_dir_all(helper.parent().unwrap()).unwrap();
            fs::write(helper, b"old helper").unwrap();
        });
        let old = stage_archive(
            &versions,
            &old_archive,
            Some(&digest(&old_archive).unwrap()),
        )
        .unwrap();
        let old_target = publish_version(&old, &versions, "7").unwrap();
        assert!(old_target.join(retired).join("dist/main.js").is_file());
        switch_launchers(dir.path(), &bin, &old_target).unwrap();

        let omit = [
            format!("{retired}/package.json"),
            format!("{retired}/dist/main.js"),
            format!("{retired}/node_modules/"),
        ];
        let omit: Vec<&str> = omit.iter().map(String::as_str).collect();
        let new = stage_server_archive(dir.path(), "8", &omit).unwrap();
        let new_target = publish_version(&new, &versions, "8").unwrap();
        switch_launchers(dir.path(), &bin, &new_target).unwrap();
        assert!(!new_target.join(retired).exists(), "{retired}");
        assert_eq!(
            fs::canonicalize(bin.join("goat2-host")).unwrap(),
            fs::canonicalize(new_target.join("goat2-host")).unwrap()
        );
        assert!(old_target.join(retired).join("dist/main.js").is_file());
    }
}

/// Forge Step 6B: this host no longer requires the forge helper in a server archive (an archive
/// without it is complete), and an archive that still carries the legacy stand-ins older hosts
/// require (scripts/release/server-archive-layout.ts LEGACY_FORGE_HELPER_ENTRIES) is accepted too.
#[cfg(target_os = "linux")]
#[test]
fn update_needs_no_forge_helper_and_accepts_its_legacy_stand_ins() {
    assert!(
        !installer_linux_pieces()
            .iter()
            .any(|piece| piece.starts_with("forge-helper/")),
        "install-goat2-server.sh still requires the retired forge helper"
    );
    let dir = tempfile::tempdir().unwrap();
    stage_server_archive(dir.path(), "7", &[]).expect("an archive without the forge helper");
    let with_stand_ins = dir.path().join("stand-ins.tar.gz");
    server_archive_with(&with_stand_ins, "8", &[], |stem| {
        let root = stem.join("forge-helper");
        fs::create_dir_all(root.join("dist")).unwrap();
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::write(root.join("package.json"), b"{}").unwrap();
        fs::write(root.join("node_modules/.retired"), b"retired").unwrap();
        fs::write(root.join("dist/main.js"), b"process.exit(1);").unwrap();
    });
    stage_archive(
        &dir.path().join("versions"),
        &with_stand_ins,
        Some(&digest(&with_stand_ins).unwrap()),
    )
    .expect("an archive with the legacy forge stand-ins");
}

/// An older archive may contain the retired helper; switching to a new version without it
/// leaves the old version intact and does not carry its files into the active version.
#[test]
fn update_accepts_old_and_new_archives_across_engine_helper_retirement() {
    let dir = tempfile::tempdir().unwrap();
    let versions = dir.path().join("versions");
    let bin = dir.path().join("bin");
    let old_archive = dir.path().join("old.tar.gz");
    server_archive_with(&old_archive, "7", &[], |stem| {
        let helper = stem.join("engine-helper/dist/main.js");
        fs::create_dir_all(helper.parent().unwrap()).unwrap();
        fs::write(helper, b"old helper").unwrap();
        fs::write(stem.join("engine-helper/package.json"), b"{}").unwrap();
        fs::create_dir_all(stem.join("engine-helper/node_modules")).unwrap();
        fs::write(
            stem.join("engine-helper/node_modules/old.js"),
            b"old dependency",
        )
        .unwrap();
    });
    let old = stage_archive(
        &versions,
        &old_archive,
        Some(&digest(&old_archive).unwrap()),
    )
    .unwrap();
    let old_target = publish_version(&old, &versions, "7").unwrap();
    assert!(old_target.join("engine-helper/dist/main.js").is_file());
    switch_launchers(dir.path(), &bin, &old_target).unwrap();

    let new = stage_server_archive(
        dir.path(),
        "8",
        &[
            "engine-helper/package.json",
            "engine-helper/dist/main.js",
            "engine-helper/node_modules/",
        ],
    )
    .unwrap();
    let new_target = publish_version(&new, &versions, "8").unwrap();
    switch_launchers(dir.path(), &bin, &new_target).unwrap();
    assert!(!new_target.join("engine-helper").exists());
    assert_eq!(
        fs::canonicalize(bin.join("goat2-host")).unwrap(),
        fs::canonicalize(new_target.join("goat2-host")).unwrap()
    );
    assert!(old_target.join("engine-helper/dist/main.js").is_file());
}

/// Server archives ship no Node runtime. This host neither requires the stand-in that older updaters
/// ask for (scripts/release/server-archive-layout.ts legacyNodeEntries) nor runs it when it is there.
#[test]
fn update_needs_no_node_and_never_runs_its_legacy_stand_in() {
    assert!(
        !installer_linux_pieces()
            .iter()
            .any(|piece| piece.starts_with("node/")),
        "install-goat2-server.sh still requires the retired Node"
    );
    let dir = tempfile::tempdir().unwrap();
    let without = stage_server_archive(dir.path(), "7", &[]).expect("an archive without Node");
    assert!(!without.root.join("version/node").exists());

    let ran = dir.path().join("stand-in-ran");
    let file = dir.path().join("stand-in.tar.gz");
    server_archive_with(&file, "8", &[], |stem| {
        use std::os::unix::fs::PermissionsExt;
        let node = stem.join("node/bin/node");
        fs::create_dir_all(node.parent().unwrap()).unwrap();
        fs::write(
            &node,
            format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display()),
        )
        .unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(stem.join("node/LICENSE"), b"stand-in").unwrap();
    });
    let sum = digest(&file).unwrap();
    let stage = stage_archive(&dir.path().join("versions"), &file, Some(&sum))
        .expect("an archive with the stand-in");
    assert_eq!(stage.version().unwrap(), "8");
    assert!(!ran.exists(), "the stand-in was run");
    // The marker works: running the staged stand-in here does write it.
    let staged = stage.root.join("version/node/bin/node");
    let failed = run_fresh_program(
        staged.to_str().unwrap(),
        &["--version"],
        std::time::Duration::from_secs(60),
    );
    assert!(failed.is_err());
    assert!(ran.exists());
}

/// The same version with a program that lost its execute bit is not the same install.
#[cfg(target_os = "linux")]
#[test]
fn update_same_version_compares_execute_bits() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let versions = dir.path().join("versions");
    let first = stage_server_archive(dir.path(), "7", &[]).unwrap();
    let target = publish_version(&first, &versions, "7").unwrap();
    fs::set_permissions(target.join("hc"), fs::Permissions::from_mode(0o644)).unwrap();
    let again = stage_server_archive(dir.path(), "7", &[]).unwrap();
    let err = publish_version(&again, &versions, "7").unwrap_err();
    assert!(err.contains("hc"), "{err}");
}

/// A Linux server archive missing any required piece is refused, naming it (the installer's
/// "is not a complete GOAT 2 server archive").
#[cfg(target_os = "linux")]
#[test]
fn update_refuses_a_server_archive_missing_a_piece() {
    let dir = tempfile::tempdir().unwrap();
    for missing in ["hc", "runtime-manifest.json", "goat2-pen"] {
        let err = match stage_server_archive(dir.path(), "7", &[missing]) {
            Ok(_) => panic!("an archive without {missing} is refused"),
            Err(err) => err,
        };
        assert!(err.contains(missing), "{missing}: {err}");
    }
}

/// Reinstalling the same version compares the whole tree (install-goat2-server.sh `diff -r`):
/// the same archive publishes again; a changed, missing or extra file anywhere is refused.
#[cfg(target_os = "linux")]
#[test]
fn update_same_version_compares_the_whole_tree() {
    let dir = tempfile::tempdir().unwrap();
    let versions = dir.path().join("versions");
    let first = stage_server_archive(dir.path(), "7", &[]).unwrap();
    let target = publish_version(&first, &versions, "7").unwrap();
    let again = stage_server_archive(dir.path(), "7", &[]).unwrap();
    assert_eq!(publish_version(&again, &versions, "7").unwrap(), target);

    // A file inside a bundled folder counts like the ones beside goat2-host.
    let piece = target.join("herdr-core/THIRD-PARTY-NOTICES");
    let original = fs::read(&piece).unwrap();
    fs::write(&piece, b"changed").unwrap();
    let changed = stage_server_archive(dir.path(), "7", &[]).unwrap();
    let err = publish_version(&changed, &versions, "7").unwrap_err();
    assert!(err.contains("different contents"), "{err}");
    fs::write(&piece, &original).unwrap();

    let extra = target.join("herdr-core/extra.txt");
    fs::write(&extra, b"extra").unwrap();
    let with_extra = stage_server_archive(dir.path(), "7", &[]).unwrap();
    assert!(publish_version(&with_extra, &versions, "7").is_err());
    fs::remove_file(&extra).unwrap();

    fs::remove_file(target.join("herdr-core/LICENSE")).unwrap();
    let missing = stage_server_archive(dir.path(), "7", &[]).unwrap();
    assert!(publish_version(&missing, &versions, "7").is_err());
}

/// A server archive without GOAT's sidecars must not install: the cc fleet ran
/// 0.0.0+03ad00b6949b staged from an archive with only goat2 and goat2-host, and every ACP
/// agent then failed to start ("GOAT's MCP bridge (goat2-acp-mcp-bridge) was not found next to
/// the GOAT executable"). Each missing sidecar is named.
#[test]
fn update_refuses_an_archive_without_its_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    for (missing, present) in [
        ("goat2-acp-mcp-bridge", &[][..]),
        ("goat2-screen-cell", &["goat2-acp-mcp-bridge"][..]),
    ] {
        let source = dir.path().join(format!("src-{missing}"));
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("goat2-host"),
            b"#!/bin/sh\necho '{\"version\":\"1\"}'\n",
        )
        .unwrap();
        fs::write(source.join("goat2"), b"#!/bin/sh\necho cli\n").unwrap();
        let mut members = vec!["goat2-host", "goat2"];
        for name in present {
            fs::write(source.join(name), b"#!/bin/sh\necho sidecar\n").unwrap();
            members.push(name);
        }
        let file = dir.path().join(format!("release-{missing}.tar.gz"));
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let status = std::process::Command::new("tar")
            .no_console_window()
            .arg("-czf")
            .arg(&file)
            .arg("-C")
            .arg(&source)
            .args(&members)
            .status()
            .unwrap();
        assert!(status.success());
        let sum = digest(&file).unwrap();
        let err = stage_archive(&dir.path().join("versions"), &file, Some(&sum))
            .expect_err("an archive without its sidecars is refused");
        assert!(err.contains(missing), "{err}");
    }
}

#[test]
fn update_refuses_archive_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("release.tar.gz");
    archive(&file, true);
    let sum = digest(&file).unwrap();
    assert!(stage_archive(&dir.path().join("versions"), &file, Some(&sum)).is_err());
    assert!(!dir.path().join("escape").exists());
}

#[test]
fn update_refuses_archive_links() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("goat2-host"), b"fake").unwrap();
    symlink("goat2-host", source.join("link")).unwrap();
    let archive = dir.path().join("release.tar.gz");
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let ok = std::process::Command::new("tar")
        .no_console_window()
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&source)
        .args(["goat2-host", "link"])
        .status()
        .unwrap();
    assert!(ok.success());
    let sum = digest(&archive).unwrap();
    assert!(stage_archive(&dir.path().join("versions"), &archive, Some(&sum)).is_err());
}

#[test]
fn update_refuses_different_version_and_foreign_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("release.tar.gz");
    archive(&file, false);
    let sum = digest(&file).unwrap();
    let prefix = dir.path().join("prefix");
    let versions = prefix.join("versions");
    let stage = stage_archive(&versions, &file, Some(&sum)).unwrap();
    let target = versions.join("1");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("goat2-host"), b"foreign").unwrap();
    assert!(
        publish_version(&stage, &versions, "1")
            .unwrap_err()
            .contains("different")
    );
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("goat2"), b"foreign").unwrap();
    assert!(check_launchers(&prefix, &bin).is_err());
    assert!(switch_launchers(&prefix, &bin, &target).is_err());
    assert!(!bin.join("goat2-host").exists());
    assert_eq!(fs::read(bin.join("goat2")).unwrap(), b"foreign");
}

#[test]
fn update_noninteractive_requires_yes_before_running_service_update() {
    let calls = std::cell::Cell::new(0);
    let ask = || -> Result<bool, String> { panic!("non-interactive input must not be read") };
    let run = || {
        calls.set(calls.get() + 1);
        Ok(())
    };
    assert!(!restart_if_approved(false, false, ask, run).unwrap());
    assert_eq!(calls.get(), 0);
    assert!(restart_if_approved(true, false, ask, run).unwrap());
    assert_eq!(calls.get(), 1);
}

#[test]
fn update_current_requires_matching_running_version_and_registered_binary() {
    let dir = tempfile::tempdir().unwrap();
    let version = dir.path().join("1");
    let other = dir.path().join("2");
    fs::create_dir(&version).unwrap();
    fs::create_dir(&other).unwrap();
    let name = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    fs::write(version.join(name), b"one").unwrap();
    fs::write(other.join(name), b"two").unwrap();
    let mut status = serde_json::json!({"running":true,"server":{"version":"1"},"registeredExe":fs::canonicalize(version.join(name)).unwrap()});
    let prefix = dir.path();
    assert!(service_is_current(&status, prefix, &version, "1"));
    status["server"]["version"] = "other".into();
    assert!(!service_is_current(&status, prefix, &version, "1"));
    status["server"]["version"] = "1".into();
    status["registeredExe"] = other.join(name).to_string_lossy().to_string().into();
    assert!(!service_is_current(&status, prefix, &version, "1"));
    status["registeredExe"] = fs::canonicalize(version.join(name))
        .unwrap()
        .to_string_lossy()
        .to_string()
        .into();
    status["running"] = false.into();
    assert!(!service_is_current(&status, prefix, &version, "1"));
}

/// A Windows task on its stable path (#4263) reports the version folder its junction points at
/// as versionExe, in the plain form task commands use: current when that is the installed
/// version, whatever the stable path itself resolves to.
#[test]
fn update_current_reads_the_version_a_stable_task_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (dir.path().join("versions/1"), dir.path().join("versions/2"));
    let name = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    for (folder, body) in [(&one, "one"), (&two, "two")] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(name), body).unwrap();
    }
    let plain = |p: &Path| crate::service::task::plain_windows_path(&fs::canonicalize(p).unwrap());
    let mut status = serde_json::json!({"running":true,"server":{"version":"1"},
            "registeredExe": dir.path().join("current/goat2-host").join(name),
            "versionExe": plain(&one.join(name))});
    assert!(service_is_current(&status, dir.path(), &one, "1"));
    status["versionExe"] = plain(&two.join(name)).to_string_lossy().to_string().into();
    assert!(!service_is_current(&status, dir.path(), &one, "1"));
}

/// A macOS service runs its version from the stable `current/<label>` copy (TCC keeps its grants
/// there); it is current when that copy holds the version and the running host reports it.
#[test]
fn update_current_accepts_the_stable_copy_holding_the_version() {
    use crate::service::stable_install::Layout;
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path();
    let target = prefix.join("versions/1");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("goat2-host"), b"one").unwrap();
    let layout = Layout::new(prefix, "si.goat.goat2.host").unwrap();
    layout
        .prepare(&target, "1")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    let mut status =
        serde_json::json!({"running":true,"server":{"version":"1"},"registeredExe":layout.exe()});
    assert!(service_is_current(&status, prefix, &target, "1"));
    // The stable copy holds another version than the one being installed.
    let newer = prefix.join("versions/2");
    fs::create_dir_all(&newer).unwrap();
    fs::write(newer.join("goat2-host"), b"two").unwrap();
    assert!(!service_is_current(&status, prefix, &newer, "2"));
    status["server"]["version"] = "2".into();
    assert!(!service_is_current(&status, prefix, &newer, "2"));
    // Another prefix's stable copy is not this installation's.
    let elsewhere = tempfile::tempdir().unwrap();
    status["server"]["version"] = "1".into();
    assert!(!service_is_current(&status, elsewhere.path(), &target, "1"));
}

#[test]
fn update_stage_only_flag_parses_and_rejects_yes_combination() {
    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("release.tar.gz");
    let parsed = Options::parse(vec![
        "--stage-only".into(),
        "--archive".into(),
        archive_path.to_string_lossy().into_owned(),
        "--prefix".into(),
        dir.path().join("prefix").to_string_lossy().into_owned(),
        "--data-dir".into(),
        dir.path().join("data").to_string_lossy().into_owned(),
    ])
    .unwrap();
    assert!(parsed.stage_only);
    assert!(!parsed.yes);

    let err = Options::parse(vec![
        "--stage-only".into(),
        "--yes".into(),
        "--archive".into(),
        archive_path.to_string_lossy().into_owned(),
    ])
    .unwrap_err();
    assert!(
        err.contains("--stage-only") && err.contains("--yes"),
        "{err}"
    );
}

fn generate_ed25519_keypair(dir: &Path, name: &str) -> (ring::signature::Ed25519KeyPair, PathBuf) {
    use base64::Engine as _;
    use ring::signature::KeyPair as _;
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let keypair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let mut spki = Vec::with_capacity(44);
    spki.extend_from_slice(&ED25519_SPKI_PREFIX);
    spki.extend_from_slice(keypair.public_key().as_ref());
    let b64 = base64::engine::general_purpose::STANDARD.encode(&spki);
    let pem = format!("-----BEGIN PUBLIC KEY-----\n{b64}\n-----END PUBLIC KEY-----\n");
    let pub_key = dir.join(format!("{name}.pub.pem"));
    fs::write(&pub_key, pem).unwrap();
    (keypair, pub_key)
}

fn sign_ed25519(keypair: &ring::signature::Ed25519KeyPair, payload: &Path, sig_out: &Path) {
    let bytes = fs::read(payload).unwrap();
    let sig = keypair.sign(&bytes);
    fs::write(sig_out, sig.as_ref()).unwrap();
}

fn archive_with_script(path: &Path, script: &[u8]) {
    let source = path
        .parent()
        .unwrap()
        .join(format!("archive-script-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("goat2-host"), script).unwrap();
    let pieces = write_server_pieces(&source);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let st = std::process::Command::new("tar")
        .no_console_window()
        .arg("-czf")
        .arg(path)
        .arg("-C")
        .arg(&source)
        .arg("goat2-host")
        .args(&pieces)
        .status()
        .unwrap();
    assert!(st.success());
}

#[test]
fn update_stage_only_publishes_verified_version_without_touching_launchers_or_service() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("release.tar.gz");
    archive(&file, false);
    let sum = digest(&file).unwrap();
    let sums_path = dir.path().join("SHA256SUMS");
    writeln!(
        fs::File::create(&sums_path).unwrap(),
        "{sum}  release.tar.gz"
    )
    .unwrap();
    let (priv_key, pub_key) = generate_ed25519_keypair(dir.path(), "release");
    let sig_path = dir.path().join("SHA256SUMS.sig");
    sign_ed25519(&priv_key, &sums_path, &sig_path);

    let prefix = dir.path().join("prefix");
    let data_dir = dir.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();

    let opts = Options {
        archive: Some(file.clone()),
        sha256: Some(sum),
        signature: Some(sig_path.clone()),
        public_key: Some(pub_key.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: prefix.clone(),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };

    let staged = stage_and_publish(&opts).unwrap();
    assert_eq!(staged.version, "1");
    assert_eq!(staged.target, prefix.join("versions/1"));
    assert!(staged.target.join("goat2-host").is_file());

    // run() with stage_only=true is idempotent for identical verified contents and never
    // touches launchers or queries/restarts any service.
    let msg = run(&opts).unwrap();
    assert!(msg.contains("Staged 1 at"), "{msg}");
    assert!(msg.contains("launchers and service unchanged"), "{msg}");
    assert!(!prefix.join("bin").exists());

    // Tampered checksum is rejected before unpacking and publishes nothing to a fresh prefix.
    let bad_prefix = dir.path().join("bad-prefix");
    let bad_opts = Options {
        archive: Some(file),
        sha256: Some("f".repeat(64)),
        signature: Some(sig_path),
        public_key: Some(pub_key),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: bad_prefix.clone(),
        data_dir,
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    let err = stage_and_publish(&bad_opts).unwrap_err();
    assert!(err.contains("checksum mismatch"), "{err}");
    assert!(!bad_prefix.join("versions/1").exists());
}

#[test]
fn update_rejects_non_loopback_http_and_allows_https_and_loopback_http() {
    assert!(validate_release_base_url("https://releases.example.com/goat2").is_ok());
    assert!(validate_release_base_url("http://127.0.0.1:8080/releases").is_ok());
    assert!(validate_release_base_url("http://localhost:8080/releases").is_ok());
    assert!(validate_release_base_url("http://[::1]:8080/releases").is_ok());

    for bad in [
        "http://example.com/releases",
        "http://10.0.0.1:8080/releases",
        "http://192.168.1.10/releases",
        "https://user:pass@releases.example.com/releases",
        "https://releases.example.com/releases?foo=1",
        "https://releases.example.com/releases#frag",
        "file:///tmp/releases",
    ] {
        assert!(
            validate_release_base_url(bad).is_err(),
            "expected URL to be rejected: {bad}"
        );
    }

    let err = Options::parse(vec![
        "--base-url".into(),
        "http://example.com/releases".into(),
    ])
    .unwrap_err();
    assert!(err.contains("https://"), "{err}");
}

#[test]
fn update_enforces_signature_and_sha256_before_executing_staged_binary() {
    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("executed-sentinel");
    let script = format!(
        "#!/bin/sh\necho executed > '{}'\necho '{{\"version\":\"9.9.9\"}}'\n",
        sentinel.display()
    );
    let file = dir.path().join("release.tar.gz");
    archive_with_script(&file, script.as_bytes());
    let sum = digest(&file).unwrap();

    let sums_path = dir.path().join("SHA256SUMS");
    writeln!(
        fs::File::create(&sums_path).unwrap(),
        "{sum}  release.tar.gz"
    )
    .unwrap();

    let (priv_key, pub_key) = generate_ed25519_keypair(dir.path(), "trusted");
    let (_other_priv, wrong_pub_key) = generate_ed25519_keypair(dir.path(), "untrusted");
    let sig_path = dir.path().join("SHA256SUMS.sig");
    sign_ed25519(&priv_key, &sums_path, &sig_path);

    let data_dir = dir.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();

    // 1. Missing public key fails closed before binary executes.
    let missing_key = Options {
        archive: Some(file.clone()),
        sha256: Some(sum.clone()),
        signature: Some(sig_path.clone()),
        public_key: None,
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: dir.path().join("p1"),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    assert!(stage_and_publish(&missing_key).is_err());
    assert!(
        !sentinel.exists(),
        "binary must never execute without public key"
    );

    // 2. Wrong public key fails before binary executes.
    let wrong_key = Options {
        public_key: Some(wrong_pub_key),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        prefix: dir.path().join("p2"),
        ..missing_key.clone()
    };
    assert!(stage_and_publish(&wrong_key).is_err());
    assert!(
        !sentinel.exists(),
        "binary must never execute with wrong public key"
    );

    // 3. Tampered signature fails before binary executes.
    let bad_sig = dir.path().join("bad.sig");
    let mut sig_bytes = fs::read(&sig_path).unwrap();
    sig_bytes[0] ^= 0xff;
    fs::write(&bad_sig, &sig_bytes).unwrap();
    let tampered_sig = Options {
        signature: Some(bad_sig),
        public_key: Some(pub_key.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        prefix: dir.path().join("p3"),
        ..missing_key.clone()
    };
    assert!(stage_and_publish(&tampered_sig).is_err());
    assert!(
        !sentinel.exists(),
        "binary must never execute with tampered signature"
    );

    // 4. Missing signature (separate folder with no sibling .sig) fails before binary executes.
    let unsigned_dir = dir.path().join("unsigned");
    fs::create_dir_all(&unsigned_dir).unwrap();
    let unsigned_archive = unsigned_dir.join("release.tar.gz");
    fs::copy(&file, &unsigned_archive).unwrap();
    let unsigned_opts = Options {
        archive: Some(unsigned_archive),
        sha256: Some(sum.clone()),
        signature: None,
        public_key: Some(pub_key.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: dir.path().join("p4"),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    assert!(stage_and_publish(&unsigned_opts).is_err());
    assert!(
        !sentinel.exists(),
        "binary must never execute without signature"
    );

    // 5. Tampered archive against valid signed SHA256SUMS fails before binary executes.
    let tampered_dir = dir.path().join("tampered-archive");
    fs::create_dir_all(&tampered_dir).unwrap();
    let tampered_archive = tampered_dir.join("release.tar.gz");
    archive_with_script(
        &tampered_archive,
        format!("{script}# tampered\n").as_bytes(),
    );
    fs::copy(&sums_path, tampered_dir.join("SHA256SUMS")).unwrap();
    fs::copy(&sig_path, tampered_dir.join("SHA256SUMS.sig")).unwrap();
    let tampered_archive_opts = Options {
        archive: Some(tampered_archive),
        sha256: None,
        signature: Some(tampered_dir.join("SHA256SUMS.sig")),
        public_key: Some(pub_key.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: dir.path().join("p5"),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    let err = stage_and_publish(&tampered_archive_opts).unwrap_err();
    assert!(err.contains("checksum mismatch"), "{err}");
    assert!(
        !sentinel.exists(),
        "tampered archive binary must never execute"
    );

    // 6. Tampered SHA256SUMS with original signature fails before binary executes.
    let tampered_sums_dir = dir.path().join("tampered-sums");
    fs::create_dir_all(&tampered_sums_dir).unwrap();
    fs::copy(&file, tampered_sums_dir.join("release.tar.gz")).unwrap();
    fs::write(
        tampered_sums_dir.join("SHA256SUMS"),
        format!("{sum}  release.tar.gz\n# modified\n"),
    )
    .unwrap();
    fs::copy(&sig_path, tampered_sums_dir.join("SHA256SUMS.sig")).unwrap();
    let tampered_sums_opts = Options {
        archive: Some(tampered_sums_dir.join("release.tar.gz")),
        sha256: None,
        signature: Some(tampered_sums_dir.join("SHA256SUMS.sig")),
        public_key: Some(pub_key.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: dir.path().join("p6"),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    assert!(stage_and_publish(&tampered_sums_opts).is_err());
    assert!(
        !sentinel.exists(),
        "binary must never execute with tampered SHA256SUMS"
    );

    // 7. Valid signature + valid SHA-256 succeeds and executes stage.version().
    let valid_opts = Options {
        archive: Some(file),
        sha256: None,
        signature: Some(sig_path),
        public_key: Some(pub_key),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: dir.path().join("p7"),
        data_dir,
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    };
    let staged = stage_and_publish(&valid_opts).unwrap();
    assert_eq!(staged.version, "9.9.9");
    assert!(
        sentinel.exists(),
        "verified binary should execute version check"
    );
}

/// curl makes one request and follows no redirect itself; every hop is checked against the
/// first URL (next_hop), so a remote release URL cannot redirect the host to its own loopback
/// or to plain http, while GitHub's signed asset redirects (with a query) are followed.
#[test]
fn update_curl_follows_no_redirect_and_each_hop_is_checked() {
    let https_url = url::Url::parse("https://releases.example.com/1.2.0/SHA256SUMS").unwrap();
    assert_eq!(
        curl_args_for_url(&https_url, "/tmp/out").unwrap(),
        vec![
            "-q",
            "-fsS",
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--max-filesize",
            MAX_DOWNLOAD_BYTES,
            "--speed-time",
            "30",
            "--speed-limit",
            "1024",
            "-w",
            "%{http_code} %{redirect_url}",
            "-o",
            "/tmp/out",
            "https://releases.example.com/1.2.0/SHA256SUMS",
        ]
    );
    let loopback_url = url::Url::parse("http://127.0.0.1:8080/1.2.0/SHA256SUMS").unwrap();
    let loopback_args = curl_args_for_url(&loopback_url, "/tmp/out").unwrap();
    assert_eq!(loopback_args[0], "-q", "a .curlrc must not apply");
    assert_eq!(loopback_args[3], "=http,https");
    assert!(!loopback_args.iter().any(|a| a == "-L" || a == "-fsSL"));
    let remote_http = url::Url::parse("http://example.com/1.2.0/SHA256SUMS").unwrap();
    assert!(curl_args_for_url(&remote_http, "/tmp/out").is_err());

    let remote = url::Url::parse(
            "https://github.com/goat-si/goat2-releases/releases/download/goat2-v0.3.0/goat2-host-linux-x64.tar.gz",
        )
        .unwrap();
    assert_eq!(next_hop(&remote, "200 ").unwrap(), None);
    assert_eq!(
        next_hop(
            &remote,
            "302 https://objects.githubusercontent.com/asset/1?X-Amz-Signature=abc"
        )
        .unwrap()
        .map(|u| u.host_str().unwrap().to_owned()),
        Some("objects.githubusercontent.com".to_owned())
    );
    for bad in [
        "302 https://127.0.0.1:9999/admin",
        "302 https://localhost/admin",
        "301 http://evil.example/x",
        "302 ",
    ] {
        assert!(next_hop(&remote, bad).is_err(), "{bad}");
    }
    assert!(next_hop(&remote, "404 ").is_err());
    assert!(
        next_hop(&loopback_url, "302 http://127.0.0.1:8080/other")
            .unwrap()
            .is_some()
    );
}

#[test]
fn update_ring_ed25519_accepts_pem_raw_hex_and_base64_keys_and_signatures() {
    use base64::Engine as _;
    use ring::signature::KeyPair as _;
    let dir = tempfile::tempdir().unwrap();
    let (kp, pem_path) = generate_ed25519_keypair(dir.path(), "fmt");
    let payload = b"0123456789abcdef  goat2-host-linux-x64.tar.gz\n";
    let sig = kp.sign(payload);
    let pk_raw = kp.public_key().as_ref();
    let pk_pem = fs::read(&pem_path).unwrap();
    let pk_hex: String = pk_raw.iter().map(|b| format!("{b:02x}")).collect();
    let pk_b64 = base64::engine::general_purpose::STANDARD.encode(pk_raw);
    let mut spki = Vec::with_capacity(44);
    spki.extend_from_slice(&ED25519_SPKI_PREFIX);
    spki.extend_from_slice(pk_raw);
    let spki_b64 = base64::engine::general_purpose::STANDARD.encode(&spki);

    let sig_hex: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());

    for key_bytes in [
        pk_pem.as_slice(),
        pk_raw,
        spki.as_slice(),
        pk_hex.as_bytes(),
        pk_b64.as_bytes(),
        spki_b64.as_bytes(),
    ] {
        for sig_bytes in [sig.as_ref(), sig_hex.as_bytes(), sig_b64.as_bytes()] {
            verify_release_signature_bytes(payload, sig_bytes, key_bytes).unwrap();
        }
    }
    assert!(verify_release_signature_bytes(b"tampered", sig.as_ref(), pk_raw).is_err());
    assert!(verify_release_signature_bytes(payload, b"short", pk_raw).is_err());
    assert!(verify_release_signature_bytes(payload, sig.as_ref(), b"badkey").is_err());
}

#[test]
fn update_release_tag_download_base_rewrites_github_latest_and_preserves_custom_mirrors() {
    let gh_latest =
        url::Url::parse("https://github.com/goat-si/goat2-releases/releases/latest/download/")
            .unwrap();
    let gh_tag_base = release_tag_download_base(&gh_latest).unwrap();
    assert_eq!(
        gh_tag_base.as_str(),
        "https://github.com/goat-si/goat2-releases/releases/download/"
    );
    assert_eq!(
        gh_tag_base
            .join("goat2-v1.2.3/goat2-host-linux-x64.tar.gz")
            .unwrap()
            .as_str(),
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/goat2-host-linux-x64.tar.gz"
    );
    assert_eq!(
        gh_tag_base
            .join("goat2-v1.2.3/SHA256SUMS")
            .unwrap()
            .as_str(),
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/SHA256SUMS"
    );
    assert_eq!(
        gh_tag_base
            .join("goat2-v1.2.3/SHA256SUMS.sig")
            .unwrap()
            .as_str(),
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/SHA256SUMS.sig"
    );

    let mirror = url::Url::parse("https://releases.example.com/goat2/").unwrap();
    let mirror_base = release_tag_download_base(&mirror).unwrap();
    assert_eq!(mirror_base.as_str(), "https://releases.example.com/goat2/");
    assert_eq!(
        mirror_base.join("1.2.3/SHA256SUMS").unwrap().as_str(),
        "https://releases.example.com/goat2/1.2.3/SHA256SUMS"
    );

    let insecure_gh =
        url::Url::parse("http://github.com/goat-si/goat2-releases/releases/latest/download/")
            .unwrap();
    assert!(release_tag_download_base(&insecure_gh).is_err());
}

#[test]
fn update_verify_signed_sums_once_accepts_base64_sig_with_spki_pem_and_rejects_tampered_sums() {
    use base64::Engine as _;

    let dir = tempfile::tempdir().unwrap();
    let archive_path = dir.path().join("goat2-host-linux-x64.tar.gz");
    archive(&archive_path, false);
    let sum = digest(&archive_path).unwrap();

    let sums_path = dir.path().join("SHA256SUMS");
    let sums_content = format!("{sum}  goat2-host-linux-x64.tar.gz\n");
    fs::write(&sums_path, &sums_content).unwrap();

    let (keypair, pub_key_path) = generate_ed25519_keypair(dir.path(), "release-spki");
    let pub_key_pem = fs::read(&pub_key_path).unwrap();

    let sig = keypair.sign(sums_content.as_bytes());
    let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());
    let sig_path = dir.path().join("SHA256SUMS.sig");
    fs::write(&sig_path, format!("{sig_b64}\n")).unwrap();

    let verified = verify_signed_sums_once(
        &sums_path,
        (&sig_path, None),
        &archive_path,
        None,
        std::slice::from_ref(&pub_key_pem),
        &pq::Trust {
            key: None,
            policy: pq::Policy::Prefer,
        },
        None,
    )
    .unwrap();
    assert_eq!(verified, sum);

    let prefix = dir.path().join("prefix");
    let data_dir = dir.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let staged = stage_and_publish(&Options {
        archive: Some(archive_path.clone()),
        sha256: None,
        signature: None,
        public_key: Some(pub_key_path.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: prefix.clone(),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    })
    .unwrap();
    assert_eq!(staged.version, "1");
    assert_eq!(staged.target, prefix.join("versions/1"));

    // Tamper SHA256SUMS without re-signing; both verify_signed_sums_once and stage_and_publish
    // must fail closed.
    fs::write(
        &sums_path,
        format!(
            "{sum}  goat2-host-linux-x64.tar.gz\n{}  extra.tar.gz\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let err = verify_signed_sums_once(
        &sums_path,
        (&sig_path, None),
        &archive_path,
        None,
        std::slice::from_ref(&pub_key_pem),
        &pq::Trust {
            key: None,
            policy: pq::Policy::Prefer,
        },
        None,
    )
    .unwrap_err();
    assert!(err.contains("signature verification failed"), "{err}");

    let bad_prefix = dir.path().join("bad-prefix");
    assert!(
        stage_and_publish(&Options {
            archive: Some(archive_path),
            sha256: None,
            signature: None,
            public_key: Some(pub_key_path),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: bad_prefix.clone(),
            data_dir,
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            interrupt_running: false,
            no_delta: false,
            not_after_ms: None,
            go_file: None,
            fence_file: None,
            target_policy: Default::default(),
        })
        .is_err()
    );
    assert!(!bad_prefix.join("versions/1").exists());
}

#[test]
fn update_remote_stage_matches_release_tag_preserves_sidecars_and_rejects_drift() {
    use base64::Engine as _;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let dir = tempfile::tempdir().unwrap();
    let release_tag = "goat2-v0.1.0-nightly.20261203.1";
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        other => panic!("unexpected unix OS in test: {other}"),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => panic!("unexpected arch in test: {other}"),
    };
    let asset_name = format!("goat2-host-{os}-{arch}.tar.gz");
    let build_full_archive = |out: &Path, reported_ver: &str, bridge_body: &[u8]| {
        let root = out
            .parent()
            .unwrap()
            .join(format!("full-src-{}", uuid::Uuid::new_v4().simple()));
        let stem = root.join(format!("goat2-host-{os}-{arch}"));
        fs::create_dir_all(&stem).unwrap();
        // Stubs first: the files written below replace theirs.
        write_server_pieces(&stem);
        fs::write(
            stem.join("goat2-host"),
            format!("#!/bin/sh\necho '{{\"version\":\"{reported_ver}\"}}'\n"),
        )
        .unwrap();
        fs::write(stem.join("goat2"), b"#!/bin/sh\necho cli\n").unwrap();
        fs::write(stem.join("goat2-acp-mcp-bridge"), bridge_body).unwrap();
        fs::write(stem.join("goat2-screen-cell"), b"#!/bin/sh\necho screen\n").unwrap();
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let status = std::process::Command::new("tar")
            .no_console_window()
            .args([
                "-czf",
                out.to_str().unwrap(),
                "-C",
                root.to_str().unwrap(),
                &format!("goat2-host-{os}-{arch}"),
            ])
            .status()
            .unwrap();
        assert!(status.success());
    };

    let good_archive = dir.path().join(&asset_name);
    build_full_archive(&good_archive, release_tag, b"#!/bin/sh\necho bridge-v1\n");
    let good_bytes = fs::read(&good_archive).unwrap();
    let good_sum = digest(&good_archive).unwrap();

    let (keypair, pub_key_path) = generate_ed25519_keypair(dir.path(), "remote-release");
    let sums_body = format!("{good_sum}  {asset_name}\n");
    let sig_b64 = format!(
        "{}\n",
        base64::engine::general_purpose::STANDARD.encode(keypair.sign(sums_body.as_bytes()))
    );

    // Also build a second release whose binary reports a mismatched version (0.0.0+abcdef123456).
    let drift_tag = "goat2-v0.1.0";
    let drift_archive = dir.path().join("drift.tar.gz");
    build_full_archive(
        &drift_archive,
        "0.0.0+abcdef123456",
        b"#!/bin/sh\necho bridge-v1\n",
    );
    let drift_bytes = fs::read(&drift_archive).unwrap();
    let drift_sum = digest(&drift_archive).unwrap();
    let drift_sums_body = format!("{drift_sum}  {asset_name}\n");
    let drift_sig_b64 = format!(
        "{}\n",
        base64::engine::general_purpose::STANDARD.encode(keypair.sign(drift_sums_body.as_bytes()))
    );

    let routes: Arc<std::collections::HashMap<String, Vec<u8>>> = Arc::new(
        [
            (
                "/releases/latest/download/latest".to_owned(),
                format!("{release_tag}\n").into_bytes(),
            ),
            (
                format!("/releases/download/{release_tag}/{asset_name}"),
                good_bytes,
            ),
            (
                format!("/releases/download/{release_tag}/SHA256SUMS"),
                sums_body.into_bytes(),
            ),
            (
                format!("/releases/download/{release_tag}/SHA256SUMS.sig"),
                sig_b64.into_bytes(),
            ),
            (
                format!("/releases/download/{drift_tag}/{asset_name}"),
                drift_bytes,
            ),
            (
                format!("/releases/download/{drift_tag}/SHA256SUMS"),
                drift_sums_body.into_bytes(),
            ),
            (
                format!("/releases/download/{drift_tag}/SHA256SUMS.sig"),
                drift_sig_b64.into_bytes(),
            ),
        ]
        .into_iter()
        .collect(),
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let routes_ref = Arc::clone(&routes);
    let server = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("");
                    if let Some(body) = routes_ref.get(path) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(body);
                    } else {
                        let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let base_url = format!("http://{addr}/releases/latest/download");
    let prefix = dir.path().join("remote-prefix");
    let data_dir = dir.path().join("remote-data");
    fs::create_dir_all(&data_dir).unwrap();

    // 1. Remote download + signature verification + tag-matching `goat2-host version` succeeds
    //    and preserves all 4 runtime binaries (host + cli + 2 sidecars).
    let staged = stage_and_publish(&Options {
        archive: None,
        sha256: None,
        signature: None,
        public_key: Some(pub_key_path.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: Some(base_url.clone()),
        version: "latest".into(),
        prefix: prefix.clone(),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    })
    .unwrap();
    assert_eq!(staged.version, release_tag);
    assert_eq!(staged.target, prefix.join("versions").join(release_tag));
    for bin in [
        "goat2-host",
        "goat2",
        "goat2-acp-mcp-bridge",
        "goat2-screen-cell",
    ] {
        let p = staged.target.join(bin);
        let meta = fs::symlink_metadata(&p).unwrap();
        assert!(meta.is_file() && !meta.file_type().is_symlink(), "{bin}");
    }
    assert_eq!(
        fs::read(staged.target.join("goat2-acp-mcp-bridge")).unwrap(),
        b"#!/bin/sh\necho bridge-v1\n"
    );

    // 2. Re-publishing the same version with a different sidecar fails closed.
    let tampered_dir = dir.path().join("tampered");
    fs::create_dir_all(&tampered_dir).unwrap();
    let tampered_archive = tampered_dir.join(&asset_name);
    build_full_archive(
        &tampered_archive,
        release_tag,
        b"#!/bin/sh\necho bridge-v2\n",
    );
    let tampered_sum = digest(&tampered_archive).unwrap();
    let tampered_sums = format!("{tampered_sum}  {asset_name}\n");
    fs::write(tampered_dir.join("SHA256SUMS"), &tampered_sums).unwrap();
    fs::write(
        tampered_dir.join("SHA256SUMS.sig"),
        format!(
            "{}\n",
            base64::engine::general_purpose::STANDARD
                .encode(keypair.sign(tampered_sums.as_bytes()))
        ),
    )
    .unwrap();
    let err = stage_and_publish(&Options {
        archive: Some(tampered_archive),
        sha256: None,
        signature: None,
        public_key: Some(pub_key_path.clone()),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "latest".into(),
        prefix: prefix.clone(),
        data_dir: data_dir.clone(),
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    })
    .unwrap_err();
    assert!(err.contains("goat2-acp-mcp-bridge"), "{err}");

    // 3. Remote release whose host binary reports a drifted version (e.g. 0.0.0+<sha>) fails.
    let drift_err = stage_and_publish(&Options {
        archive: None,
        sha256: None,
        signature: None,
        public_key: Some(pub_key_path),
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: Some(base_url),
        version: drift_tag.into(),
        prefix: dir.path().join("drift-prefix"),
        data_dir,
        yes: false,
        stage_only: true,
        restart_unmanaged: false,
        interrupt_running: false,
        no_delta: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
    })
    .unwrap_err();
    assert!(
        drift_err.contains("staged host version differs from downloaded release"),
        "{drift_err}"
    );

    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
}

#[test]
fn windows_launcher_target_prefers_cli_exe_for_goat2_when_present() {
    assert_eq!(windows_launcher_target("goat2", true), "goat2.exe");
    assert_eq!(windows_launcher_target("goat2", false), "goat2-host.exe");
    assert_eq!(
        windows_launcher_target("goat2-host", true),
        "goat2-host.exe"
    );
    assert_eq!(
        windows_launcher_target("goat2-host", false),
        "goat2-host.exe"
    );
    assert_eq!(windows_launcher_target("goat2-pen", true), "goat2-pen.exe");
}

#[test]
fn resolve_installer_base_url_rewrites_raw_github_host_feed_to_releases_download() {
    // The remote installers get the GitHub repository's releases/download base, never the unsigned feed's own URLs;
    // SSH host prepare pins the feed's tag when it has no version (host_prepare/run.rs, live Nightly report 2026-12-12).
    assert_eq!(
        resolve_installer_base_url(
            "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json"
        )
        .unwrap(),
        "https://github.com/goat-si/goat2-releases/releases/download"
    );
    assert_eq!(
        resolve_installer_base_url(super::release_source::DEFAULT_NIGHTLY_HOST_FEED).unwrap(),
        "https://github.com/goat-si/goat2-releases/releases/download"
    );
    assert_eq!(
        resolve_installer_base_url(
            "https://github.com/goat-si/goat2-releases/releases/latest/download/"
        )
        .unwrap(),
        "https://github.com/goat-si/goat2-releases/releases/latest/download"
    );
    assert_eq!(
        resolve_installer_base_url("http://127.0.0.1:9999/feeds/host-nightly.json").unwrap(),
        "http://127.0.0.1:9999/feeds/host-nightly.json"
    );
}

#[cfg(unix)]
#[test]
fn switch_launchers_atomically_syncs_bundled_goat2_pen_without_clobbering_unmanaged() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("prefix");
    let bin = dir.path().join("bin");
    let v1 = prefix.join("versions/v1");
    let v2 = prefix.join("versions/v2");
    fs::create_dir_all(&v1).unwrap();
    fs::create_dir_all(&v2).unwrap();
    for (dir, label) in [(&v1, "v1"), (&v2, "v2")] {
        fs::write(dir.join("goat2-host"), label).unwrap();
        fs::write(dir.join("goat2"), label).unwrap();
        fs::write(dir.join("goat2-pen"), format!("pen-{label}")).unwrap();
    }

    // Absent goat2-pen -> created pointing to v1, then atomically switched to v2.
    switch_launchers(&prefix, &bin, &v1).unwrap();
    assert_eq!(
        fs::canonicalize(bin.join("goat2-pen")).unwrap(),
        fs::canonicalize(v1.join("goat2-pen")).unwrap()
    );
    switch_launchers(&prefix, &bin, &v2).unwrap();
    assert_eq!(
        fs::canonicalize(bin.join("goat2-pen")).unwrap(),
        fs::canonicalize(v2.join("goat2-pen")).unwrap()
    );

    // Unmanaged external goat2-pen binary in bin/ is preserved without failing host switch.
    fs::remove_file(bin.join("goat2-pen")).unwrap();
    fs::write(bin.join("goat2-pen"), "standalone-pen").unwrap();
    switch_launchers(&prefix, &bin, &v1).unwrap();
    assert_eq!(
        fs::read_to_string(bin.join("goat2-pen")).unwrap(),
        "standalone-pen"
    );
    assert_eq!(
        fs::canonicalize(bin.join("goat2-host")).unwrap(),
        fs::canonicalize(v1.join("goat2-host")).unwrap()
    );
}

/// The Linux desktop app links goat2 to its own CLI: a server update takes that slot, and a rollback gives it back.
#[cfg(unix)]
#[test]
fn a_server_update_takes_goat2_from_the_desktop_app_only() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let (prefix, bin) = (dir.path().join("prefix"), dir.path().join("bin"));
    let version = prefix.join("versions/v1");
    let app = dir.path().join("app");
    for folder in [&version, &bin, &app.join("resources/bin")] {
        fs::create_dir_all(folder).unwrap();
    }
    for name in ["goat2-host", "goat2"] {
        fs::write(version.join(name), "v1").unwrap();
        fs::write(app.join("resources/bin").join(name), "app").unwrap();
    }
    let slot = bin.join("goat2");
    let desktop = app.join("resources/bin/goat2");
    symlink(&desktop, &slot).unwrap();
    // No desktop program in that folder: it only looks like one.
    assert!(check_launchers(&prefix, &bin).is_err());
    assert!(switch_launchers(&prefix, &bin, &version).is_err());
    assert_eq!(fs::read_link(&slot).unwrap(), desktop);

    fs::write(app.join("goat2-desktop"), "electron").unwrap();
    let before = super::activation::snapshot_launchers(&bin).unwrap();
    for gone in [false, true] {
        super::activation::restore_launchers(&before).unwrap();
        assert_eq!(fs::read_link(&slot).unwrap(), desktop);
        if gone {
            fs::remove_dir_all(&app).unwrap();
        }
        check_launchers(&prefix, &bin).unwrap();
        switch_launchers(&prefix, &bin, &version).unwrap();
        assert_eq!(fs::read_to_string(&slot).unwrap(), "v1", "{gone}");
    }
    // Only that one name: a goat2-host outside versions is another install.
    fs::remove_file(bin.join("goat2-host")).unwrap();
    symlink(app.join("resources/bin/goat2-host"), bin.join("goat2-host")).unwrap();
    assert!(check_launchers(&prefix, &bin).is_err());
}

#[test]
fn tar_program_resolves_system32_on_windows_and_bare_tar_on_unix() {
    let default_sys = Path::new(r"C:\Windows\System32");
    let custom_sys = Path::new(r"D:\WinDir\System32");
    assert_eq!(tar_program_for(false, None), "tar");
    assert_eq!(tar_program_for(false, Some(custom_sys)), "tar");
    assert_eq!(
        tar_program_for(true, None),
        default_sys.join("tar.exe").to_string_lossy()
    );
    assert_eq!(
        tar_program_for(true, Some(Path::new(""))),
        default_sys.join("tar.exe").to_string_lossy()
    );
    assert_eq!(
        tar_program_for(true, Some(custom_sys)),
        custom_sys.join("tar.exe").to_string_lossy()
    );
}

/// #4768: the updater's last step before a stop or restart commits to the host's fence; once the
/// host revoked it (it stopped waiting), nothing is stopped or restarted.
#[test]
fn an_update_whose_fence_the_host_revoked_restarts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fence = dir.path().join("server-update-7.fence");
    let mut options = Options::parse(vec![
        "--yes".into(),
        "--archive".into(),
        dir.path().join("a.tar.gz").to_string_lossy().into_owned(),
        "--fence-file".into(),
        fence.to_string_lossy().into_owned(),
    ])
    .unwrap();
    assert_eq!(options.fence_file.as_deref(), Some(fence.as_path()));
    assert_eq!(
        crate::service::updater_fence::revoke(&fence),
        crate::service::updater_fence::FenceState::Revoked
    );
    let err = run::commit_to_restart(&options, 0).unwrap_err();
    assert!(err.contains("not restarted"), "{err}");
    // Its own commit wins when it comes first, and the deadline still refuses on its own.
    let won = dir.path().join("server-update-8.fence");
    options.fence_file = Some(won.clone());
    run::commit_to_restart(&options, 0).unwrap();
    assert_eq!(
        crate::service::updater_fence::revoke(&won),
        crate::service::updater_fence::FenceState::Committed
    );
    options.not_after_ms = Some(5);
    assert!(run::commit_to_restart(&options, 6).is_err());
}

#[cfg(unix)]
#[test]
fn stage_archive_refuses_symlink_source() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.tar.gz");
    fs::write(&real, b"not-even-used-when-symlink-refused").unwrap();
    let link = dir.path().join("link.tar.gz");
    symlink(&real, &link).unwrap();
    let sum = stage::digest(&real).unwrap();
    let err = stage_archive(&dir.path().join("versions"), &link, Some(&sum))
        .expect_err("stage_archive must refuse symlink archive sources");
    assert!(
        err.to_ascii_lowercase().contains("symlink")
            || err.to_ascii_lowercase().contains("loop")
            || err.to_ascii_lowercase().contains("regular"),
        "expected symlink/regular-file refusal, got: {err}"
    );

    // Bounded copy refuses oversized archives without copying beyond the limit.
    let big = dir.path().join("big.tar.gz");
    fs::write(&big, vec![b'a'; 129]).unwrap();
    let dst = dir.path().join("copied-big");
    let err = stage::copy_regular_archive_bounded(&big, &dst, 128)
        .expect_err("oversized archive must be refused");
    assert!(err.contains("maximum allowed size"), "{err}");
    assert!(!dst.exists(), "oversized copy must not create dst");

    // Non-regular files (directories) must be refused.
    let subdir = dir.path().join("not-a-file");
    fs::create_dir(&subdir).unwrap();
    let dst_dir = dir.path().join("copied-dir");
    assert!(
        stage::copy_regular_archive_bounded(&subdir, &dst_dir, 128).is_err(),
        "directory must be refused"
    );
}

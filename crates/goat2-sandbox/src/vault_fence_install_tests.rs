use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

struct Dir(#[allow(dead_code)] tempfile::TempDir, PathBuf);

impl Dir {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        std::fs::create_dir(&home).unwrap();
        Self(dir, home)
    }

    fn file(&self, rel: &str) -> PathBuf {
        let path = self.1.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "program").unwrap();
        path
    }

    fn paths(&self, host: &Path, links: &[PathBuf], files: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
        let inputs = InstallInputs {
            host_program: host,
            launcher: &host.with_file_name("launcher"),
            links,
            files,
        };
        install_paths(&inputs, Some(&self.1))
    }
}

#[test]
fn the_terminal_folders_are_made_for_this_user_alone() {
    let dir = Dir::new();
    let runtime = dir.1.join("run");
    let made = prepare_terminal_folders(&dir.1, Some(&runtime), None).unwrap();
    assert_eq!(
        made,
        [
            runtime.join("herdr-core"),
            dir.1.join(".local/state/herdr-core")
        ]
    );
    for folder in &made {
        let mode = folder.symlink_metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert_eq!(
        prepare_terminal_folders(&dir.1, Some(&runtime), None).unwrap(),
        made
    );

    let state = dir.1.join("state");
    assert_eq!(
        terminal_folders(&dir.1, None, Some(&state)),
        [state.join("herdr-core")]
    );
    std::fs::create_dir(&state).unwrap();
    symlink(&runtime, state.join("herdr-core")).unwrap();
    prepare_terminal_folders(&dir.1, None, Some(&state)).unwrap_err();
}

#[test]
fn an_installation_with_versions_is_protected_as_a_whole() {
    let dir = Dir::new();
    let prefix = dir.1.join(".local/share/goat2-host");
    for (host, launcher) in [
        ("versions/1/goat2-host", "versions/1/launcher"),
        ("current/app/goat2-host", "current/app/launcher"),
    ] {
        dir.file(&format!(".local/share/goat2-host/{launcher}"));
        let host = dir.file(&format!(".local/share/goat2-host/{host}"));
        assert_eq!(
            dir.paths(&host, &[], &[]).unwrap(),
            std::slice::from_ref(&prefix)
        );
    }
}

#[test]
fn an_app_and_a_build_folder_are_protected_by_their_own_folder() {
    let dir = Dir::new();
    dir.file("Applications/GOAT.app/Contents/Helper.app/bin/launcher");
    let host = dir.file("Applications/GOAT.app/Contents/Helper.app/bin/goat2-host");
    assert_eq!(
        dir.paths(&host, &[], &[]).unwrap(),
        [dir.1.join("Applications/GOAT.app")]
    );
    dir.file("target/debug/launcher");
    let host = dir.file("target/debug/goat2-host");
    assert_eq!(
        dir.paths(&host, &[], &[]).unwrap(),
        [dir.1.join("target/debug")]
    );
    // Programs that lie directly in the home folder cannot be protected.
    dir.file("launcher");
    let host = dir.file("goat2-host");
    dir.paths(&host, &[], &[]).unwrap_err();
}

#[test]
fn only_links_into_the_installation_and_existing_files_are_added() {
    let dir = Dir::new();
    dir.file("app/launcher");
    let host = dir.file("app/goat2-host");
    let bin = dir.1.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let link = |name: &str, target: &Path| {
        symlink(target, bin.join(name)).unwrap();
        bin.join(name)
    };
    let good = link("goat2-host", &host);
    let links = [
        good.clone(),
        link("home", &dir.1),
        link("gone", Path::new("nowhere")),
    ];
    let unit = dir.file("unit/goat2.service");
    let files = [unit.clone(), dir.1.join("unit"), dir.1.join("missing")];
    assert_eq!(
        dir.paths(&host, &links, &files).unwrap(),
        [dir.1.join("app"), good, unit]
    );
}

/// An agent may change the permissions of a folder above a link. That must not take the link off the list.
#[test]
fn a_link_that_cannot_be_looked_at_is_not_left_out() {
    let dir = Dir::new();
    let host = dir.file("apps/goat/versions/1/goat2-host");
    dir.file("apps/goat/versions/1/launcher");
    let bin = dir.1.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let [link, broken, circle, missing] =
        ["goat2-host", "broken", "circle", "missing"].map(|name| bin.join(name));
    symlink(&host, &link).unwrap();
    symlink("nowhere", &broken).unwrap();
    symlink("circle", &circle).unwrap();
    let links = [link.clone(), broken, circle, missing];
    let paths = dir.paths(&host, &links, &[]).unwrap();
    assert_eq!(paths, [dir.1.join("apps/goat"), link.clone()]);
    let open = |mode| std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(mode));
    open(0o000).unwrap();
    // The system's own user looks everywhere.
    let can_look = link.symlink_metadata().is_ok();
    let as_link = dir.paths(&host, &links, &[]);
    let as_file = dir.paths(&host, &[], std::slice::from_ref(&link));
    open(0o755).unwrap();
    if !can_look {
        assert!(as_link.is_err() && as_file.is_err());
    }
}

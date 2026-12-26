use super::*;

#[cfg(unix)]
fn none(_: &str) -> Option<OsString> {
    None
}

/// An nvm folder with these Node versions installed and these alias files.
#[cfg(unix)]
fn nvm(root: &Path, versions: &[&str], aliases: &[(&str, &str)]) {
    for version in versions {
        let bin = root.join("versions/node").join(version).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("node"), "").unwrap();
    }
    for (name, target) in aliases {
        let file = root.join("alias").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, format!("{target}\n")).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn nvm_default_follows_its_alias_files() {
    let versions = ["v9.11.2", "v18.20.1", "v22.4.0", "v22.11.0", "v24.1.0"];
    for (aliases, expected) in [
        (&[("default", "22")][..], "v22.11.0"),
        (&[("default", "v18.20.1")], "v18.20.1"),
        (
            &[
                ("default", "lts/*"),
                ("lts/*", "lts/jod"),
                ("lts/jod", "v22.4.0"),
            ],
            "v22.4.0",
        ),
        (&[("default", "node")], "v24.1.0"),
        // A version that is gone, a loop, a name that leaves the folder and no default at all.
        (&[("default", "v20.0.0")], "v24.1.0"),
        (&[("default", "a"), ("a", "b"), ("b", "a")], "v24.1.0"),
        (&[("default", "../../secret")], "v24.1.0"),
        (&[], "v24.1.0"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        nvm(dir.path(), &versions, aliases);
        assert_eq!(
            nvm_default_bin(dir.path()),
            Some(dir.path().join("versions/node").join(expected).join("bin")),
            "{aliases:?}"
        );
    }
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(nvm_default_bin(empty.path()), None);
}

#[cfg(unix)]
#[test]
fn posix_folders_cover_the_version_managers_and_their_variables() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    nvm(&home.join(".nvm"), &["v22.11.0"], &[]);
    let dirs = posix_dirs(Some(home), false, &none);
    for expected in [
        ".local/bin",
        ".bun/bin",
        ".npm-global/bin",
        ".volta/bin",
        ".cargo/bin",
        ".nodenv/shims",
        ".asdf/shims",
        ".local/share/mise/shims",
        ".local/share/pnpm",
        ".local/share/fnm/aliases/default/bin",
        ".nvm/versions/node/v22.11.0/bin",
    ] {
        assert!(dirs.contains(&home.join(expected)), "{expected}: {dirs:?}");
    }
    assert_eq!(dirs.last(), Some(&PathBuf::from("/usr/local/bin")));
    let mac = posix_dirs(Some(home), true, &none);
    for expected in [
        home.join("Library/pnpm"),
        home.join(".local/share/pnpm"),
        home.join("Library/Application Support/fnm/aliases/default/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ] {
        assert!(mac.contains(&expected), "{expected:?}: {mac:?}");
    }
    // The CLI inside the OmO app, after every folder a person installs CLIs into. The build this CPU runs first.
    let bundled = if cfg!(target_arch = "x86_64") {
        ["darwin-x64", "darwin-arm64"]
    } else {
        ["darwin-arm64", "darwin-x64"]
    }
    .map(|cpu| Path::new("/Applications/OmO.app/Contents/Resources/omo-runtime").join(cpu));
    assert!(mac.ends_with(&bundled), "{mac:?}");
    assert!(!dirs.iter().any(|dir| bundled.contains(dir)), "{dirs:?}");

    let moved = |name: &str| match name {
        "VOLTA_HOME" => Some(OsString::from("/opt/volta")),
        "FNM_DIR" => Some("relative/fnm".into()),
        "N_PREFIX" => Some("/opt/n".into()),
        _ => None,
    };
    let dirs = posix_dirs(Some(home), false, &moved);
    for expected in ["/opt/volta/bin", "/opt/n/bin"] {
        assert!(dirs.contains(&PathBuf::from(expected)), "{expected}");
    }
    assert!(dirs.contains(&home.join(".volta/bin")));
    assert!(dirs.iter().all(|dir| dir.is_absolute()), "{dirs:?}");
    // No home folder: only the machine's own folders.
    for home in [None, Some(Path::new("/"))] {
        let dirs = posix_dirs(home, false, &none);
        assert_eq!(
            dirs,
            ["/home/linuxbrew/.linuxbrew/bin", "/usr/local/bin"].map(PathBuf::from)
        );
    }
}

#[test]
fn windows_folders_cover_npm_the_managers_and_the_node_installer() {
    let root = std::env::temp_dir();
    let var = |name: &str| {
        ["APPDATA", "LOCALAPPDATA", "ProgramFiles", "NVM_SYMLINK"]
            .contains(&name)
            .then(|| root.join(name).into_os_string())
    };
    let dirs = windows_dirs(Some(&root.join("home")), &var);
    for expected in [
        root.join("APPDATA").join("npm"),
        root.join("LOCALAPPDATA").join("goat2-npm"),
        root.join("LOCALAPPDATA").join("Volta").join("bin"),
        root.join("ProgramFiles").join("nodejs"),
        root.join("NVM_SYMLINK"),
        root.join("home").join("scoop").join("shims"),
    ] {
        assert!(dirs.contains(&expected), "{expected:?}: {dirs:?}");
    }
}

#[cfg(unix)]
#[test]
fn folders_are_only_ever_added_after_the_path_that_is_there() {
    let dirs = ["/usr/bin", "/opt/a", "/opt/with:colon", "/opt/b"].map(PathBuf::from);
    let path = appended(Some(OsStr::new("/usr/bin/::/opt/b")), &dirs);
    assert_eq!(path, Some(OsString::from("/usr/bin/::/opt/b:/opt/a")));
    assert_eq!(appended(None, &dirs), None);
    assert_eq!(appended(Some(OsStr::new("")), &dirs), None);
    assert!(is_on_path(Path::new("/opt/a/"), path.as_deref()));
    assert!(!is_on_path(Path::new("/opt/c"), path.as_deref()));
}

#[cfg(windows)]
#[test]
fn windows_folders_compare_without_case_or_trailing_separator() {
    let dirs = [r"C:\Program Files\nodejs", r"C:\new"].map(PathBuf::from);
    assert_eq!(
        appended(
            Some(OsStr::new(r"C:\Windows;c:\program files\NODEJS\")),
            &dirs
        ),
        Some(OsString::from(
            r"C:\Windows;c:\program files\NODEJS\;C:\new"
        ))
    );
}

#[test]
fn what_the_host_added_to_itself_can_be_left_out_again() {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let root = std::env::temp_dir();
    let dir = |name: &str| root.join(name).display().to_string();
    let env = |path: &[&str], more: &[&str]| -> BTreeMap<String, String> {
        let path: Vec<String> = path.iter().map(|name| dir(name)).collect();
        let more = more.iter().map(|name| ((*name).to_owned(), "x".to_owned()));
        more.chain([("PATH".to_owned(), path.join(separator))])
            .collect()
    };
    let added = Added {
        folders: vec![root.join("volta"), root.join("nvm")],
        names: vec!["NVM_DIR".to_owned()],
        dropped: vec![("LD_LIBRARY_PATH".to_owned(), "x".to_owned())],
    };
    let mut now = env(&["usr", "volta", "nvm"], &["HOME", "NVM_DIR"]);
    remove_added(&mut now, &added);
    assert_eq!(now, env(&["usr"], &["HOME", "LD_LIBRARY_PATH"]));
}

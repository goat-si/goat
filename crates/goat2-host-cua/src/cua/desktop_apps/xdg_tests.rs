use super::*;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    write(path, "#!/bin/sh\n");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn env_for(home: &Path) -> XdgEnv {
    XdgEnv {
        home: Some(home.to_path_buf()),
        data_home: None,
        data_dirs: Some(OsString::from(home.join("sys").as_os_str())),
        locale: Some("ko_KR.UTF-8".into()),
        current_desktop: Some("ubuntu:GNOME".into()),
        path: Some(OsString::from(home.join("bin").as_os_str())),
    }
}

#[test]
fn application_dirs_put_user_scope_first_and_default_system_dirs() {
    let env = XdgEnv {
        home: Some(PathBuf::from("/home/p")),
        ..XdgEnv::default()
    };
    assert_eq!(
        application_dirs(&env),
        vec![
            PathBuf::from("/home/p/.local/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
            PathBuf::from("/usr/share/applications"),
        ]
    );
    let env = XdgEnv {
        home: Some(PathBuf::from("/home/p")),
        data_home: Some("/data".into()),
        data_dirs: Some("/a:relative:/a".into()),
        ..XdgEnv::default()
    };
    assert_eq!(
        application_dirs(&env),
        vec![
            PathBuf::from("/data/applications"),
            PathBuf::from("/a/applications")
        ]
    );
}

#[test]
fn desktop_file_ids_follow_the_freedesktop_rule() {
    let root = Path::new("/usr/share/applications");
    assert_eq!(
        desktop_file_id(root, &root.join("org.gnome.TextEditor.desktop")).as_deref(),
        Some("org.gnome.TextEditor")
    );
    assert_eq!(
        desktop_file_id(root, &root.join("kde4").join("konqbrowser.desktop")).as_deref(),
        Some("kde4-konqbrowser")
    );
    assert_eq!(desktop_file_id(root, &root.join("notes.txt")), None);
    assert_eq!(
        desktop_file_id(root, Path::new("/elsewhere/a.desktop")),
        None
    );
}

#[test]
fn exec_lines_drop_field_codes_and_keep_quoted_words() {
    assert_eq!(exec_argv("gnome-text-editor %U"), vec!["gnome-text-editor"]);
    assert_eq!(
        exec_argv(r#""/opt/My App/app" --flag "a \"b\"" %f 100%%"#),
        vec!["/opt/My App/app", "--flag", r#"a "b""#, "100%"]
    );
    assert!(exec_argv("  %U ").is_empty());
    let argv = |s: &str| exec_argv(s);
    assert_eq!(
        launched_program(&argv("/usr/bin/firefox %u")).as_deref(),
        Some("firefox")
    );
    assert_eq!(
        launched_program(&argv("env GDK_BACKEND=x11 -u FOO code --new-window")).as_deref(),
        Some("code")
    );
    assert_eq!(launched_program(&argv("flatpak run org.gimp.GIMP")), None);
    assert_eq!(launched_program(&argv("sh -c 'x'")), None);
}

#[test]
fn scan_reads_visible_apps_localizes_and_lets_user_entries_hide_system_ones() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let user = home.join(".local/share/applications");
    let sys = home.join("sys/applications");
    write(
        &sys.join("org.gnome.TextEditor.desktop"),
        "[Desktop Entry]\nType=Application\nName=Text Editor\nName[ko]=텍스트 편집기\n\
         GenericName=Editor\nExec=gnome-text-editor %U\n\n[Desktop Action new]\nName=Ignored\n",
    );
    write(
        &sys.join("hidden-by-user.desktop"),
        "[Desktop Entry]\nType=Application\nName=Removed\nExec=removed\n",
    );
    write(
        &user.join("hidden-by-user.desktop"),
        "[Desktop Entry]\nType=Application\nName=Removed\nExec=removed\nHidden=true\n",
    );
    write(
        &sys.join("nodisplay.desktop"),
        "[Desktop Entry]\nType=Application\nName=Helper\nExec=helper\nNoDisplay=true\n",
    );
    write(
        &sys.join("link.desktop"),
        "[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n",
    );
    write(
        &sys.join("kde-only.desktop"),
        "[Desktop Entry]\nType=Application\nName=KDE Tool\nExec=kdetool\nOnlyShowIn=KDE;\n",
    );
    write(
        &sys.join("not-gnome.desktop"),
        "[Desktop Entry]\nType=Application\nName=Not GNOME\nExec=ng\nNotShowIn=GNOME;\n",
    );
    write(
        &sys.join("missing-tryexec.desktop"),
        "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\nTryExec=/nonexistent/gone\n",
    );
    write(
        &sys.join("kde4/konqbrowser.desktop"),
        "[Desktop Entry]\nType=Application\nName=Konqueror\nExec=konqueror %u\n",
    );
    write(
        &sys.join("no-group.desktop"),
        "Name=Nothing\nExec=nothing\n",
    );
    // Nothing on PATH runs it, or it starts through a launcher: no id could launch it.
    write(
        &sys.join("not-installed.desktop"),
        "[Desktop Entry]\nType=Application\nName=Missing\nExec=not-installed %U\n",
    );
    write(
        &sys.join("org.gimp.GIMP.desktop"),
        "[Desktop Entry]\nType=Application\nName=GIMP\nExec=/usr/bin/flatpak run org.gimp.GIMP\n",
    );
    let bin = home.join("bin");
    executable(&bin.join("gnome-text-editor"));
    executable(&bin.join("konqueror"));
    // A file without the executable bit does not count.
    write(&bin.join("not-installed"), "data\n");

    let env = env_for(home);
    let apps = scan_applications(&application_dirs(&env), &env);
    let ids: Vec<&str> = apps
        .iter()
        .map(|a| a.info.bundle_id.as_deref().unwrap())
        .collect();
    let editor_path = bin.join("gnome-text-editor").to_string_lossy().into_owned();
    let konq_path = bin.join("konqueror").to_string_lossy().into_owned();
    assert_eq!(ids, vec![konq_path.as_str(), editor_path.as_str()]);

    let editor = &apps[1];
    assert_eq!(editor.info.name, "텍스트 편집기");
    assert_eq!(
        editor.info.aliases,
        vec![
            "텍스트 편집기",
            "Text Editor",
            "Editor",
            "gnome-text-editor",
            "org.gnome.TextEditor"
        ]
    );
    assert_eq!(editor.program.as_deref(), Some("gnome-text-editor"));
    assert!(editor.info.path.ends_with("org.gnome.TextEditor.desktop"));
    assert_eq!(editor.info.last_used_at, None);
}

#[test]
fn programs_resolve_to_absolute_executables_only() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    executable(&bin.join("tool"));
    let path = Some(OsString::from(format!("relative:{}", bin.display())));
    let tool = bin.join("tool").to_string_lossy().into_owned();
    assert_eq!(resolve_program("tool", path.as_ref()), Some(tool.clone()));
    assert_eq!(resolve_program(&tool, None), Some(tool));
    assert_eq!(resolve_program("bin/tool", path.as_ref()), None);
    assert_eq!(resolve_program("missing", path.as_ref()), None);
    assert_eq!(resolve_program("tool", None), None);
}

#[cfg(unix)]
#[test]
fn running_apps_match_this_users_processes_by_exe_then_comm() {
    use std::os::unix::fs::{MetadataExt, symlink};

    let dir = tempfile::tempdir().unwrap();
    let proc_root = dir.path().join("proc");
    let uid = fs::metadata(dir.path()).unwrap().uid();
    let app = |id: &str, program: Option<&str>| XdgApp {
        info: InstalledAppInfo {
            name: id.to_uppercase(),
            bundle_id: Some(id.to_owned()),
            path: format!("/usr/share/applications/{id}.desktop"),
            aliases: Vec::new(),
            last_used_at: None,
            use_count: None,
        },
        program: program.map(str::to_owned),
    };
    let apps = vec![
        app("org.gnome.TextEditor", Some("gnome-text-editor")),
        app("firefox", Some("firefox")),
        app("long", Some("a-very-long-program-name")),
        app("flatpak-app", None),
    ];
    let proc_dir = |pid: u32| {
        let d = proc_root.join(pid.to_string());
        fs::create_dir_all(&d).unwrap();
        d
    };
    // exe link names the program (a deleted binary after an update still matches).
    symlink(
        "/usr/bin/gnome-text-editor (deleted)",
        proc_dir(900).join("exe"),
    )
    .unwrap();
    symlink("/usr/bin/gnome-text-editor", proc_dir(950).join("exe")).unwrap();
    // No readable exe: comm, truncated to 15 bytes.
    fs::write(proc_dir(1200).join("comm"), "a-very-long-pro\n").unwrap();
    // A launcher process never matches the entry it launches.
    fs::write(proc_dir(1300).join("comm"), "flatpak\n").unwrap();
    // Not a pid.
    fs::create_dir_all(proc_root.join("self")).unwrap();

    let running = running_apps(&proc_root, uid, &apps);
    let got: Vec<(Option<&str>, Option<u32>)> = running
        .iter()
        .map(|r| (r.bundle_id.as_deref(), r.pid))
        .collect();
    assert_eq!(
        got,
        vec![
            (Some("org.gnome.TextEditor"), Some(900)),
            (Some("long"), Some(1200))
        ]
    );
    assert!(running.iter().all(|r| !r.frontmost));
    assert_eq!(running[0].name, "ORG.GNOME.TEXTEDITOR");

    // Another user's processes are not this person's apps.
    assert!(running_apps(&proc_root, uid.wrapping_add(1), &apps).is_empty());
}

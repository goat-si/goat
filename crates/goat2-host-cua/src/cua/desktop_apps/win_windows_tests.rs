use super::*;

fn w(pid: u32, window_id: u64, title: &str) -> RawWindow {
    RawWindow {
        pid,
        window_id,
        title: title.to_owned(),
    }
}

#[test]
fn groups_windows_per_process_marks_the_foreground_app_and_skips_shell_hosts() {
    let windows = vec![
        w(10, 0x1001, "notes.txt - Notepad"),
        w(20, 0x2001, "Settings"),
        w(30, 0x3001, "GOAT Docs - Google Chrome"),
        w(10, 0x1002, "todo.txt - Notepad"),
        w(40, 0x4001, "orphan"),
    ];
    let exe_of = |pid: u32| match pid {
        10 => Some(r"C:\Windows\System32\notepad.exe".to_owned()),
        20 => Some(r"C:\Windows\System32\ApplicationFrameHost.exe".to_owned()),
        30 => Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_owned()),
        _ => None,
    };
    let (running, by_pid) = group_windows(&windows, &exe_of, Some(30));
    let rows: Vec<(&str, Option<u32>, bool)> = running
        .iter()
        .map(|r| (r.name.as_str(), r.pid, r.frontmost))
        .collect();
    assert_eq!(
        rows,
        vec![("notepad", Some(10), false), ("chrome", Some(30), true)]
    );
    assert_eq!(
        running[0].bundle_id.as_deref(),
        Some(r"C:\Windows\System32\notepad.exe")
    );
    assert_eq!(running[0].path, running[0].bundle_id);
    let notepad: Vec<(u64, &str)> = by_pid[&10]
        .iter()
        .map(|w| (w.window_id, w.title.as_str()))
        .collect();
    assert_eq!(
        notepad,
        vec![
            (0x1001, "notes.txt - Notepad"),
            (0x1002, "todo.txt - Notepad")
        ]
    );
    assert!(!by_pid.contains_key(&20));
    assert!(!by_pid.contains_key(&40));
}

#[test]
fn a_running_exe_merges_with_its_start_menu_shortcut_whatever_the_path_casing() {
    let windows = vec![w(10, 0x1001, "notes.txt - Notepad")];
    let exe_of = |_| Some(r"C:\Windows\System32\notepad.exe".to_owned());
    let (running, by_pid) = group_windows(&windows, &exe_of, Some(10));
    let installed = vec![super::super::InstalledAppInfo {
        name: "Notepad".into(),
        bundle_id: Some(r"C:\WINDOWS\system32\notepad.exe".into()),
        path: r"C:\WINDOWS\system32\notepad.exe".into(),
        aliases: vec!["Notepad".into()],
        last_used_at: None,
        use_count: None,
    }];
    let apps = super::super::merge_desktop_apps(&running, &installed, &by_pid, true, &[]);
    assert_eq!(apps.len(), 1);
    let app = &apps[0];
    assert_eq!(app.name, "Notepad");
    assert_eq!(app.id, r"C:\WINDOWS\system32\notepad.exe");
    assert!(app.running && app.installed && app.frontmost);
    assert_eq!(app.pid, Some(10));
    assert_eq!(app.windows.len(), 1);
    assert_eq!(app.windows[0].title, "notes.txt - Notepad");
}

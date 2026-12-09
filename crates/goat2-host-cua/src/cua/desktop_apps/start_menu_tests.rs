use super::*;

#[derive(Default)]
struct Lnk<'a> {
    id_list: bool,
    ansi_base: Option<&'a str>,
    ansi_suffix: &'a str,
    unicode_base: Option<&'a str>,
    name: Option<&'a str>,
    args: Option<&'a str>,
    env_target: Option<&'a str>,
    force_no_link_info: bool,
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(|u| u.to_le_bytes())
        .collect()
}

fn string_data(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = (units.len() as u16).to_le_bytes().to_vec();
    out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    out
}

fn build(l: &Lnk) -> Vec<u8> {
    let has_info = l.ansi_base.is_some() || l.unicode_base.is_some();
    let mut flags = IS_UNICODE;
    for (on, flag) in [
        (l.id_list, HAS_LINK_TARGET_ID_LIST),
        (has_info, HAS_LINK_INFO),
        (l.name.is_some(), HAS_NAME),
        (l.args.is_some(), HAS_ARGUMENTS),
        (l.env_target.is_some(), HAS_EXP_STRING),
        (l.force_no_link_info, FORCE_NO_LINK_INFO),
    ] {
        if on {
            flags |= flag;
        }
    }
    let mut out = vec![0u8; HEADER_SIZE];
    out[0..4].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
    out[4..20].copy_from_slice(&LINK_CLSID);
    out[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
    if l.id_list {
        out.extend(4u16.to_le_bytes());
        out.extend([0xAA, 0xBB, 0x00, 0x00]);
    }
    if has_info {
        let header_size: u32 = if l.unicode_base.is_some() { 0x24 } else { 0x1C };
        let volume_id: Vec<u8> = {
            let mut v = 0x11u32.to_le_bytes().to_vec();
            v.extend(3u32.to_le_bytes());
            v.extend(0u32.to_le_bytes());
            v.extend(0x10u32.to_le_bytes());
            v.push(0);
            v
        };
        let mut body = Vec::new();
        let volume_off = header_size;
        body.extend(&volume_id);
        let ansi_base_off = header_size as usize + body.len();
        body.extend(l.ansi_base.unwrap_or("").bytes());
        body.push(0);
        let ansi_suffix_off = header_size as usize + body.len();
        body.extend(l.ansi_suffix.bytes());
        body.push(0);
        let (uni_base_off, uni_suffix_off) = if let Some(u) = l.unicode_base {
            let base = header_size as usize + body.len();
            body.extend(utf16z(u));
            let suffix = header_size as usize + body.len();
            body.extend(utf16z(""));
            (base as u32, suffix as u32)
        } else {
            (0, 0)
        };
        let size = header_size as usize + body.len();
        let mut info = Vec::new();
        info.extend((size as u32).to_le_bytes());
        info.extend(header_size.to_le_bytes());
        info.extend(VOLUME_ID_AND_LOCAL_BASE_PATH.to_le_bytes());
        info.extend(volume_off.to_le_bytes());
        info.extend((ansi_base_off as u32).to_le_bytes());
        info.extend(0u32.to_le_bytes());
        info.extend((ansi_suffix_off as u32).to_le_bytes());
        if l.unicode_base.is_some() {
            info.extend(uni_base_off.to_le_bytes());
            info.extend(uni_suffix_off.to_le_bytes());
        }
        info.extend(body);
        out.extend(info);
    }
    if let Some(name) = l.name {
        out.extend(string_data(name));
    }
    if let Some(args) = l.args {
        out.extend(string_data(args));
    }
    // An unrelated extra data block first, then the environment block, then the terminal block.
    out.extend(12u32.to_le_bytes());
    out.extend(0xA000_0009u32.to_le_bytes());
    out.extend([0u8; 4]);
    if let Some(target) = l.env_target {
        let mut block = vec![0u8; ENVIRONMENT_VARIABLE_BLOCK_SIZE];
        block[0..4].copy_from_slice(&(ENVIRONMENT_VARIABLE_BLOCK_SIZE as u32).to_le_bytes());
        block[4..8].copy_from_slice(&ENVIRONMENT_VARIABLE_BLOCK.to_le_bytes());
        let ansi = target.as_bytes();
        block[8..8 + ansi.len()].copy_from_slice(ansi);
        let uni = utf16z(target);
        block[8 + 260..8 + 260 + uni.len()].copy_from_slice(&uni);
        out.extend(block);
    }
    out.extend(0u32.to_le_bytes());
    out
}

fn env(name: &str) -> Option<String> {
    match name {
        "ProgramFiles" => Some(r"C:\Program Files".into()),
        "windir" => Some(r"C:\Windows".into()),
        _ => None,
    }
}

#[test]
fn reads_the_unicode_local_path_past_an_id_list_and_string_data() {
    let bytes = build(&Lnk {
        id_list: true,
        ansi_base: Some(r"C:\PROGRA~1\Editor\Editor.exe"),
        unicode_base: Some(r"C:\Program Files\Editor\에디터.exe"),
        name: Some("Edit text"),
        args: Some("--new-window"),
        ..Lnk::default()
    });
    assert_eq!(
        parse_lnk(&bytes, &env),
        Some(LnkTarget {
            path: r"C:\Program Files\Editor\에디터.exe".into(),
            has_arguments: true,
        })
    );
}

#[test]
fn joins_the_ansi_base_and_suffix_when_there_is_no_unicode_path() {
    let bytes = build(&Lnk {
        ansi_base: Some(r"C:\Tools\"),
        ansi_suffix: "tool.exe",
        ..Lnk::default()
    });
    assert_eq!(
        parse_lnk(&bytes, &env).map(|t| t.path).as_deref(),
        Some(r"C:\Tools\tool.exe")
    );
}

#[test]
fn an_ansi_suffix_offset_of_zero_means_no_suffix() {
    let mut bytes = build(&Lnk {
        ansi_base: Some(r"C:\Windows\notepad.exe"),
        ..Lnk::default()
    });
    // LinkInfo starts right after the header here; CommonPathSuffixOffset is at +0x18.
    let at = HEADER_SIZE + 0x18;
    bytes[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        parse_lnk(&bytes, &env).map(|t| t.path).as_deref(),
        Some(r"C:\Windows\notepad.exe")
    );
}

#[test]
fn prefers_the_expanded_environment_target_and_falls_back_when_a_variable_is_unknown() {
    let bytes = build(&Lnk {
        ansi_base: Some(r"C:\Windows\System32\notepad.exe"),
        env_target: Some(r"%windir%\system32\notepad.exe"),
        ..Lnk::default()
    });
    assert_eq!(
        parse_lnk(&bytes, &env).map(|t| t.path).as_deref(),
        Some(r"C:\Windows\system32\notepad.exe")
    );
    let bytes = build(&Lnk {
        ansi_base: Some(r"C:\Fallback\app.exe"),
        env_target: Some(r"%UNKNOWN%\app.exe"),
        ..Lnk::default()
    });
    assert_eq!(
        parse_lnk(&bytes, &env).map(|t| t.path).as_deref(),
        Some(r"C:\Fallback\app.exe")
    );
    // ForceNoLinkInfo: the LinkInfo path is not used; only the environment target counts.
    let bytes = build(&Lnk {
        ansi_base: Some(r"C:\Ignored\app.exe"),
        force_no_link_info: true,
        ..Lnk::default()
    });
    assert_eq!(parse_lnk(&bytes, &env), None);
}

#[test]
fn refuses_non_links_and_every_truncation_without_panicking() {
    assert_eq!(parse_lnk(b"not a shell link at all", &env), None);
    let bytes = build(&Lnk {
        id_list: true,
        unicode_base: Some(r"C:\App\app.exe"),
        name: Some("App"),
        env_target: Some(r"%ProgramFiles%\App\app.exe"),
        ..Lnk::default()
    });
    assert!(parse_lnk(&bytes, &env).is_some());
    let header_and_info_end = bytes.len() - 4 - ENVIRONMENT_VARIABLE_BLOCK_SIZE - 12;
    for len in 0..header_and_info_end {
        assert_eq!(parse_lnk(&bytes[..len], &env), None, "prefix {len}");
    }
    let mut bad_clsid = bytes.clone();
    bad_clsid[4] ^= 0xFF;
    assert_eq!(parse_lnk(&bad_clsid, &env), None);
}

#[test]
fn expands_variables_and_keeps_a_literal_double_percent() {
    assert_eq!(
        expand_env(r"%ProgramFiles%\A %% B\a.exe", &env).as_deref(),
        Some(r"C:\Program Files\A % B\a.exe")
    );
    assert_eq!(expand_env(r"%ProgramFiles\a.exe", &env), None);
}

#[test]
fn exe_stems_and_start_menu_roots() {
    assert_eq!(
        exe_stem(r"C:\Tools\Notepad++.EXE").as_deref(),
        Some("Notepad++")
    );
    assert_eq!(exe_stem(r"C:\Tools\readme.txt"), None);
    assert_eq!(exe_stem(r"C:\Tools\.exe"), None);
    assert_eq!(
        start_menu_roots(Some(Path::new("PD")), Some(Path::new("AD"))),
        vec![
            Path::new("PD/Microsoft/Windows/Start Menu/Programs"),
            Path::new("AD/Microsoft/Windows/Start Menu/Programs"),
        ]
    );
    assert!(start_menu_roots(None, None).is_empty());
}

#[test]
fn scan_lists_exe_shortcuts_once_and_skips_uninstallers_and_documents() {
    let dir = tempfile::tempdir().unwrap();
    let roots = start_menu_roots(Some(&dir.path().join("pd")), Some(&dir.path().join("ad")));
    let put = |root: &Path, rel: &str, bytes: Vec<u8>| {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    };
    let to = |target: &str| {
        build(&Lnk {
            unicode_base: Some(target),
            ..Lnk::default()
        })
    };
    put(
        &roots[0],
        "Editor.lnk",
        to(r"C:\Program Files\Editor\editor.exe"),
    );
    put(
        &roots[0],
        "Tools/Paint.NET.lnk",
        to(r"C:\Program Files\paint.net\paintdotnet.exe"),
    );
    put(
        &roots[0],
        "Editor/Uninstall Editor.lnk",
        to(r"C:\Program Files\Editor\uninstall.exe"),
    );
    put(
        &roots[0],
        "Editor/Read me.lnk",
        to(r"C:\Program Files\Editor\readme.txt"),
    );
    put(&roots[0], "broken.lnk", b"garbage".to_vec());
    put(&roots[0], "notes.txt", to(r"C:\x.exe"));
    // The per-user root repeats the machine-wide target with other casing: listed once.
    put(
        &roots[1],
        "My Editor.lnk",
        to(r"C:\PROGRAM FILES\EDITOR\EDITOR.EXE"),
    );
    put(&roots[1], "Notepad.lnk", to(r"C:\Windows\notepad.exe"));

    let apps = scan_start_menu(&roots, &env);
    let rows: Vec<(&str, &str, Vec<&str>)> = apps
        .iter()
        .map(|a| {
            (
                a.name.as_str(),
                a.bundle_id.as_deref().unwrap(),
                a.aliases.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "Editor",
                r"C:\Program Files\Editor\editor.exe",
                vec!["Editor"]
            ),
            (
                "Paint.NET",
                r"C:\Program Files\paint.net\paintdotnet.exe",
                vec!["Paint.NET", "paintdotnet"]
            ),
            ("Notepad", r"C:\Windows\notepad.exe", vec!["Notepad"]),
        ]
    );
    assert!(
        apps.iter()
            .all(|a| a.path == *a.bundle_id.as_ref().unwrap())
    );
}

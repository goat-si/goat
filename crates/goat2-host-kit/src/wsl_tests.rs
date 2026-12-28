use super::*;

fn encode_utf16le(text: &str, with_bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if with_bom {
        bytes.extend_from_slice(&[0xFF, 0xFE]);
    }
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[test]
fn parses_verbose_utf16le_with_bom_default_and_wsl_versions() {
    let sample = "  NAME                   STATE           VERSION\r\n\
                  * Ubuntu-24.04           Running         2\r\n\
                    Debian                 Stopped         1\r\n\
                    docker-desktop-data    Stopped         2\r\n";
    let mut raw = encode_utf16le(sample, true);
    raw.extend_from_slice(&[0x00, 0x00]); // trailing UTF-16 NUL padding

    let distros = parse_wsl_list_verbose(&raw).expect("valid UTF-16LE BOM output");
    assert_eq!(distros.len(), 3);
    assert_eq!(
        distros[0],
        WslDistro {
            name: "Ubuntu-24.04".to_owned(),
            state: Some(WslDistroState::Running),
            version: Some(WslVersion::V2),
            is_default: true,
        }
    );
    assert_eq!(
        distros[1],
        WslDistro {
            name: "Debian".to_owned(),
            state: Some(WslDistroState::Stopped),
            version: Some(WslVersion::V1),
            is_default: false,
        }
    );
    assert_eq!(
        default_distro(&distros).map(|d| d.name.as_str()),
        Some("Ubuntu-24.04")
    );

    let wsl2: Vec<&str> = filter_wsl2_distros(&distros)
        .into_iter()
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(wsl2, vec!["Ubuntu-24.04", "docker-desktop-data"]);
}

#[test]
fn parses_verbose_utf16le_without_bom_and_utf8() {
    let sample = "  NAME            STATE           VERSION\r\n\
                  * Ubuntu-22.04    Running         2\r\n\
                    Alpine          Stopped         2\r\n";
    let raw_no_bom = encode_utf16le(sample, false);
    let parsed_no_bom = parse_wsl_list_verbose(&raw_no_bom).expect("BOM-less UTF-16LE must parse");
    assert_eq!(parsed_no_bom.len(), 2);
    assert!(parsed_no_bom[0].is_default);

    let mut utf8_with_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_with_bom.extend_from_slice(sample.as_bytes());
    utf8_with_bom.push(0x00);
    let parsed_utf8 = parse_wsl_list_verbose(&utf8_with_bom).expect("UTF-8 BOM must parse");
    assert_eq!(parsed_utf8, parsed_no_bom);
}

#[test]
fn decodes_bomless_utf16le_containing_korean_syllable_with_zero_low_byte() {
    // U+AC00 ('가') encodes in UTF-16LE as [0x00, 0xAC], which must not trip BE rejection.
    let sample = "가나다 Ubuntu-24.04\r\n";
    let raw = encode_utf16le(sample, false);
    let decoded = decode_wsl_output(&raw).expect("BOM-less UTF-16LE with Hangul must decode");
    assert_eq!(decoded, "가나다 Ubuntu-24.04\n");
}

#[test]
fn parses_quiet_list_and_empty_distribution_notice() {
    let quiet = encode_utf16le("Ubuntu-24.04\r\nDebian\r\n", true);
    let distros = parse_wsl_list_quiet(&quiet).expect("quiet list must parse");
    assert_eq!(distros.len(), 2);
    assert_eq!(distros[0].name, "Ubuntu-24.04");
    assert_eq!(distros[0].state, None);
    assert_eq!(distros[0].version, None);
    assert!(!distros[0].is_default);

    let no_distros = encode_utf16le(
        "Windows Subsystem for Linux has no installed distributions.\r\n\
         Distributions can be installed by visiting the Microsoft Store:\r\n",
        true,
    );
    assert_eq!(
        parse_wsl_list_verbose(&no_distros).expect("no distros notice is empty list"),
        Vec::new()
    );
}

#[test]
fn rejects_interior_nul_control_chars_and_malformed_list_entries() {
    assert_eq!(
        decode_wsl_output(b"Ubuntu\x00evil\n"),
        Err(WslError::ContainsNulByte)
    );
    assert_eq!(
        decode_wsl_output(b"Ubuntu\x00bad"),
        Err(WslError::ContainsNulByte)
    );
    // Odd-offset interior NUL bytes in even-length UTF-8 must fail closed instead of
    // being misinterpreted as BOM-less UTF-16LE.
    assert_eq!(
        decode_wsl_output(b"foo\x00bar\n"),
        Err(WslError::ContainsNulByte)
    );
    assert_eq!(
        decode_wsl_output(b"Ubuntu1\x00evil"),
        Err(WslError::ContainsNulByte)
    );
    assert_eq!(
        decode_wsl_output(b"a\x00bc"),
        Err(WslError::ContainsNulByte)
    );
    let utf16_interior_nul = encode_utf16le("Ubu\0ntu\r\n", true);
    assert_eq!(
        decode_wsl_output(&utf16_interior_nul),
        Err(WslError::ContainsNulByte)
    );
    assert_eq!(
        decode_wsl_output(&[0xFE, 0xFF, 0x00, b'U']),
        Err(WslError::InvalidUtf16Encoding)
    );
    assert_eq!(
        decode_wsl_output(&[0xFF, 0xFE, b'U', 0x00, b'b']),
        Err(WslError::InvalidUtf16Encoding)
    );
    assert_eq!(
        decode_wsl_output(&[0xFF, 0xFE, 0x00, 0xD8]),
        Err(WslError::InvalidUtf16Encoding)
    );

    assert_eq!(
        parse_wsl_list_quiet(b"Ubuntu\x07\n"),
        Err(WslError::ControlCharacter)
    );
    assert_eq!(
        parse_wsl_list_quiet(b"Ubuntu\x1b[31m\n"),
        Err(WslError::ControlCharacter)
    );
    assert!(matches!(
        parse_wsl_list_verbose(b"  NAME STATE VERSION\n* Ubuntu Running 3\n"),
        Err(WslError::MalformedListLine { .. })
    ));
    assert!(matches!(
        parse_wsl_list_verbose(b"* Ubuntu Running 2\n* Debian Stopped 2\n"),
        Err(WslError::MalformedListLine { .. })
    ));
    assert!(matches!(
        parse_wsl_list_quiet(b"Ubuntu\nubuntu\n"),
        Err(WslError::MalformedListLine { .. })
    ));
}

#[test]
fn translates_windows_drive_and_wsl_mount_paths_bidirectionally() {
    assert_eq!(
        windows_drive_to_wsl_path(r"C:\Users\dev\repo", DEFAULT_WSL_MOUNT_ROOT),
        Ok("/mnt/c/Users/dev/repo".to_owned())
    );
    assert_eq!(
        windows_drive_to_wsl_path(r"d:/Work/My Repo", "/mnt"),
        Ok("/mnt/d/Work/My Repo".to_owned())
    );
    assert_eq!(
        windows_drive_to_wsl_path(r"C:\", DEFAULT_WSL_MOUNT_ROOT),
        Ok("/mnt/c".to_owned())
    );
    assert_eq!(
        windows_drive_to_wsl_path(r"E:\src\app", "/"),
        Ok("/e/src/app".to_owned())
    );

    assert_eq!(
        wsl_mount_to_windows_path("/mnt/c/Users/dev/repo", DEFAULT_WSL_MOUNT_ROOT),
        Ok(r"C:\Users\dev\repo".to_owned())
    );
    assert_eq!(
        wsl_mount_to_windows_path("/mnt/c", DEFAULT_WSL_MOUNT_ROOT),
        Ok(r"C:\".to_owned())
    );
    assert_eq!(
        wsl_mount_to_windows_path("/mnt/c/", DEFAULT_WSL_MOUNT_ROOT),
        Ok(r"C:\".to_owned())
    );
    assert_eq!(
        wsl_mount_to_windows_path("/e/src/app", "/"),
        Ok(r"E:\src\app".to_owned())
    );
    assert_eq!(
        wsl_mount_to_windows_path("/mnt/win/d/project", "/mnt/win"),
        Ok(r"D:\project".to_owned())
    );
}

#[test]
fn translates_wsl_unc_paths_bidirectionally() {
    let from_dollar = windows_unc_to_wsl_path(r"\\wsl$\Ubuntu-24.04\home\dev\repo")
        .expect("wsl$ UNC path must parse");
    assert_eq!(
        from_dollar,
        WslUncPath {
            distro: "Ubuntu-24.04".to_owned(),
            linux_path: "/home/dev/repo".to_owned(),
        }
    );

    let from_localhost = windows_unc_to_wsl_path(r"\\WSL.LOCALHOST\Ubuntu-24.04\home\dev\repo")
        .expect("wsl.localhost UNC path must parse");
    assert_eq!(from_localhost, from_dollar);

    assert_eq!(
        windows_unc_to_wsl_path(r"\\wsl.localhost\Ubuntu-24.04\"),
        Ok(WslUncPath {
            distro: "Ubuntu-24.04".to_owned(),
            linux_path: "/".to_owned(),
        })
    );

    assert_eq!(
        wsl_path_to_windows_unc("Ubuntu-24.04", "/home/dev/repo", WslUncPrefix::WslLocalhost),
        Ok(r"\\wsl.localhost\Ubuntu-24.04\home\dev\repo".to_owned())
    );
    assert_eq!(
        wsl_path_to_windows_unc("Ubuntu-24.04", "/home/dev/repo", WslUncPrefix::WslDollar),
        Ok(r"\\wsl$\Ubuntu-24.04\home\dev\repo".to_owned())
    );
    assert_eq!(
        wsl_path_to_windows_unc("Ubuntu-24.04", "/", WslUncPrefix::WslLocalhost),
        Ok(r"\\wsl.localhost\Ubuntu-24.04\".to_owned())
    );

    assert_eq!(
        normalize_windows_to_wsl(r"C:\Users\dev", DEFAULT_WSL_MOUNT_ROOT),
        Ok(WindowsToWslResult::MountPath("/mnt/c/Users/dev".to_owned()))
    );
    assert_eq!(
        normalize_windows_to_wsl(r"\\wsl$\Ubuntu-24.04\home\dev", DEFAULT_WSL_MOUNT_ROOT),
        Ok(WindowsToWslResult::DistroPath(WslUncPath {
            distro: "Ubuntu-24.04".to_owned(),
            linux_path: "/home/dev".to_owned(),
        }))
    );
}

#[test]
fn rejects_adversarial_paths_traversals_invalid_distros_and_non_wsl_unc() {
    assert_eq!(
        windows_drive_to_wsl_path("C:\\Users\\dev\0", DEFAULT_WSL_MOUNT_ROOT),
        Err(WslError::ContainsNulByte)
    );
    assert_eq!(
        wsl_mount_to_windows_path("/mnt/c/Users\n/dev", DEFAULT_WSL_MOUNT_ROOT),
        Err(WslError::ControlCharacter)
    );
    assert_eq!(
        windows_unc_to_wsl_path("\\\\wsl$\\Ubuntu\x1b\\home"),
        Err(WslError::ControlCharacter)
    );

    assert_eq!(
        windows_drive_to_wsl_path(r"C:\Users\..\Windows\System32", DEFAULT_WSL_MOUNT_ROOT),
        Err(WslError::PathTraversal)
    );
    assert_eq!(
        wsl_mount_to_windows_path("/mnt/c/Users/../etc/passwd", DEFAULT_WSL_MOUNT_ROOT),
        Err(WslError::PathTraversal)
    );
    assert_eq!(
        windows_unc_to_wsl_path(r"\\wsl$\Ubuntu-24.04\home\..\root"),
        Err(WslError::PathTraversal)
    );
    assert_eq!(
        wsl_path_to_windows_unc("Ubuntu-24.04", "/home/../etc", WslUncPrefix::WslLocalhost),
        Err(WslError::PathTraversal)
    );

    for bad in [
        "Ubuntu/24",
        r"Ubuntu\24",
        "C:",
        "..",
        ".",
        "-e",
        "",
        "Ubuntu 24",
    ] {
        assert!(
            validate_distro_name(bad).is_err(),
            "distro name {bad:?} must be rejected"
        );
        assert!(
            wsl_path_to_windows_unc(bad, "/home/dev", WslUncPrefix::WslLocalhost).is_err(),
            "UNC build with bad distro {bad:?} must fail"
        );
    }

    for bad_unc in [
        r"\\server\share\repo",
        r"\\?\C:\Users\dev",
        r"\\.\pipe\docker_engine",
        r"\\\wsl$\Ubuntu\home",
        "//wsl$/Ubuntu/home",
    ] {
        assert!(
            windows_unc_to_wsl_path(bad_unc).is_err(),
            "non-WSL UNC {bad_unc:?} must be rejected"
        );
        assert!(
            normalize_windows_to_wsl(bad_unc, DEFAULT_WSL_MOUNT_ROOT).is_err(),
            "normalize must reject {bad_unc:?}"
        );
    }

    assert!(windows_drive_to_wsl_path("C:Users\\dev", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(windows_drive_to_wsl_path("C:", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(windows_drive_to_wsl_path(r"C:\Users\file.txt:ads", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(wsl_mount_to_windows_path("/mnt2/c/Users", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(wsl_mount_to_windows_path("/mnt/cd/Users", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(wsl_mount_to_windows_path(r"/mnt/c/Users\evil", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(wsl_mount_to_windows_path("/mnt/c/file:ads", DEFAULT_WSL_MOUNT_ROOT).is_err());
    assert!(wsl_mount_to_windows_path("/mnt/c/Users", "mnt").is_err());
    assert!(wsl_mount_to_windows_path("/mnt/c/Users", "/mnt/..").is_err());

    // Win32 forbidden filename/wildcard characters (<, >, ", |, ?, *) must fail closed.
    for bad_win in [
        r"C:\Users\bad*name?\file",
        r#"C:\Users\bad"quote\file"#,
        r"C:\Users\a<b>c\file",
        r"C:\Users\pipe|char\file",
    ] {
        assert!(
            windows_drive_to_wsl_path(bad_win, DEFAULT_WSL_MOUNT_ROOT).is_err(),
            "forbidden Win32 char path {bad_win:?} must fail"
        );
    }
    assert!(
        wsl_mount_to_windows_path("/mnt/c/Users/bad<name>|\"*?", DEFAULT_WSL_MOUNT_ROOT).is_err()
    );
    assert!(
        wsl_path_to_windows_unc(
            "Ubuntu-24.04",
            "/home/dev/bad*?",
            WslUncPrefix::WslLocalhost
        )
        .is_err()
    );
    assert!(windows_unc_to_wsl_path(r"\\wsl$\Ubuntu-24.04\home\dev\bad|name").is_err());
}

#[test]
fn parses_tab_delimited_verbose_output_and_nonzero_empty_probe_status() {
    let tabbed = b"NAME\tSTATE\tVERSION\r\n*\tUbuntu-24.04\tRunning\t2\r\nDebian\tStopped\t1\r\n";
    let parsed = parse_wsl_list_verbose(tabbed).expect("tab-delimited verbose output must parse");
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].is_default);
    assert_eq!(parsed[0].name, "Ubuntu-24.04");
    assert_eq!(parsed[1].version, Some(WslVersion::V1));

    let no_distros = encode_utf16le(
        "Windows Subsystem for Linux has no installed distributions.\r\n",
        true,
    );
    assert_eq!(
        parse_wsl_probe_result(&no_distros, false, "exit code: 0xffffffff")
            .expect("empty distro notice with non-zero exit maps to empty list"),
        Vec::new()
    );
    assert!(matches!(
        parse_wsl_probe_result(b"error: wsl service unavailable\n", false, "exit code: 1"),
        Err(WslError::ProbeFailed(_))
    ));
}

#[test]
fn clamps_probe_timeout_and_resolves_system32_wsl_exe() {
    assert_eq!(
        effective_probe_timeout(Duration::ZERO),
        Duration::from_millis(1)
    );
    assert_eq!(
        effective_probe_timeout(Duration::from_millis(750)),
        Duration::from_millis(750)
    );
    assert_eq!(
        effective_probe_timeout(Duration::from_secs(30)),
        MAX_WSL_PROBE_TIMEOUT
    );
    assert_eq!(
        resolve_wsl_exe_for(Path::new(r"C:\Windows\System32")),
        Path::new(r"C:\Windows\System32").join("wsl.exe")
    );
}

#[test]
fn registry_entries_become_distros_without_a_state() {
    let entry = |guid: &str, name: Option<&str>, version| LxssRegistryEntry {
        guid: guid.to_owned(),
        distribution_name: name.map(str::to_owned),
        version,
    };
    let distros = parse_lxss_registry_entries(
        Some("{AAAA-1}"),
        &[
            entry("{bbbb-2}", Some("Debian"), Some(1)),
            entry("{aaaa-1}", Some("Ubuntu-24.04"), Some(2)),
            entry("{cccc-3}", Some("Newer"), Some(9)),
            // Broken entries hide only themselves: no name, a flag as a name, a repeated name.
            entry("{dddd-4}", None, Some(2)),
            entry("{eeee-5}", Some("--shutdown"), Some(2)),
            entry("{ffff-6}", Some("debian"), Some(2)),
        ],
    );
    let distro = |name: &str, version, is_default| WslDistro {
        name: name.to_owned(),
        state: None,
        version,
        is_default,
    };
    assert_eq!(
        distros,
        vec![
            distro("Debian", Some(WslVersion::V1), false),
            distro("Ubuntu-24.04", Some(WslVersion::V2), true),
            distro("Newer", None, false),
        ]
    );
    assert!(parse_lxss_registry_entries(None, &[]).is_empty());
}

#[test]
fn registry_entries_are_bounded() {
    let entries: Vec<_> = (0..MAX_LXSS_ENTRIES + 5)
        .map(|i| LxssRegistryEntry {
            guid: format!("{{{i}}}"),
            distribution_name: Some(format!("d{i}")),
            version: Some(2),
        })
        .collect();
    assert_eq!(
        parse_lxss_registry_entries(None, &entries).len(),
        MAX_LXSS_ENTRIES
    );
}

#[test]
fn locality_on_windows_names_the_distribution_and_keeps_other_paths_native() {
    let on = |path: &str| classify_path_locality_on(PathHost::Windows, path, "/mnt");
    let unc = Ok(WslPathLocality::WindowsWslUnc {
        distro: "Ubuntu".to_owned(),
        linux_path: "/home/dev/repo".to_owned(),
    });
    for path in [
        r"\\wsl.localhost\Ubuntu\home\dev\repo",
        r"\\WSL$\Ubuntu\home\dev\repo\",
        r"\\?\UNC\wsl.localhost\Ubuntu\home\dev\repo",
        "//wsl.localhost/Ubuntu/home/dev/repo",
    ] {
        assert_eq!(on(path), unc, "{path}");
    }
    for path in [
        r"C:\Users\dev\repo",
        r"\\?\C:\Users\dev\repo",
        r"\\server\share\repo",
        r"\\wsl.localhost.example\share",
    ] {
        assert_eq!(on(path), Ok(WslPathLocality::Native), "{path}");
    }
}

#[test]
fn locality_in_wsl_names_the_drive_and_keeps_linux_paths_native() {
    let on = |path: &str, root: &str| classify_path_locality_on(PathHost::Wsl, path, root);
    assert_eq!(
        on("/mnt/c/Users/dev/repo", "/mnt"),
        Ok(WslPathLocality::WslWindowsDriveMount {
            drive: 'C',
            windows_path: r"C:\Users\dev\repo".to_owned(),
        })
    );
    assert!(on("/d/repo", "/").is_ok_and(|l| l.crosses_bridge()));
    for path in ["/home/dev/repo", "/mnt/data/repo", "/mnt", "/mntc/x"] {
        assert_eq!(on(path, "/mnt"), Ok(WslPathLocality::Native), "{path}");
    }
}

#[test]
fn a_malformed_bridge_path_is_refused_and_never_native() {
    for path in [
        r"\\wsl.localhost\Ubuntu\home\..\etc",
        r"\\wsl.localhost\Ubuntu\file:stream",
        r"\\wsl$\-bad\home",
        "\\\\wsl$\\Ubuntu\\a\0b",
    ] {
        assert!(
            classify_path_locality_on(PathHost::Windows, path, "/mnt").is_err(),
            "{path:?}"
        );
    }
    for path in ["/mnt/c/../../etc", "/mnt/c/a:b", "/mnt/c/a\0b"] {
        assert!(
            classify_path_locality_on(PathHost::Wsl, path, "/mnt").is_err(),
            "{path:?}"
        );
    }
}

#[test]
fn an_ordinary_machine_has_no_slow_paths() {
    for path in ["/mnt/c/repo", r"\\wsl.localhost\Ubuntu\repo"] {
        assert_eq!(
            classify_path_locality_on(PathHost::Other, path, "/mnt"),
            Ok(WslPathLocality::Native)
        );
    }
}

#[tokio::test]
async fn the_active_probe_runs_once_and_a_failure_is_not_kept() {
    let cache = tokio::sync::Mutex::new(None);
    let runs = std::cell::Cell::new(0);
    let failed = cached_probe(&cache, || async {
        runs.set(runs.get() + 1);
        Err(WslError::EmptyInput)
    })
    .await;
    assert!(failed.is_err());
    for _ in 0..3 {
        let distros = cached_probe(&cache, || async {
            runs.set(runs.get() + 1);
            parse_wsl_list_quiet(b"Ubuntu\n")
        })
        .await
        .unwrap();
        assert_eq!(distros.len(), 1);
    }
    assert_eq!(runs.get(), 2, "one failed run, then one kept answer");
}

#[test]
fn state_words_in_distro_names_do_not_indicate_liveness() {
    let rows = parse_wsl_list_verbose(b"* Running-Lab Stopped 2\nStopped Running 2\n").unwrap();
    assert_eq!(rows[0].state, Some(WslDistroState::Stopped));
    assert_eq!(rows[1].state, Some(WslDistroState::Running));
}

#[test]
fn verbatim_share_preserves_spaced_link_paths_without_probing() {
    let path = windows_unc_to_wsl_path(r"\\?\UNC\wsl.localhost\Ubuntu\home\my link\project files")
        .unwrap();
    assert_eq!(path.distro, "Ubuntu");
    assert_eq!(path.linux_path, "/home/my link/project files");
}

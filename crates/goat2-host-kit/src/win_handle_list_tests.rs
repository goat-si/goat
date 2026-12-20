use super::*;

fn decode_utf16_nul(buf: &[u16]) -> String {
    assert_eq!(buf.last(), Some(&0), "must be NUL-terminated");
    String::from_utf16(&buf[..buf.len() - 1]).expect("valid UTF-16")
}

#[test]
fn sanitize_handle_list_drops_invalid_pseudo_and_duplicate_handles() {
    let invalid = (-1isize) as usize;
    let current_thread = (-2isize) as usize;
    let cleaned = sanitize_handle_list(&[0, 0x10, invalid, 0x20, 0x10, current_thread, 0x30, 0]);
    assert_eq!(cleaned, vec![0x10, 0x20, 0x30]);
    assert!(sanitize_handle_list(&[0, invalid, current_thread]).is_empty());
}

#[test]
fn prepare_creation_flags_enforces_no_console_and_gates_extended_startupinfo() {
    assert_eq!(
        prepare_creation_flags(0, true, true),
        WIN_CREATE_NO_WINDOW | WIN_EXTENDED_STARTUPINFO_PRESENT | WIN_CREATE_UNICODE_ENVIRONMENT
    );
    // Empty handle list MUST clear EXTENDED_STARTUPINFO_PRESENT even if caller passed it.
    assert_eq!(
        prepare_creation_flags(WIN_EXTENDED_STARTUPINFO_PRESENT, false, true),
        WIN_CREATE_NO_WINDOW | WIN_CREATE_UNICODE_ENVIRONMENT
    );
    assert_eq!(
        prepare_creation_flags(goat2_engine_api::spawn_guard::CREATE_SUSPENDED, true, false),
        WIN_CREATE_NO_WINDOW
            | WIN_EXTENDED_STARTUPINFO_PRESENT
            | goat2_engine_api::spawn_guard::CREATE_SUSPENDED
    );
    // Mutually exclusive console flags (DETACHED_PROCESS | CREATE_NEW_CONSOLE) must be cleared.
    assert_eq!(
        prepare_creation_flags(0x0000_0008 | 0x0000_0010, true, false),
        WIN_CREATE_NO_WINDOW | WIN_EXTENDED_STARTUPINFO_PRESENT
    );
}

#[test]
fn encode_windows_command_line_rejects_bat_and_cmd_scripts() {
    for batch in [
        "tool.bat",
        "tool.cmd",
        r"C:\Tools\RUN.CMD",
        "C:/Tools/deploy.BAT",
        "tool.cmd ",
        "tool.bat.",
        r"C:\dir\helper.cmd . ",
    ] {
        assert!(is_windows_batch_program(batch), "expected batch: {batch:?}");
        let err = encode_windows_command_line(batch, &["& calc".into()]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
    for ok in ["tool.exe", r"C:\bat\tool.exe", "cmd", "batch.com"] {
        assert!(!is_windows_batch_program(ok), "unexpected batch: {ok:?}");
        assert!(encode_windows_command_line(ok, &[]).is_ok());
    }
}

#[test]
fn encode_windows_command_line_quotes_msvc_crt_edge_cases_and_rejects_nul() {
    let wide = encode_windows_command_line(
        r"C:\Program Files\Tool\run.exe",
        &[
            "plain".into(),
            "".into(),
            "two words".into(),
            r#"say "hi""#.into(),
            r"C:\dir with space\".into(),
            r#"a\\\"b"#.into(),
        ],
    )
    .unwrap();
    assert_eq!(
        decode_utf16_nul(&wide),
        r#""C:\Program Files\Tool\run.exe" plain "" "two words" "say \"hi\"" "C:\dir with space\\" "a\\\\\\\"b""#
    );

    assert!(encode_windows_command_line("", &[]).is_err());
    assert!(encode_windows_command_line("app\0.exe", &[]).is_err());
    assert!(encode_windows_command_line("app.exe", &["ok".into(), "bad\0arg".into()]).is_err());
}

#[test]
fn encode_windows_env_block_sorts_case_insensitively_deduplicates_and_handles_drive_cwd() {
    assert_eq!(encode_windows_env_block(&[]).unwrap(), vec![0, 0]);

    let block = encode_windows_env_block(&[
        ("zeta".into(), "1".into()),
        ("Path".into(), r"C:\old".into()),
        ("=C:".into(), r"C:\Users\dev".into()),
        ("PATH".into(), r"C:\new".into()),
        ("Alpha".into(), "ok=val".into()),
        ("한글".into(), "값".into()),
    ])
    .unwrap();
    assert_eq!(&block[block.len() - 2..], &[0, 0]);
    let entries: Vec<String> = block[..block.len() - 2]
        .split(|&u| u == 0)
        .map(|slice| String::from_utf16(slice).unwrap())
        .collect();
    assert_eq!(
        entries,
        vec![
            r"=C:=C:\Users\dev",
            "Alpha=ok=val",
            r"PATH=C:\new",
            "zeta=1",
            "한글=값",
        ]
    );

    assert!(encode_windows_env_block(&[("".into(), "x".into())]).is_err());
    assert!(encode_windows_env_block(&[("BAD=KEY".into(), "x".into())]).is_err());
    assert!(encode_windows_env_block(&[("한=글".into(), "x".into())]).is_err());
    assert!(encode_windows_env_block(&[("K\0".into(), "x".into())]).is_err());
    assert!(encode_windows_env_block(&[("K".into(), "v\0".into())]).is_err());
}

#[test]
fn build_child_env_scrubs_host_credentials_and_hidden_drive_cwd_keys() {
    let env = build_child_env(
        [
            ("PATH".into(), "/usr/bin".into()),
            ("=C:".into(), r"C:\Work".into()),
            ("GOAT2_HOST_TOKEN".into(), "secret-token".into()),
            ("GOAT_MCP_TOKEN".into(), "mcp-secret".into()),
            ("CODEX_APP_TOOLS_TOKEN".into(), "codex-secret".into()),
            ("SAFE_VAR".into(), "keep".into()),
        ],
        true,
        &[("EXTRA".into(), "added".into())],
    );
    assert_eq!(
        env,
        vec![
            ("PATH".into(), "/usr/bin".into()),
            ("SAFE_VAR".into(), "keep".into()),
            ("EXTRA".into(), "added".into()),
        ]
    );
}

#[cfg(unix)]
#[test]
fn spawn_isolated_stdio_child_captures_piped_stdout_and_scrubs_env() {
    use std::io::Read as _;

    let spec = ExplicitHandleSpawnSpec::new("/bin/sh")
        .args([
            "-c",
            "printf '%s|%s' \"$VISIBLE_KEY\" \"${GOAT2_HOST_TOKEN:-unset}\"",
        ])
        .env("VISIBLE_KEY", "hello-isolated")
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Null);
    let mut child = spawn_isolated_stdio_child(&spec).expect("spawn isolated child");
    let mut stdout = child.take_stdout().expect("piped stdout");
    let mut out = String::new();
    stdout.read_to_string(&mut out).expect("read stdout");
    assert_eq!(child.wait_code().expect("wait"), Some(0));
    assert_eq!(out, "hello-isolated|unset");
}

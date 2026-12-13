use super::*;
use std::fs;

#[test]
fn loads_regular_instruction_file_inside_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("AGENTS.md"), "# Workspace Rules\nBe strict.\n").unwrap();

    let loaded = read_workspace_instruction_file(
        &ws,
        Path::new("AGENTS.md"),
        WORKSPACE_INSTRUCTION_MAX_BYTES,
    )
    .unwrap();
    assert_eq!(loaded.content, "# Workspace Rules\nBe strict.\n");
    assert_eq!(loaded.content_hash.len(), 64);
    assert_eq!(
        loaded.canonical_path,
        fs::canonicalize(ws.join("AGENTS.md")).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn allows_in_root_symlinks_and_rejects_escaping_symlinks_fail_closed() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::create_dir_all(ws.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();

    fs::write(ws.join("docs/RULES.md"), "IN_ROOT_RULES").unwrap();
    fs::write(outside.join("SECRET.md"), "OUTSIDE_SECRET_CANARY").unwrap();

    // 1. In-root relative symlink: ws/AGENTS.md -> docs/RULES.md (ALLOWED)
    symlink("docs/RULES.md", ws.join("AGENTS.md")).unwrap();
    let loaded = read_workspace_instruction_file(&ws, Path::new("AGENTS.md"), 20_000).unwrap();
    assert_eq!(loaded.content, "IN_ROOT_RULES");

    // 2. Nested in-root relative symlink: ws/sub/AGENTS.md -> ../docs/RULES.md (ALLOWED)
    symlink("../docs/RULES.md", ws.join("sub/AGENTS.md")).unwrap();
    let nested = read_workspace_instruction_file(&ws, Path::new("sub/AGENTS.md"), 20_000).unwrap();
    assert_eq!(nested.content, "IN_ROOT_RULES");

    // 3. Direct escaping symlink: ws/ESCAPE.md -> ../outside/SECRET.md (REJECTED)
    symlink(outside.join("SECRET.md"), ws.join("ESCAPE.md")).unwrap();
    let err = read_workspace_instruction_file(&ws, Path::new("ESCAPE.md"), 20_000).unwrap_err();
    assert!(
        matches!(err, InstructionLoadError::SymlinkEscape),
        "{err:?}"
    );

    // 4. Chained symlink escape: ws/CHAIN.md -> ws/HOP.md -> outside/SECRET.md (REJECTED)
    symlink(outside.join("SECRET.md"), ws.join("HOP.md")).unwrap();
    symlink("HOP.md", ws.join("CHAIN.md")).unwrap();
    let err = read_workspace_instruction_file(&ws, Path::new("CHAIN.md"), 20_000).unwrap_err();
    assert!(
        matches!(err, InstructionLoadError::SymlinkEscape),
        "{err:?}"
    );

    // 5. Prefix-confusion sibling directory escape: ws-evil/AGENTS.md must NEVER match ws/!
    let ws_evil = tmp.path().join("ws-evil");
    fs::create_dir_all(&ws_evil).unwrap();
    fs::write(ws_evil.join("AGENTS.md"), "EVIL_SIBLING").unwrap();
    symlink(ws_evil.join("AGENTS.md"), ws.join("SIBLING.md")).unwrap();
    let err = read_workspace_instruction_file(&ws, Path::new("SIBLING.md"), 20_000).unwrap_err();
    assert!(
        matches!(err, InstructionLoadError::SymlinkEscape),
        "{err:?}"
    );

    // 6. Symlink to directory (REJECTED)
    symlink("docs", ws.join("DIR_LINK.md")).unwrap();
    let err = read_workspace_instruction_file(&ws, Path::new("DIR_LINK.md"), 20_000).unwrap_err();
    assert!(matches!(err, InstructionLoadError::NotAFile), "{err:?}");

    // 7. Symlink loop (REJECTED fail-closed)
    symlink("LOOP_B.md", ws.join("LOOP_A.md")).unwrap();
    symlink("LOOP_A.md", ws.join("LOOP_B.md")).unwrap();
    assert!(read_workspace_instruction_file(&ws, Path::new("LOOP_A.md"), 20_000).is_err());

    // 8. Dangling symlink (REJECTED fail-closed)
    symlink(outside.join("MISSING.md"), ws.join("DANGLING.md")).unwrap();
    assert!(read_workspace_instruction_file(&ws, Path::new("DANGLING.md"), 20_000).is_err());

    // 9. discover_workspace_instruction_files deduplicates CLAUDE.md -> AGENTS.md
    symlink("AGENTS.md", ws.join("CLAUDE.md")).unwrap();
    let discovered =
        discover_workspace_instruction_files(&ws, &["AGENTS.md", "CLAUDE.md", "ESCAPE.md"], 20_000);
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].content, "IN_ROOT_RULES");
}

#[cfg(unix)]
#[test]
fn fifo_instruction_target_fails_immediately_without_hanging() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    let fifo = ws.join("AGENTS.md");
    let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed");

    let err = read_workspace_instruction_file(&ws, Path::new("AGENTS.md"), 20_000).unwrap_err();
    assert!(matches!(err, InstructionLoadError::NotAFile), "{err:?}");
}

#[test]
fn rejects_traversal_oversized_and_invalid_utf8_files() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("BIG.md"), "x".repeat(20_001)).unwrap();
    fs::write(ws.join("BAD.md"), [0xffu8, 0xfe, 0xfd]).unwrap();

    assert!(matches!(
        read_workspace_instruction_file(&ws, Path::new("../outside.md"), 20_000),
        Err(InstructionLoadError::InvalidPath | InstructionLoadError::SymlinkEscape)
    ));
    assert!(matches!(
        read_workspace_instruction_file(&ws, Path::new("BIG.md"), 20_000),
        Err(InstructionLoadError::TooLarge { max_bytes: 20_000 })
    ));
    assert!(matches!(
        read_workspace_instruction_file(&ws, Path::new("BAD.md"), 20_000),
        Err(InstructionLoadError::InvalidUtf8)
    ));
}

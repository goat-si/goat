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

#[cfg(unix)]
#[test]
fn a_root_or_ancestor_swapped_for_a_symlink_after_the_check_is_not_followed() {
    use std::os::unix::fs::symlink;

    // Work from the canonical temp folder: on macOS the temp path itself sits behind a symlink.
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let real_ws = base.join("real-ws");
    fs::create_dir_all(&real_ws).unwrap();
    fs::write(real_ws.join("AGENTS.md"), "outside the checked root\n").unwrap();

    // The checked root path is now a symlink (as if swapped after canonicalize).
    let swapped_root = base.join("ws");
    symlink(&real_ws, &swapped_root).unwrap();
    let err = open_confined_regular_file(&swapped_root, &swapped_root.join("AGENTS.md"))
        .expect_err("a symlinked root must not be followed");
    assert!(!matches!(err, InstructionLoadError::NotFound), "{err:?}");

    // Same for a symlinked ancestor of the root.
    let real_parent = base.join("real-parent");
    fs::create_dir_all(real_parent.join("ws")).unwrap();
    fs::write(
        real_parent.join("ws/AGENTS.md"),
        "behind an ancestor link\n",
    )
    .unwrap();
    let parent_link = base.join("parent");
    symlink(&real_parent, &parent_link).unwrap();
    let root = parent_link.join("ws");
    assert!(open_confined_regular_file(&root, &root.join("AGENTS.md")).is_err());

    // The real, symlink-free path still opens.
    assert!(open_confined_regular_file(&real_ws, &real_ws.join("AGENTS.md")).is_ok());
}

#[cfg(unix)]
#[test]
fn a_traverse_only_ancestor_does_not_block_the_walk() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let gate = base.join("gate");
    let ws = gate.join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("AGENTS.md"), "behind a traverse-only folder\n").unwrap();
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o311)).unwrap();
    let loaded = read_workspace_instruction_file(
        &ws,
        Path::new("AGENTS.md"),
        WORKSPACE_INSTRUCTION_MAX_BYTES,
    );
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(loaded.unwrap().content, "behind a traverse-only folder\n");
}

#[test]
fn a_long_file_keeps_its_beginning_within_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let read = |text: &str, max: usize| {
        std::fs::write(dir.path().join("AGENTS.md"), text).unwrap();
        read_workspace_instruction_head(dir.path(), Path::new("AGENTS.md"), max).unwrap()
    };
    // Exactly at the limit: whole, without a notice.
    let max = WORKSPACE_INSTRUCTION_CLIP_BYTES;
    let whole = "a".repeat(max);
    let head = read(&whole, max);
    assert!(!head.is_clipped());
    assert_eq!(head.into_prompt_text(), whole);
    // One byte over, in one line, in lines and in three-byte characters.
    for text in [
        "a".repeat(max + 1),
        "- keep this rule\n".repeat(max / 10),
        "규".repeat(max / 3 + 1),
        "규칙\n".repeat(max / 5),
    ] {
        let head = read(&text, max);
        assert!(head.is_clipped());
        assert!(text.starts_with(&head.text));
        assert!(head.text.len() > max * 9 / 10, "{}", head.text.len());
        let kept = head.text.len();
        let prompt = head.into_prompt_text();
        assert!(prompt.len() <= max, "{}", prompt.len());
        assert!(prompt.ends_with(&format!(
            "[Truncated by GOAT: the first {kept} of {} bytes are shown. The rest was left out.]",
            text.len()
        )));
        assert_eq!(read(&text, max).into_prompt_text(), prompt);
    }
    assert!(
        read(&"- keep this rule\n".repeat(max / 10), max)
            .text
            .ends_with("- keep this rule")
    );
}

#[test]
fn a_long_file_that_is_not_text_is_refused() {
    let mut bytes = b"rules\n".repeat(10_000);
    bytes[100] = 0xff;
    assert!(matches!(
        read_head(bytes.as_slice(), bytes.len() as u64, 20_000),
        Err(InstructionLoadError::InvalidUtf8)
    ));
}

#[test]
fn reading_stops_after_the_limit_even_if_the_file_grows() {
    struct Growing(usize);
    impl Read for Growing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            buf.fill(b'x');
            Ok(buf.len())
        }
    }
    let mut growing = Growing(0);
    let head = read_head(&mut growing, 5, 20_000).unwrap();
    assert_eq!(growing.0, 20_001);
    assert!(head.is_clipped());
    assert!(head.into_prompt_text().len() <= 20_000);
}

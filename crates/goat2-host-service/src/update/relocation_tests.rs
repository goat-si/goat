use super::*;
use std::time::{Duration, UNIX_EPOCH};

fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

#[test]
fn rejects_unsafe_versions_binary_names_and_digests() {
    let valid_sha = sha256_bytes(b"host-binary-v1");
    let root = Path::new("/tmp/reloc-root");

    // Valid inputs normalize cleanly.
    let path = relocated_binary_path(root, "1.2.3-rc.1+build.4", "goat2-host.exe", &valid_sha)
        .expect("valid path");
    assert_eq!(
        path,
        root.join("1.2.3-rc.1+build.4")
            .join(format!("goat2-host-{}.exe", &valid_sha[..16]))
    );
    let path_bare = relocated_binary_path(root, "1.2.3", "goat2-host", &valid_sha.to_uppercase())
        .expect("uppercase hex normalized");
    assert_eq!(
        path_bare,
        root.join("1.2.3")
            .join(format!("goat2-host-{}.exe", &valid_sha[..16]))
    );

    // Unsafe versions.
    for bad_ver in [
        "",
        ".",
        "..",
        ".hidden",
        "1.0.",
        "1.0 ",
        "a/b",
        "a\\b",
        "a..b",
        "c:1.0",
        "1.0\0x",
        "CON",
        "con.1",
        "PRN",
        "aux.txt",
        "NUL",
        "COM1",
        "com9.2",
        "LPT1",
        "lpt0",
        "bad name",
        "1.0%PATH%",
        &"a".repeat(MAX_COMPONENT_LEN + 1),
    ] {
        assert!(
            sanitize_version(bad_ver).is_err(),
            "expected bad version rejected: {bad_ver:?}"
        );
    }

    // Unsafe binary names.
    for bad_bin in [
        "",
        ".",
        "..",
        ".exe",
        "goat2-host.exe.exe",
        "dir/goat2-host",
        "dir\\goat2-host",
        "C:goat2-host",
        "goat2\0host",
        "goat2-host.",
        "goat2-host ",
        "CON",
        "CON.exe",
        "aux.exe",
        "NUL.1.exe",
        "LPT3.exe",
        "goat2+host",
        "goat2%host",
        &"b".repeat(MAX_COMPONENT_LEN + 1),
    ] {
        assert!(
            sanitize_bin_name(bad_bin).is_err(),
            "expected bad bin rejected: {bad_bin:?}"
        );
    }

    // Unsafe SHA-256 digests.
    for bad_sha in [
        "",
        "0123456789abcdef",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        &format!("{}g", &valid_sha[..63]),
        &format!("{}\0", &valid_sha[..63]),
    ] {
        assert!(
            validate_digest_hex(bad_sha).is_err(),
            "expected bad sha rejected: {bad_sha:?}"
        );
    }
}

#[test]
fn atomic_relocation_verifies_sha256_is_idempotent_and_rejects_mismatch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("relocated");
    let payload_v1 = b"MZ-goat2-host-binary-v1";
    let sha_v1 = sha256_bytes(payload_v1);
    let src = dir.path().join("goat2-host.exe");
    fs::write(&src, payload_v1).expect("write src");

    // Wrong digest fails before publishing and cleans up temp file.
    let wrong_sha = sha256_bytes(b"other");
    let err = relocate_binary(&root, "1.0.0", "goat2-host", &src, &wrong_sha)
        .expect_err("wrong sha must fail");
    assert!(err.contains("SHA-256 mismatch"), "{err}");
    let ver_dir = root.join("1.0.0");
    let leftover: Vec<_> = fs::read_dir(&ver_dir)
        .expect("read ver_dir")
        .filter_map(Result::ok)
        .collect();
    assert!(leftover.is_empty(), "temp file leaked: {leftover:?}");

    // Valid digest stages atomically to <root>/<version>/<bin>-<sha256[:16]>.exe.
    let first = relocate_binary(&root, "1.0.0", "goat2-host", &src, &sha_v1).expect("first reloc");
    assert!(!first.already_existed);
    assert_eq!(
        first.path,
        root.join("1.0.0")
            .join(format!("goat2-host-{}.exe", &sha_v1[..16]))
    );
    assert_eq!(fs::read(&first.path).expect("read relocated"), payload_v1);

    // Repeating with identical content is idempotent without rewriting the binary.
    let second =
        relocate_binary(&root, "1.0.0", "goat2-host", &src, &sha_v1).expect("idempotent reloc");
    assert!(second.already_existed);
    assert_eq!(second.path, first.path);

    // Different content in the same version installs cleanly side-by-side under a distinct hash.
    let payload_v1b = b"MZ-goat2-host-binary-v1-rebuilt";
    let sha_v1b = sha256_bytes(payload_v1b);
    fs::write(&src, payload_v1b).expect("write v1b");
    let side_by_side =
        relocate_binary(&root, "1.0.0", "goat2-host", &src, &sha_v1b).expect("side-by-side reloc");
    assert!(!side_by_side.already_existed);
    assert_ne!(side_by_side.path, first.path);
    assert!(first.path.is_file());
    assert!(side_by_side.path.is_file());

    // Tampered existing target at the same filename fails without overwriting.
    fs::write(&first.path, b"corrupted").expect("corrupt target");
    fs::write(&src, payload_v1).expect("restore src");
    let err = relocate_binary(&root, "1.0.0", "goat2-host", &src, &sha_v1)
        .expect_err("corrupted target must error");
    assert!(err.contains("checksum mismatch"), "{err}");
    assert_eq!(
        fs::read(&first.path).expect("read corrupted"),
        b"corrupted",
        "must never overwrite an existing relocated target in place"
    );
}

#[test]
fn pointer_handoff_and_windows_shim_rendering_enforce_safety() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("relocated");
    let payload = b"MZ-goat2-host-v2";
    let sha = sha256_bytes(payload);
    let src = dir.path().join("goat2-host.exe");
    fs::write(&src, payload).expect("write src");

    let relocated = relocate_binary(&root, "2.0.0", "goat2-host", &src, &sha).expect("relocate");
    let ptr = handoff_active_pointer(&root, &relocated).expect("handoff pointer");
    assert_eq!(ptr.version, "2.0.0");
    assert_eq!(ptr.bin, "goat2-host");
    assert_eq!(ptr.sha256, sha);
    assert_eq!(
        read_active_pointer(&root).expect("read ptr"),
        Some(ptr.clone())
    );

    // Render hardened Windows .cmd shim.
    let shim = render_windows_launcher_shim(&format!("{RELOCATED_DIR}/{}", ptr.relative_path))
        .expect("render shim");
    assert!(shim.starts_with(SHIM_MARKER));
    assert!(shim.contains(&format!(
        "\"%~dp0..\\relocated\\2.0.0\\goat2-host-{}.exe\" %*",
        &sha[..16]
    )));

    // Reject cmd.exe metacharacters and traversal in shim targets.
    for bad in [
        "",
        "relocated/../evil.exe",
        "relocated/1.0/%COMSPEC%.exe",
        "relocated/1.0/!VAR!.exe",
        "relocated/1.0/a\"b.exe",
        "relocated/1.0/a&calc.exe",
        "relocated/1.0/a\r\ncalc.exe",
        "relocated/1.0/a|b.exe",
    ] {
        assert!(
            render_windows_launcher_shim(bad).is_err(),
            "shim accepted unsafe path: {bad:?}"
        );
    }

    // Tampered pointer fails closed on read.
    fs::write(
        root.join(ACTIVE_POINTER_FILE),
        br#"{"version":"2.0.0","bin":"goat2-host","sha256":"0000000000000000000000000000000000000000000000000000000000000000","relativePath":"../evil.exe"}"#,
    )
    .expect("tamper pointer");
    assert!(read_active_pointer(&root).is_err());
}

#[test]
fn bounded_pruning_preserves_active_exe_latest_n_and_ignores_busy_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("relocated");
    let mut paths = Vec::new();

    // Create 5 generations v1..v5.
    for i in 1..=5 {
        let ver = format!("1.0.{i}");
        let payload = format!("MZ-host-v{i}");
        let sha = sha256_bytes(payload.as_bytes());
        let src = dir.path().join(format!("src-{i}.exe"));
        fs::write(&src, payload.as_bytes()).expect("write src");
        let rel = relocate_binary(&root, &ver, "goat2-host", &src, &sha).expect("reloc");
        paths.push(rel);
    }

    // Point active pointer at v5; protect v1 with different case (simulating Windows case-insensitive
    // canonical path comparison); simulate v2 locked with Windows ERROR_SHARING_VIOLATION (32).
    handoff_active_pointer(&root, &paths[4]).expect("handoff v5");
    let active_v1_upper = PathBuf::from(paths[0].path.to_string_lossy().to_ascii_uppercase());
    let locked_v2 = paths[1].path.clone();

    // Keep latest 2 generations (v5, v4); v3 should be pruned, v2 skipped as busy, v1 preserved by active path.
    let opts = PruneOptions {
        keep_generations: 2,
        protected_paths: &[active_v1_upper.as_path()],
        now: UNIX_EPOCH + Duration::from_secs(1_800_000_000),
        case_insensitive: true,
        is_windows: true,
    };
    let report = prune_generations_with(
        &root,
        &opts,
        |p| {
            if p == locked_v2 {
                Err(io::Error::from_raw_os_error(32))
            } else {
                fs::remove_file(p)
            }
        },
        |p| fs::remove_dir(p),
    );

    assert!(!report.aborted_unreadable_pointer);
    assert!(paths[0].path.is_file(), "v1 active exe must be preserved");
    assert!(paths[1].path.is_file(), "v2 locked binary stays on disk");
    assert_eq!(report.skipped_busy, vec![locked_v2]);
    assert!(
        !paths[2].path.exists(),
        "v3 obsolete generation must be pruned"
    );
    assert!(!root.join("1.0.3").exists(), "v3 dir must be removed");
    assert!(paths[3].path.is_file(), "v4 within keep_generations");
    assert!(
        paths[4].path.is_file(),
        "v5 within keep_generations & pointer"
    );

    // Verify raw OS error code gating is host-independent: Windows codes 5/32/33 are ignorable
    // only on Windows (on Unix 5/32/33 are EIO/EPIPE/EDOM), while ErrorKind::PermissionDenied
    // and ErrorKind::ResourceBusy are ignorable on all platforms.
    for code in [5, 32, 33] {
        assert!(is_ignorable_busy_code(code, true), "win code {code}");
        assert!(
            !is_ignorable_busy_code(code, false),
            "win code {code} must not match Unix"
        );
    }
    #[cfg(unix)]
    {
        assert!(is_ignorable_busy_code(libc::EBUSY, false));
        assert!(is_ignorable_busy_code(libc::ETXTBSY, false));
        assert!(!is_ignorable_busy_error(
            &io::Error::from_raw_os_error(5),
            false
        ));
        assert!(!is_ignorable_busy_error(
            &io::Error::from_raw_os_error(32),
            false
        ));
    }
    assert!(is_ignorable_busy_error(
        &io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
        false
    ));
    assert!(is_ignorable_busy_error(
        &io::Error::new(io::ErrorKind::ResourceBusy, "busy"),
        true
    ));

    // Verify corrupt .active-binary.json fails closed (aborts pruning, deletes nothing).
    fs::write(root.join(ACTIVE_POINTER_FILE), b"{not valid json").expect("corrupt ptr");
    let fail_closed = prune_generations(
        &root,
        &PruneOptions {
            keep_generations: 0,
            protected_paths: &[],
            now: UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            case_insensitive: true,
            is_windows: true,
        },
    );
    assert!(fail_closed.aborted_unreadable_pointer);
    assert!(fail_closed.removed_files.is_empty());
    assert!(paths[4].path.is_file(), "fail-closed must not delete v5");
}

#[test]
fn relocation_handoff_is_strictly_gated_on_actual_activation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let prefix = dir.path();
    let v1_dir = prefix.join("versions/1.0.0");
    let v2_dir = prefix.join("versions/2.0.0");
    fs::create_dir_all(&v1_dir).expect("mkdir v1");
    fs::create_dir_all(&v2_dir).expect("mkdir v2");

    let b1 = b"MZ-v1";
    let b2 = b"MZ-v2";
    fs::write(v1_dir.join("goat2-host.exe"), b1).expect("write v1");
    fs::write(v2_dir.join("goat2-host.exe"), b2).expect("write v2");

    let r1 = relocate_staged_host_binary(prefix, "1.0.0", &v1_dir, &sha256_bytes(b1))
        .expect("relocate v1");
    let r2 = relocate_staged_host_binary(prefix, "2.0.0", &v2_dir, &sha256_bytes(b2))
        .expect("relocate v2");

    // Activating v1 writes the pointer.
    super::super::run::finalize_relocation_handoff(prefix, Some(&r1), true);
    let root = relocation_root(prefix);
    assert_eq!(
        read_active_pointer(&root)
            .expect("read v1")
            .map(|p| p.version),
        Some("1.0.0".to_owned())
    );

    // Pending/declined activation of v2 MUST NOT overwrite .active-binary.json!
    super::super::run::finalize_relocation_handoff(prefix, Some(&r2), false);
    assert_eq!(
        read_active_pointer(&root)
            .expect("read still v1")
            .map(|p| p.version),
        Some("1.0.0".to_owned())
    );

    // Actual activation of v2 atomically advances .active-binary.json.
    super::super::run::finalize_relocation_handoff(prefix, Some(&r2), true);
    assert_eq!(
        read_active_pointer(&root)
            .expect("read v2")
            .map(|p| p.version),
        Some("2.0.0".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn rejects_symlink_source_target_and_root() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let real_src = dir.path().join("real.exe");
    fs::write(&real_src, b"payload").expect("write");
    let sha = sha256_bytes(b"payload");

    let sym_src = dir.path().join("sym.exe");
    symlink(&real_src, &sym_src).expect("symlink src");
    let root = dir.path().join("relocated");
    assert!(relocate_binary(&root, "1.0.0", "goat2-host", &sym_src, &sha).is_err());

    // Symlink root rejected.
    let real_dir = dir.path().join("real-root");
    fs::create_dir(&real_dir).expect("mkdir");
    let sym_root = dir.path().join("sym-root");
    symlink(&real_dir, &sym_root).expect("symlink root");
    assert!(relocate_binary(&sym_root, "1.0.0", "goat2-host", &real_src, &sha).is_err());

    // Symlink target rejected.
    let ver_dir = root.join("1.0.0");
    fs::create_dir_all(&ver_dir).expect("mkdir");
    let target = relocated_binary_path(&root, "1.0.0", "goat2-host", &sha).expect("path");
    symlink(&real_src, &target).expect("symlink target");
    assert!(relocate_binary(&root, "1.0.0", "goat2-host", &real_src, &sha).is_err());
}

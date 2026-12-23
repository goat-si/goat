use super::*;
use tempfile::TempDir;

#[test]
fn fails_closed_without_roots_and_allows_regular_files_within_root() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let nested = root.path().join("sub");
    fs::create_dir_all(&nested).unwrap();
    let good = nested.join("ok.txt");
    fs::write(&good, "hello").unwrap();
    let bad_outside = outside.path().join("secret.txt");
    fs::write(&bad_outside, "secret").unwrap();

    // Empty roots -> always rejected
    assert!(validate_upload_file_path(good.to_str().unwrap(), &[]).is_err());

    // Inside root -> allowed & canonicalized
    let verified = validate_upload_file_path(good.to_str().unwrap(), &[root.path().to_path_buf()])
        .expect("regular file inside root should pass");
    assert_eq!(verified, canonicalize_clean(&good).unwrap());

    // Outside root -> rejected
    assert!(
        validate_upload_file_path(bad_outside.to_str().unwrap(), &[root.path().to_path_buf()])
            .is_err()
    );

    // Traversal via .. -> rejected
    let traversal = format!(
        "{}/sub/../../{}/secret.txt",
        root.path().display(),
        outside.path().file_name().unwrap().to_string_lossy()
    );
    assert!(validate_upload_file_path(&traversal, &[root.path().to_path_buf()]).is_err());

    // Relative path, directory, nonexistent -> rejected
    assert!(validate_upload_file_path("sub/ok.txt", &[root.path().to_path_buf()]).is_err());
    assert!(
        validate_upload_file_path(nested.to_str().unwrap(), &[root.path().to_path_buf()]).is_err()
    );
    assert!(
        validate_upload_file_path(
            root.path().join("missing.txt").to_str().unwrap(),
            &[root.path().to_path_buf()]
        )
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn rejects_leaf_and_directory_symlinks_with_o_nofollow() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let inside_real = root.path().join("real.txt");
    fs::write(&inside_real, "inside").unwrap();
    let outside_real = outside.path().join("passwd.txt");
    fs::write(&outside_real, "secret").unwrap();

    let escape_leaf = root.path().join("escape.txt");
    symlink(&outside_real, &escape_leaf).unwrap();
    assert!(
        validate_upload_file_path(escape_leaf.to_str().unwrap(), &[root.path().to_path_buf()])
            .is_err()
    );

    let internal_leaf = root.path().join("alias.txt");
    symlink(&inside_real, &internal_leaf).unwrap();
    assert!(
        validate_upload_file_path(
            internal_leaf.to_str().unwrap(),
            &[root.path().to_path_buf()]
        )
        .is_err()
    );

    let dir_link = root.path().join("linked-dir");
    symlink(outside.path(), &dir_link).unwrap();
    let via_dir_link = dir_link.join("passwd.txt");
    assert!(
        validate_upload_file_path(via_dir_link.to_str().unwrap(), &[root.path().to_path_buf()])
            .is_err()
    );
}

#[test]
fn rejects_secret_files_and_symlinked_roots_fail_closed() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let outside_file = outside.path().join("private.txt");
    fs::write(&outside_file, "private").unwrap();

    // Non-secret template remains uploadable.
    let template = root.path().join(".env.example");
    fs::write(&template, "PORT=3000\n").unwrap();
    assert!(
        validate_upload_file_path(template.to_str().unwrap(), &[root.path().to_path_buf()]).is_ok()
    );

    // Secret / credential files inside an otherwise allowed root must fail closed.
    let secret_cases = [
        ".env",
        ".env.local",
        ".env.production",
        ".ssh/id_rsa",
        ".ssh/id_ed25519",
        ".aws/credentials",
        "certs/server.key",
        "certs/client.pem",
        "certs/bundle.p12",
        ".npmrc",
        ".netrc",
        ".git-credentials",
        "host.json",
        "secrets.json",
        "credentials.json",
        ".git/config",
        ".config/gh/hosts.yml",
    ];
    for rel in secret_cases {
        let p = root.path().join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, "sensitive").unwrap();
        assert!(
            validate_upload_file_path(p.to_str().unwrap(), &[root.path().to_path_buf()]).is_err(),
            "expected secret file {rel} to be rejected"
        );
    }

    // Raw system temp dir is never admitted as an upload root.
    let raw_tmp = std::env::temp_dir();
    assert!(
        validate_upload_file_path(template.to_str().unwrap(), &[raw_tmp]).is_err(),
        "raw system temp dir must never be admitted"
    );

    // Symlinked allowed root escaping outside must fail closed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let holder = TempDir::new().unwrap();
        let linked_root = holder.path().join("linked-root");
        symlink(outside.path(), &linked_root).unwrap();
        let target = linked_root.join("private.txt");
        assert!(
            validate_upload_file_path(target.to_str().unwrap(), &[linked_root]).is_err(),
            "symlinked root must never be admitted"
        );
    }
}

#[test]
fn agent_downloads_bucket_is_deterministic_and_traversal_safe() {
    // Golden vectors mirrored in apps/desktop/src/preview/Downloads.test.ts.
    assert_eq!(
        agent_downloads_bucket("thr_abc123"),
        "t-thr_abc123-36575414247d"
    );
    assert_eq!(
        agent_downloads_bucket("repl-session:repl-42"),
        "t-repl-session_rep-60d1cf6af9f9"
    );
    assert_eq!(
        agent_downloads_bucket("../../etc/passwd"),
        "t-etc_passwd-3754d6cb3a38"
    );

    let traversal = agent_downloads_bucket("../../etc/passwd");
    assert!(!traversal.contains('/'));
    assert!(!traversal.contains(".."));
    assert!(!traversal.starts_with('.'));

    let reserved = agent_downloads_bucket("CON");
    assert!(reserved.starts_with("t-con-"));
}

#[test]
fn resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling()
 {
    let base = TempDir::new().unwrap();
    let home = base.path().join("home");
    let data_dir = home.join(".goat2-test");
    let scratch_parent = home.join(".cache/goat2/scratch");
    let thread_scratch = scratch_parent.join("wt-abc123");
    let workspace = home.join("projects/demo");
    let downloads_personal = home.join("Downloads");
    let desktop_personal = home.join("Desktop");
    let library_personal = home.join("Library/Application Support");
    let ssh_dir = home.join(".ssh");

    for dir in [
        &data_dir,
        &thread_scratch,
        &workspace,
        &downloads_personal,
        &desktop_personal,
        &library_personal,
        &ssh_dir,
    ] {
        fs::create_dir_all(dir).unwrap();
    }

    // Provision a sibling thread's download file that thread A must never access.
    let sibling_dir = provision_thread_agent_downloads_dir(&data_dir, "thr_sibling").unwrap();
    let sibling_file = sibling_dir.join("other.csv");
    fs::write(&sibling_file, "sibling-only").unwrap();

    // Resolve roots for thread A.
    let roots = resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id: "thr_alpha",
        workspace_cwd: Some(&workspace),
        thread_scratch: Some(&thread_scratch),
        scratch_parent: Some(&scratch_parent),
        home: Some(&home),
        data_dir: &data_dir,
    });
    assert_eq!(
        roots.len(),
        3,
        "expected workspace, scratch, and agent-downloads roots: {roots:?}"
    );

    // Files in workspace, scratch, and thread A's agent-downloads are all uploadable.
    let ws_file = workspace.join("input.csv");
    fs::write(&ws_file, "a,b\n1,2\n").unwrap();
    let scratch_file = thread_scratch.join("edited.csv");
    fs::write(&scratch_file, "a,b\n1,3\n").unwrap();
    let dl_file = agent_downloads_dir_for_thread(&data_dir, "thr_alpha").join("export.csv");
    fs::write(&dl_file, "a,b\n4,5\n").unwrap();

    for allowed in [&ws_file, &scratch_file, &dl_file] {
        assert!(
            validate_upload_file_path(allowed.to_str().unwrap(), &roots).is_ok(),
            "expected {allowed:?} to be uploadable"
        );
    }

    // Sibling thread's download, personal ~/Downloads, ~/.ssh, and data_dir host.json are blocked.
    let personal_dl = downloads_personal.join("tax.pdf");
    fs::write(&personal_dl, "private").unwrap();
    let ssh_key = ssh_dir.join("id_ed25519");
    fs::write(&ssh_key, "private-key").unwrap();
    let host_json = data_dir.join("host.json");
    fs::write(&host_json, "{}").unwrap();
    let ws_env = workspace.join(".env");
    fs::write(&ws_env, "SECRET=1").unwrap();

    for blocked in [&sibling_file, &personal_dl, &ssh_key, &host_json, &ws_env] {
        assert!(
            validate_upload_file_path(blocked.to_str().unwrap(), &roots).is_err(),
            "expected {blocked:?} to be rejected"
        );
    }

    // Broad/personal/internal workspace roots are dropped fail-closed.
    for bad_ws in [
        home.as_path(),
        downloads_personal.as_path(),
        desktop_personal.as_path(),
        library_personal.as_path(),
        ssh_dir.as_path(),
        data_dir.as_path(),
    ] {
        let filtered = resolve_thread_upload_roots(ThreadUploadRootInput {
            thread_id: "thr_alpha",
            workspace_cwd: Some(bad_ws),
            thread_scratch: None,
            scratch_parent: None,
            home: Some(&home),
            data_dir: &data_dir,
        });
        assert_eq!(
            filtered.len(),
            1,
            "bad workspace {bad_ws:?} must not be admitted; only thread agent-downloads should remain: {filtered:?}"
        );
        assert_eq!(
            filtered[0],
            canonicalize_clean(&agent_downloads_dir_for_thread(&data_dir, "thr_alpha")).unwrap()
        );
    }

    // Personal folder names match in any case on every OS (Linux spells them `~/Downloads`), and a project nested
    // inside one is still a normal workspace.
    let lower_downloads = home.join("downloads");
    let nested_project = downloads_personal.join("project");
    fs::create_dir_all(&lower_downloads).unwrap();
    fs::create_dir_all(&nested_project).unwrap();
    let roots_for = |ws: &Path| {
        resolve_thread_upload_roots(ThreadUploadRootInput {
            thread_id: "thr_alpha",
            workspace_cwd: Some(ws),
            thread_scratch: None,
            scratch_parent: None,
            home: Some(&home),
            data_dir: &data_dir,
        })
    };
    assert_eq!(
        roots_for(&lower_downloads).len(),
        1,
        "~/downloads must not be admitted"
    );
    let nested = roots_for(&nested_project);
    assert_eq!(
        nested.len(),
        2,
        "a project inside ~/Downloads is a workspace: {nested:?}"
    );
    assert_eq!(nested[0], canonicalize_clean(&nested_project).unwrap());

    // Managed worktree inside data_dir/worktrees IS still admitted as a workspace.
    let wt = data_dir.join("worktrees/repo/feat-1");
    fs::create_dir_all(&wt).unwrap();
    let wt_roots = resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id: "thr_alpha",
        workspace_cwd: Some(&wt),
        thread_scratch: None,
        scratch_parent: None,
        home: Some(&home),
        data_dir: &data_dir,
    });
    assert_eq!(
        wt_roots.len(),
        2,
        "managed worktree + agent-downloads: {wt_roots:?}"
    );
}

#[cfg(unix)]
#[test]
fn provisioned_root_symlink_escape_is_blocked_fail_closed() {
    use std::os::unix::fs::symlink;

    let base = TempDir::new().unwrap();
    let home = base.path().join("home");
    let data_dir = home.join(".goat2-test");
    let dl_parent = agent_downloads_root(&data_dir);
    let outside = base.path().join("outside");
    fs::create_dir_all(&dl_parent).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let secret = outside.join("victim.txt");
    fs::write(&secret, "victim").unwrap();

    // Pre-plant a symlink at thread's agent-downloads bucket pointing outside.
    let bucket_link = agent_downloads_dir_for_thread(&data_dir, "thr_evil");
    symlink(&outside, &bucket_link).unwrap();

    assert!(
        provision_thread_agent_downloads_dir(&data_dir, "thr_evil").is_none(),
        "symlinked bucket must not be provisioned or admitted"
    );

    let roots = resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id: "thr_evil",
        workspace_cwd: None,
        thread_scratch: None,
        scratch_parent: None,
        home: Some(&home),
        data_dir: &data_dir,
    });
    assert!(
        roots.is_empty(),
        "escaped root must result in empty roots: {roots:?}"
    );
    assert!(
        validate_upload_file_path(bucket_link.join("victim.txt").to_str().unwrap(), &roots)
            .is_err()
    );
}

#[test]
fn strip_verbatim_and_case_and_data_dir_edge_cases() {
    // Windows verbatim prefix stripping (pure, cross-platform).
    assert_eq!(
        strip_verbatim(r"\\?\C:\Users\dev\file.csv"),
        r"C:\Users\dev\file.csv"
    );
    assert_eq!(
        strip_verbatim(r"\\?\UNC\server\share\file.csv"),
        r"\\server\share\file.csv"
    );
    assert_eq!(strip_verbatim("/tmp/demo/file.csv"), "/tmp/demo/file.csv");

    // Sibling `.goat2-release` data dir is blocked as a workspace root.
    let base = TempDir::new().unwrap();
    let home = base.path().join("home");
    let data_dir = home.join(".goat2-dev");
    let release_dir = home.join(".goat2-release");
    let appdata_temp = home.join("AppData/Local/Temp/goat2-data");
    for d in [&data_dir, &release_dir, &appdata_temp] {
        fs::create_dir_all(d).unwrap();
    }
    let release_roots = resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id: "thr_rel",
        workspace_cwd: Some(&release_dir),
        thread_scratch: None,
        scratch_parent: None,
        home: Some(&home),
        data_dir: &data_dir,
    });
    assert_eq!(
        release_roots.len(),
        1,
        ".goat2-release must be blocked as a workspace root: {release_roots:?}"
    );

    // Provisioned agent-downloads under `~/AppData/Local/Temp/...` (Windows %TEMP% / %LOCALAPPDATA%)
    // MUST still be admitted, while a Workspace root under `~/AppData` stays blocked.
    let appdata_roots = resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id: "thr_win_temp",
        workspace_cwd: Some(&appdata_temp),
        thread_scratch: None,
        scratch_parent: None,
        home: Some(&home),
        data_dir: &appdata_temp,
    });
    assert_eq!(
        appdata_roots.len(),
        1,
        "provisioned agent-downloads under AppData must be admitted while Workspace under AppData stays blocked: {appdata_roots:?}"
    );
    assert_eq!(
        appdata_roots[0],
        canonicalize_clean(&agent_downloads_dir_for_thread(
            &appdata_temp,
            "thr_win_temp"
        ))
        .unwrap()
    );

    // On case-insensitive filesystems (macOS / Windows), case-variant root spelling still matches.
    #[cfg(any(target_os = "macos", windows))]
    {
        let sub = base.path().join("CaseMix");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("Report.csv");
        fs::write(&file, "ok").unwrap();
        let lowered = file.to_string_lossy().replace("CaseMix", "casemix");
        assert!(
            validate_upload_file_path(&lowered, &[sub]).is_ok(),
            "case-variant path inside root should validate on case-insensitive FS"
        );
    }
}

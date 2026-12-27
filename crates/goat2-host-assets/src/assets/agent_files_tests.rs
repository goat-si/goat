use super::*;
use std::fs;

fn hold(paths: &[(&Path, RootKind)]) -> Roots {
    let policy = BoundaryPolicy {
        home: None,
        data_dirs: &[],
        managed_worktrees: &[],
        temp_roots: &[],
    };
    let candidates: Vec<_> = paths
        .iter()
        .map(|(p, k)| RootCandidate {
            path: p.to_path_buf(),
            kind: k.clone(),
        })
        .collect();
    Roots::hold(&candidates, &policy)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A full-access agent hands over a document of the person, and nothing else in the home folder.
#[test]
fn the_home_folder_gives_documents_and_no_private_data() {
    let temp = tempfile::tempdir().unwrap();
    let home = real_of(temp.path()).unwrap();
    let data = home.join("goat-hosts");
    let policy = BoundaryPolicy {
        home: Some(&home),
        data_dirs: std::slice::from_ref(&data),
        managed_worktrees: &[],
        temp_roots: &[],
    };
    let make = |path: &str| {
        let file = home.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"x").unwrap();
        s(&file)
    };
    let candidate = |path: &Path| RootCandidate {
        path: path.to_path_buf(),
        kind: RootKind::Home,
    };
    let hwp = make("Downloads/3. 팀 서약서_작성본.hwp");
    let icloud = make("Library/Mobile Documents/com~apple~CloudDocs/a.pdf");
    let mut refused = vec![
        make(".config/app/a.txt"),
        make("Documents/.drafts/a.txt"),
        make("Library/Application Support/a.db"),
        make("AppData/Roaming/a.db"),
        make("goat-hosts/threads/t/blobs/a.pdf"),
    ];
    // macOS opens the same folder by names that differ in more than ASCII case.
    if cfg!(target_os = "macos") {
        refused.push(s(&home.join("goat-ho\u{17f}ts/threads/t/blobs/a.pdf")));
        refused.push(s(&home.join("GOAT-HOSTS/threads/t/blobs/a.pdf")));
    }
    let roots = Roots::hold(&[candidate(&home)], &policy);
    assert_eq!(
        admit(&hwp, &roots, None).unwrap().mime_type,
        "application/x-hwp"
    );
    assert!(admit(&icloud, &roots, None).is_ok());
    for path in refused {
        let error = admit(&path, &roots, None).err();
        assert!(
            matches!(error, Some(AdmitError::Outside)),
            "{path}: {error:?}"
        );
    }
    // A private file does not come out through a second name in an open folder, nor does GOAT's own.
    for (i, private) in [".config/app/a.txt", "goat-hosts/threads/t/blobs/a.pdf"]
        .iter()
        .enumerate()
    {
        let second = home.join(format!("Downloads/second-{i}.txt"));
        fs::hard_link(home.join(private), &second).unwrap();
        let error = admit(&s(&second), &roots, None).err();
        assert!(
            matches!(error, Some(AdmitError::Symlink)),
            "{private}: {error:?}"
        );
    }
    // Only the home folder itself is a home root.
    assert!(Roots::hold(&[candidate(&home.join("Downloads"))], &policy).is_empty());
}

#[test]
fn workspace_save_rejects_escape_links_git_and_unapproved_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let roots = hold(&[(&workspace, RootKind::Workspace)]);
    for path in [
        "",
        "../escape",
        "/absolute",
        "a/../escape",
        ".git/config",
        ".GIT/config",
    ] {
        let refused = roots.save_workspace_text(path, "x", false).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput, "{path}");
    }
    // Windows refuses every save (workspace_save_is_refused_where_no_anchored_write_exists).
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(temp.path(), workspace.join("link")).unwrap();
        assert!(
            roots
                .save_workspace_text("link/escape", "x", false)
                .is_err()
        );
        assert!(
            !roots
                .save_workspace_text("nested/file", "one", false)
                .unwrap()
        );
        assert!(
            roots
                .save_workspace_text("nested/file", "two", false)
                .is_err()
        );
        assert!(
            roots
                .save_workspace_text("nested/file", "two", true)
                .unwrap()
        );
        assert_eq!(
            fs::read_to_string(workspace.join("nested/file")).unwrap(),
            "two"
        );
    }
}

#[test]
fn workspace_save_refuses_names_another_system_reads_as_git_or_a_stream() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let roots = hold(&[(&workspace, RootKind::Workspace)]);
    // Windows reads each of these as `.git`, as another name, or as an NTFS stream; a project
    // folder synced to or opened from Windows would see the write land there.
    for path in [
        ".git./config",
        ".git /config",
        "GIT~1/config",
        "git~2/hooks/pre-commit",
        "notes./plan.md",
        "plan.md ",
        "plan.md:stream",
    ] {
        let refused = roots.save_workspace_text(path, "x", false).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput, "{path}");
        assert!(!workspace.join(path).exists(), "{path}");
    }
    // Ordinary names with dots, spaces and tildes inside them are no bad names: they save, or on Windows are refused
    // only because nothing saves there.
    for path in ["v1.2/notes.md", "my notes/plan v2.md", "~drafts/a~1b.md"] {
        let saved = roots.save_workspace_text(path, "x", false);
        #[cfg(unix)]
        assert!(!saved.unwrap(), "{path}");
        #[cfg(not(unix))]
        assert_eq!(
            saved.unwrap_err().kind(),
            std::io::ErrorKind::Unsupported,
            "{path}"
        );
    }
}

#[cfg(not(unix))]
#[test]
fn workspace_save_is_refused_where_no_anchored_write_exists() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let roots = hold(&[(&workspace, RootKind::Workspace)]);
    let refused = roots
        .save_workspace_text("plan.md", "x", false)
        .unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::Unsupported);
    assert!(!workspace.join("plan.md").exists());
}

#[test]
fn strip_verbatim_drops_prefixes_only() {
    assert_eq!(strip_verbatim(r"\\?\C:\work\a.png"), r"C:\work\a.png");
    assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\a"), r"\\srv\share\a");
    assert!(!is_unc_or_network_raw(&strip_verbatim(
        r"\\?\C:\work\a.png"
    )));
    assert!(is_unc_or_network_raw(&strip_verbatim(
        r"\\?\UNC\srv\share\a"
    )));
    assert_eq!(strip_verbatim(r"\\?\Volume{x}\a"), r"\\?\Volume{x}\a");
    assert_eq!(strip_verbatim("/Users/a/b"), "/Users/a/b");
    assert_eq!(display_name(r"\\?\C:\work\shot.png"), "shot.png");
    assert_eq!(display_name("/a/b/log.txt"), "log.txt");
}

#[test]
fn secret_rules() {
    for p in [
        "/w/.env",
        "/w/app/.env.local",
        "/w/.ssh/config",
        "/w/x/.git/config",
        "/w/.config/gh/hosts.yml",
        "/w/id_ed25519",
        "/w/id_rsa.pub",
        "/w/certs/server.pem",
        "/w/a.KEY",
        "/w/.netrc",
        "/w/Library/Keychains/login.keychain-db",
        "/w/.npmrc",
    ] {
        assert!(is_secret_path(Path::new(p)), "{p} should be secret");
    }
    for p in [
        "/w/.env.example",
        "/w/shot.png",
        "/w/logs/build.log",
        "/w/.config/other/x",
        "/w/environment.txt",
        "/w/keys.txt",
    ] {
        assert!(!is_secret_path(Path::new(p)), "{p} should be allowed");
    }
}

#[test]
fn workspace_roots_that_are_too_broad_or_secret_are_dropped() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let ws = home.join("project");
    let ssh = home.join(".ssh");
    let data = home.join(".goat2");
    let worktree = data.join("worktrees").join("p").join("wt");
    for d in [&ws, &ssh, &worktree, &data.join("threads")] {
        fs::create_dir_all(d).unwrap();
    }
    let home_real = fs::canonicalize(&home).unwrap();
    let data_real = fs::canonicalize(&data).unwrap();
    let wt_real = data_real.join("worktrees");
    // As the host passes it: canonical, which on Windows is the verbatim form.
    let temp_roots = [fs::canonicalize(&ws).unwrap()];
    let policy = BoundaryPolicy {
        home: Some(&home_real),
        data_dirs: std::slice::from_ref(&data_real),
        managed_worktrees: std::slice::from_ref(&wt_real),
        temp_roots: &temp_roots,
    };
    let held = |p: &Path| {
        !Roots::hold(
            &[RootCandidate {
                path: p.to_path_buf(),
                kind: RootKind::Workspace,
            }],
            &policy,
        )
        .is_empty()
    };
    assert!(!held(&home), "home itself");
    assert!(!held(temp.path()), "an ancestor of home");
    assert!(!held(Path::new("/")), "filesystem root");
    assert!(!held(&ssh), "credential store");
    assert!(!held(&data.join("threads")), "GOAT data dir");
    assert!(!held(&ws), "raw temp (marked by the test)");
    let below_temp = ws.join("checkout");
    fs::create_dir(&below_temp).unwrap();
    assert!(held(&below_temp), "a folder inside a raw temp");
    assert!(held(&worktree), "managed worktree inside the data dir");
}

#[test]
fn owned_roots_must_stay_inside_their_parent() {
    let temp = tempfile::tempdir().unwrap();
    let threads = temp.path().join("threads");
    let blobs = threads.join("t1").join("blobs");
    fs::create_dir_all(&blobs).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let ok = hold(&[(
        &blobs,
        RootKind::Owned {
            parent: threads.clone(),
        },
    )]);
    assert!(!ok.is_empty());
    #[cfg(unix)]
    {
        // blobs/ swapped for a link to a folder outside the threads folder: dropped.
        let artifacts = threads.join("t1").join("artifacts");
        std::os::unix::fs::symlink(&outside, &artifacts).unwrap();
        let swapped = hold(&[(
            &artifacts,
            RootKind::Owned {
                parent: threads.clone(),
            },
        )]);
        assert!(swapped.is_empty());
    }
}

#[test]
fn host_owned_entries_of_a_thread_folder() {
    for name in [
        "goat.jsonl",
        "goat.3.jsonl.zst",
        "goat.3.jsonl.zst.partial",
        "card.json",
        "CARD.JSON",
        "card.json.",
        "card.json ",
        "assets.json",
        "uploads.json",
        "uploads",
        "checkpoints",
        "terminal-sessions.json",
        "store.lock",
        ".card.json.tmp-1-2",
        ".terminal-tui",
        ".anything",
    ] {
        assert!(
            is_host_owned_entry(OsStr::new(name)),
            "{name} is host state"
        );
    }
    for name in [
        "file.html",
        "out",
        "goat-report.md",
        "cards.json",
        "blobs",
        "artifacts",
    ] {
        assert!(
            !is_host_owned_entry(OsStr::new(name)),
            "{name} is an agent file"
        );
    }
}

#[test]
fn a_thread_folder_root_is_one_thread_and_never_its_host_state() {
    let temp = tempfile::tempdir().unwrap();
    let threads = temp.path().join("threads");
    let own = threads.join("t1");
    let other = threads.join("t2");
    fs::create_dir_all(own.join("out")).unwrap();
    fs::create_dir_all(own.join("checkpoints")).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(own.join("file.html"), b"<p>ok</p>").unwrap();
    fs::write(own.join("out/notes.md"), b"# n").unwrap();
    fs::write(own.join("goat.jsonl"), b"{}").unwrap();
    fs::write(own.join("card.json"), b"{}").unwrap();
    fs::write(own.join("checkpoints/index.json"), b"{}").unwrap();
    fs::write(own.join(".env"), b"T=1").unwrap();
    fs::write(other.join("file.html"), b"<p>other</p>").unwrap();
    let kind = || RootKind::ThreadFolder {
        threads: threads.clone(),
    };
    let roots = hold(&[(&own, kind())]);
    assert!(!roots.is_empty());
    let ok = |p: PathBuf| admit(&s(&p), &roots, None).unwrap().name;
    let refused = |p: PathBuf| admit(&s(&p), &roots, None).unwrap_err();
    assert_eq!(ok(own.join("file.html")), "file.html");
    assert_eq!(ok(own.join("out/notes.md")), "notes.md");
    assert_eq!(refused(own.join("goat.jsonl")), AdmitError::HostFile);
    assert_eq!(refused(own.join("card.json")), AdmitError::HostFile);
    assert_eq!(
        refused(own.join("checkpoints/index.json")),
        AdmitError::HostFile
    );
    assert_eq!(refused(own.join(".env")), AdmitError::Secret);
    assert_eq!(refused(other.join("file.html")), AdmitError::Outside);
    assert_eq!(refused(threads.join("x.html")), AdmitError::Outside);
    // The threads folder itself, or a folder deeper than one thread, is never a thread folder root.
    assert!(hold(&[(&threads, kind())]).is_empty());
    assert!(hold(&[(&own.join("out"), kind())]).is_empty());
    #[cfg(unix)]
    {
        // A thread folder that is a link (even to a sibling thread) is dropped.
        let linked = threads.join("t3");
        std::os::unix::fs::symlink(&other, &linked).unwrap();
        assert!(hold(&[(&linked, kind())]).is_empty());
        let outside = temp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let away = threads.join("t4");
        std::os::unix::fs::symlink(&outside, &away).unwrap();
        assert!(hold(&[(&away, kind())]).is_empty());
        // A link spelled like the sibling in another case. Only a case-sensitive volume can hold
        // both names (on a case-insensitive one `T2` is `t2` itself and the link cannot exist).
        let upper = threads.join("T2");
        match std::os::unix::fs::symlink(&other, &upper) {
            Ok(()) => assert!(hold(&[(&upper, kind())]).is_empty()),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}"),
        }
    }
}

#[test]
fn admits_a_png_as_an_image_with_its_digest() {
    let temp = tempfile::tempdir().unwrap();
    let ws = temp.path().join("ws");
    fs::create_dir_all(ws.join("shots")).unwrap();
    let bytes = b"\x89PNG\r\n\x1a\n0123456789abcdef".to_vec();
    fs::write(ws.join("shots/a.png"), &bytes).unwrap();
    fs::write(ws.join("notes.png"), b"plain text, not an image").unwrap();
    fs::write(ws.join("build.log"), b"ok\n").unwrap();
    let roots = hold(&[(&ws, RootKind::Workspace)]);
    let a = admit(&s(&ws.join("shots/a.png")), &roots, None).unwrap();
    assert_eq!(a.kind, ChatAttachmentTypeKnown::Image);
    assert_eq!(a.mime_type, "image/png");
    assert_eq!(a.name, "a.png");
    assert_eq!(a.size_bytes, bytes.len() as u64);
    let want: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(a.sha256, want);
    assert!(matches!(
        a.upload_request(),
        AttachmentUploadRequest::Image { .. }
    ));
    let mut back = Vec::new();
    let mut file = a.file;
    file.read_to_end(&mut back).unwrap();
    assert_eq!(back, bytes, "the handle is returned at offset 0");
    let n = admit(&s(&ws.join("notes.png")), &roots, None).unwrap();
    assert_eq!(n.kind, ChatAttachmentTypeKnown::File);
    let l = admit(&s(&ws.join("build.log")), &roots, None).unwrap();
    assert_eq!(
        (l.kind, l.mime_type.as_str()),
        (ChatAttachmentTypeKnown::File, "text/plain")
    );
}

#[test]
fn refusals() {
    let temp = tempfile::tempdir().unwrap();
    let ws = temp.path().join("ws");
    let outside = temp.path().join("outside");
    fs::create_dir_all(ws.join("dir")).unwrap();
    fs::create_dir_all(ws.join(".git")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), b"x").unwrap();
    fs::write(ws.join(".env"), b"TOKEN=1").unwrap();
    fs::write(ws.join("id_ed25519"), b"k").unwrap();
    fs::write(ws.join(".git/config"), b"[core]").unwrap();
    fs::write(ws.join("empty.txt"), b"").unwrap();
    fs::write(ws.join("big.bin"), vec![7u8; 2048]).unwrap();
    let roots = hold(&[(&ws, RootKind::Workspace)]);
    let refused = |p: PathBuf| admit(&s(&p), &roots, None).unwrap_err();
    assert_eq!(refused(outside.join("secret.txt")), AdmitError::Outside);
    assert_eq!(refused(ws.join(".env")), AdmitError::Secret);
    assert_eq!(refused(ws.join("id_ed25519")), AdmitError::Secret);
    assert_eq!(refused(ws.join(".git/config")), AdmitError::Secret);
    assert_eq!(refused(ws.join("dir")), AdmitError::NotAFile);
    assert_eq!(refused(ws.join("empty.txt")), AdmitError::Empty);
    assert_eq!(refused(ws.join("missing.txt")), AdmitError::NotFound);
    assert_eq!(refused(ws.join("dir/../.env")), AdmitError::Invalid);
    assert_eq!(
        admit("relative/a.txt", &roots, None).unwrap_err(),
        AdmitError::Invalid
    );
    assert_eq!(
        admit(&s(&ws.join("big.bin")), &roots, Some(1024)).unwrap_err(),
        AdmitError::TooLarge { limit: 1024 }
    );
}

#[cfg(unix)]
#[test]
fn links_are_never_followed() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let ws = temp.path().join("ws");
    let outside = temp.path().join("outside");
    fs::create_dir_all(ws.join("real")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("o.txt"), b"outside").unwrap();
    fs::write(ws.join("real/in.txt"), b"inside").unwrap();
    symlink(outside.join("o.txt"), ws.join("escape.txt")).unwrap();
    symlink(&outside, ws.join("escape_dir")).unwrap();
    symlink(ws.join("real/in.txt"), ws.join("inner.txt")).unwrap();
    let roots = hold(&[(&ws, RootKind::Workspace)]);
    let refused = |p: PathBuf| admit(&s(&p), &roots, None).unwrap_err();
    assert_eq!(refused(ws.join("escape.txt")), AdmitError::Symlink);
    assert_eq!(refused(ws.join("escape_dir/o.txt")), AdmitError::Symlink);
    assert_eq!(refused(ws.join("inner.txt")), AdmitError::Symlink);
    assert!(admit(&s(&ws.join("real/in.txt")), &roots, None).is_ok());
}

#[cfg(unix)]
#[test]
fn a_folder_swapped_for_a_link_after_holding_fails_closed() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let ws = temp.path().join("ws");
    let outside = temp.path().join("outside");
    fs::create_dir_all(ws.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(ws.join("sub/a.txt"), b"inside").unwrap();
    fs::write(outside.join("a.txt"), b"outside").unwrap();
    let roots = hold(&[(&ws, RootKind::Workspace)]);
    // An ancestor below the held root swapped for a link between hold and open.
    fs::rename(ws.join("sub"), temp.path().join("sub-moved")).unwrap();
    symlink(&outside, ws.join("sub")).unwrap();
    assert_eq!(
        admit(&s(&ws.join("sub/a.txt")), &roots, None).unwrap_err(),
        AdmitError::Symlink
    );
}

#[cfg(unix)]
#[test]
fn a_root_swapped_for_a_link_before_holding_is_judged_by_where_it_leads() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let ws = home.join("project");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::write(home.join(".ssh/known_hosts"), b"x").unwrap();
    // The workspace replaced by a link into a credential store before it is held.
    fs::remove_dir(&ws).unwrap();
    symlink(home.join(".ssh"), &ws).unwrap();
    let roots = hold(&[(&ws, RootKind::Workspace)]);
    assert!(roots.is_empty(), "a root resolving into ~/.ssh is dropped");
    assert_eq!(
        admit(&s(&ws.join("known_hosts")), &roots, None).unwrap_err(),
        AdmitError::Outside
    );
    // And a root that resolves to home itself (too broad) is dropped too.
    fs::remove_file(&ws).unwrap();
    symlink(&home, &ws).unwrap();
    let real_home = fs::canonicalize(&home).unwrap();
    let policy = BoundaryPolicy {
        home: Some(&real_home),
        data_dirs: &[],
        managed_worktrees: &[],
        temp_roots: &[],
    };
    let roots = Roots::hold(
        &[RootCandidate {
            path: ws.clone(),
            kind: RootKind::Workspace,
        }],
        &policy,
    );
    assert!(roots.is_empty());
}

#[test]
fn admit_or_passthrough_local_allows_oversized_local_and_blocks_remote_secrets_and_cap() {
    let temp = tempfile::tempdir().unwrap();
    let ws = temp.path().join("workspace");
    fs::create_dir_all(ws.join("data")).unwrap();
    fs::create_dir_all(ws.join(".ssh")).unwrap();
    let small = ws.join("data/small.txt");
    let big = ws.join("data/dataset.bin");
    let secret_big = ws.join(".ssh/id_rsa");
    fs::write(&small, b"hello").unwrap();
    fs::write(&big, vec![b'x'; 2048]).unwrap();
    fs::write(&secret_big, vec![b'k'; 2048]).unwrap();

    let roots = hold(&[(&ws, RootKind::Workspace)]);

    // Under limit -> Inline
    let inline = admit_or_passthrough_local(
        &s(&small),
        &roots,
        AttachmentTargetLocality::LocalOnly,
        Some(1024),
    )
    .unwrap();
    assert!(
        matches!(inline, AdmitOutcome::Inline(ref f) if f.name == "small.txt" && f.size_bytes == 5)
    );

    // Over inline limit, under passthrough cap, local -> DirectPathPassthrough (canonical path, no hash)
    let passthrough = admit_or_passthrough_local(
        &s(&big),
        &roots,
        AttachmentTargetLocality::LocalOnly,
        Some(1024),
    )
    .unwrap();
    match passthrough {
        AdmitOutcome::DirectPathPassthrough(ref r) => {
            assert_eq!(r.name, "dataset.bin");
            assert_eq!(r.size_bytes, 2048);
            let canonical_big = simplify(fs::canonicalize(&big).unwrap());
            assert_eq!(r.path, canonical_big);
        }
        AdmitOutcome::Inline(_) => {
            panic!("expected DirectPathPassthrough for oversized local file")
        }
    }

    // Over inline limit on remote target -> TooLarge
    assert_eq!(
        admit_or_passthrough_local(
            &s(&big),
            &roots,
            AttachmentTargetLocality::Remote,
            Some(1024),
        )
        .unwrap_err(),
        AdmitError::TooLarge { limit: 1024 }
    );

    // Oversized secret file -> Secret (even for LocalOnly)
    assert_eq!(
        admit_or_passthrough_local(
            &s(&secret_big),
            &roots,
            AttachmentTargetLocality::LocalOnly,
            Some(1024),
        )
        .unwrap_err(),
        AdmitError::Secret
    );

    // Mixed-slash UNC & macOS ephemeral drag paths -> Rejected before open
    for rejected in [
        r"\\server\share\huge.bin",
        r"\/server/share/huge.bin",
        r"/\server\share\huge.bin",
        "/var/folders/ab/cd/T/TemporaryItems/NSIRD_tmp/huge.bin",
    ] {
        assert_eq!(
            admit_or_passthrough_local(
                rejected,
                &roots,
                AttachmentTargetLocality::LocalOnly,
                Some(1024),
            )
            .unwrap_err(),
            AdmitError::Invalid,
            "{rejected} should be rejected"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym = ws.join("data/sym_big.bin");
        symlink(&big, &sym).unwrap();
        assert_eq!(
            admit_or_passthrough_local(
                &s(&sym),
                &roots,
                AttachmentTargetLocality::LocalOnly,
                Some(1024),
            )
            .unwrap_err(),
            AdmitError::Symlink
        );
    }
}

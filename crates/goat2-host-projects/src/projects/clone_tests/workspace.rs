use super::*;

#[test]
fn ws_clone_url_validation_accepts_only_supported_transports() {
    use goat2_contracts::{ProjectCloneFailureReason as Reason, SourceControlCloneProtocol};
    for url in [
        "https://example.com/o/r.git",
        "http://example.com/o/r",
        "git://example.com/o/r",
        "ssh://git@example.com/o/r",
        "git@example.com:o/r.git",
        "owner/repo",
        "file:///tmp/repo",
    ] {
        assert!(
            validate_and_normalize_ws_clone_url(url, None).is_ok(),
            "{url}"
        );
    }
    assert_eq!(
        validate_and_normalize_ws_clone_url("owner/repo", Some(SourceControlCloneProtocol::Ssh))
            .unwrap()
            .clone_url,
        "git@github.com:owner/repo.git"
    );
    for url in [
        "",
        "-bad",
        "ext::cmd",
        "fd::1",
        "ftp://example.com/o/r",
        "git://example.com/../r",
        "file://host/path",
        "/tmp/repo",
        "https://example.com/o/../r",
        "https://example.com/o/%2e%2e/r",
        "https://example.com/o/%5cr",
        "git@host:../repo",
        "git@host:/repo",
        "git@-host:repo",
        "owner/repo/extra",
        "owner/ repo",
    ] {
        assert_eq!(
            validate_and_normalize_ws_clone_url(url, None)
                .unwrap_err()
                .reason,
            Reason::InvalidUrl,
            "{url}"
        );
    }
}

#[test]
fn ws_destinations_and_discard_enforce_boundaries() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let data = root.join("data");
    let named = data.join("projects");
    std::fs::create_dir_all(&named).unwrap();
    let roots = vec![root.to_path_buf()];
    let check = |path: &Path| {
        validate_ws_clone_destination(path.to_str().unwrap(), None, &roots, &data, &named)
    };
    assert!(check(&root.join("new/repo")).is_ok());
    assert!(check(&named.join("repo")).is_ok());
    assert_eq!(
        check(root).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&data.join("state")).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&root.join("../escape")).unwrap_err().reason,
        Reason::DestinationOutsideAllowedRoots
    );
    let occupied = root.join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("user"), "keep").unwrap();
    assert_eq!(
        check(&occupied).unwrap_err().reason,
        Reason::DestinationNotEmpty
    );
    assert!(occupied.join("user").exists());
    let file = root.join("file");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(
        check(&file).unwrap_err().reason,
        Reason::DestinationNotDirectory
    );
    #[cfg(unix)]
    {
        let link = root.join("link");
        std::os::unix::fs::symlink(&occupied, &link).unwrap();
        assert_eq!(
            check(&link).unwrap_err().reason,
            Reason::DestinationOutsideAllowedRoots
        );
    }
}

#[test]
fn case_policy_resolves_existing_components_and_enforces_roots() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("Allowed");
    std::fs::create_dir(&root).unwrap();
    let data = base.join("DataDir");
    std::fs::create_dir(&data).unwrap();
    let named = data.join("projects");
    let roots = vec![root.clone(), base.clone()];
    let check = |p: &Path, insensitive| {
        validate_ws_clone_destination_with_policy(
            p.to_str().unwrap(),
            None,
            &roots,
            &data,
            &named,
            insensitive,
        )
    };
    let existing = root.join("myapp");
    std::fs::create_dir(&existing).unwrap();
    assert_eq!(check(&root.join("MyApp"), true).unwrap(), existing);
    std::fs::write(existing.join("file"), "x").unwrap();
    assert_eq!(
        check(&root.join("MyApp"), true).unwrap_err().reason,
        Reason::DestinationNotEmpty
    );
    std::fs::write(root.join("file"), "x").unwrap();
    assert_eq!(
        check(&root.join("FILE"), true).unwrap_err().reason,
        Reason::DestinationNotDirectory
    );
    // Use a non-existent root so host filesystem case behavior (APFS vs ext4) is never consulted.
    let virtual_roots = vec![base.join("Allowed2")];
    let lower = base.join("allowed2/repo");
    assert!(
        validate_ws_clone_destination_with_policy(
            lower.to_str().unwrap(),
            None,
            &virtual_roots,
            &data,
            &named,
            true
        )
        .is_ok()
    );
    assert_eq!(
        validate_ws_clone_destination_with_policy(
            lower.to_str().unwrap(),
            None,
            &virtual_roots,
            &data,
            &named,
            false
        )
        .unwrap_err()
        .reason,
        Reason::DestinationOutsideAllowedRoots
    );
    assert_eq!(
        check(&base.join("datadir/threads/x"), true)
            .unwrap_err()
            .reason,
        Reason::DestinationOutsideAllowedRoots
    );
    #[cfg(unix)]
    {
        let outside = base.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        for policy in [false, true] {
            assert_eq!(
                validate_ws_clone_destination_with_policy(
                    root.join("link/repo").to_str().unwrap(),
                    None,
                    std::slice::from_ref(&root),
                    &data,
                    &named,
                    policy
                )
                .unwrap_err()
                .reason,
                Reason::DestinationOutsideAllowedRoots
            );
        }
    }
}

#[test]
fn hidden_home_destinations_are_refused_except_projects_and_explicit_roots() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let data = home.join(".goat2");
    let named = data.join("projects");
    std::fs::create_dir_all(&named).unwrap();
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let roots = default_clone_allowed_roots(&named, Some(home));
    let check = |path: &Path| {
        validate_ws_clone_destination(path.to_str().unwrap(), Some(home), &roots, &data, &named)
    };
    for path in [
        ".config/repo",
        ".codex/worktrees/repo",
        ".cache/repo",
        "Library/repo",
        "library/Application Support/repo",
    ] {
        let error = check(&home.join(path)).unwrap_err();
        assert_eq!(
            error.reason,
            Reason::DestinationOutsideAllowedRoots,
            "{path}"
        );
        assert!(
            error.detail.contains(&home.display().to_string()),
            "{path}: {}",
            error.detail
        );
        assert!(
            error.detail.contains(&named.display().to_string()),
            "{path}: {}",
            error.detail
        );
        assert!(
            error.detail.contains("hidden home"),
            "{path}: {}",
            error.detail
        );
    }
    for path in [
        ".ssh/repo",
        ".goat/repo",
        ".goat2/repo",
        ".goat2/threads/repo",
    ] {
        let error = check(&home.join(path)).unwrap_err();
        assert_eq!(
            error.reason,
            Reason::DestinationOutsideAllowedRoots,
            "{path}"
        );
        assert!(
            error.detail.contains("refused because it falls inside"),
            "{path}: {}",
            error.detail
        );
    }
    assert!(check(&named.join("my-repo")).is_ok());
    assert!(check(&home.join("Developer/my-repo")).is_ok());
    #[cfg(unix)]
    {
        std::fs::create_dir(home.join("dev")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("dev/sneaky")).unwrap();
        assert_eq!(
            check(&home.join("dev/sneaky/repo")).unwrap_err().reason,
            Reason::DestinationOutsideAllowedRoots
        );
    }
    // Non-denied hidden roots remain usable when explicitly configured.
    let explicit_hidden = vec![home.join(".custom-hidden-root")];
    assert!(
        validate_ws_clone_destination(
            home.join(".custom-hidden-root/repo").to_str().unwrap(),
            Some(home),
            &explicit_hidden,
            &data,
            &named
        )
        .is_ok()
    );
    // Hard-denylisted credential stores can NEVER be overridden by explicit allowed roots.
    let explicit_ssh = vec![home.join(".ssh")];
    assert_eq!(
        validate_ws_clone_destination(
            home.join(".ssh/repo").to_str().unwrap(),
            Some(home),
            &explicit_ssh,
            &data,
            &named
        )
        .unwrap_err()
        .reason,
        Reason::DestinationOutsideAllowedRoots
    );
}

#[tokio::test]
async fn ws_refusal_after_admission_preserves_unrelated_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    let permit = admit_clone(&input(json!({"remoteUrl": "https://example.com/a/b", "destinationPath": dest.display().to_string()})), None).unwrap();
    std::fs::create_dir_all(dest.join(".git")).unwrap();
    std::fs::write(dest.join("keep.txt"), "keep").unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let result = execute_ws_clone_with_cleanup(
        permit,
        CloneOptions::default(),
        rx,
        vec![tmp.path().to_path_buf()],
        tmp.path().join("data"),
        tmp.path().join("data/projects"),
    )
    .await;
    assert_eq!(result.unwrap_err().0.effect, CloneEffect::None);
    assert!(dest.join(".git").is_dir());
    assert!(dest.join("keep.txt").is_file());
}

#[tokio::test]
async fn local_clone_streams_progress() {
    let tmp = tempfile::tempdir().unwrap();
    let source = source_repo(tmp.path());
    let bare = tmp.path().join("bare.git");
    git(
        tmp.path(),
        &["clone", "--bare", "-q", &source, bare.to_str().unwrap()],
    );
    let dest = tmp.path().join("dest");
    let progress = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = progress.clone();
    let options = CloneOptions {
        on_progress: Some(std::sync::Arc::new(move |line| {
            sink.lock().unwrap().push(line)
        })),
        ..Default::default()
    };
    clone_repository(&input(json!({"remoteUrl": format!("file://{}", bare.display()), "destinationPath": dest.display().to_string()})), None, options).await.unwrap();
    assert!(!progress.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pre_cancelled_clone_reports_ownership_of_its_new_folder() {
    use goat2_contracts::ProjectCloneFailureReason as Reason;
    let tmp = tempfile::tempdir().unwrap();
    let source = source_repo(tmp.path());
    let dest = tmp.path().join("dest");
    let permit = admit_clone(
        &input(json!({"remoteUrl": source, "destinationPath": dest.display().to_string()})),
        None,
    )
    .unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(true);
    let (error, created) =
        execute_admitted_clone_with_cancel(permit, CloneOptions::default(), Some(rx))
            .await
            .unwrap_err();
    assert_eq!(error.reason, Reason::Cancelled);
    assert!(created);
    assert!(dest.is_dir());
}

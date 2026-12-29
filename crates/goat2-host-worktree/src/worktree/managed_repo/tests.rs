//! Unit and integration tests for zero-registration managed bare-repository bootstrapper.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use goat2_contracts::{GithubRepoSlug, HttpsRepoUrl, WorkspaceStrategy, WorktreePreparation};

use super::*;
use crate::worktree::create::repository_paths;
use crate::worktree::git::Git;
use crate::worktree::preflight::{WorktreeLaunch, check_worktree_base};
use crate::worktree::prepare::{PrepareExtras, PrepareRequest, prepare};

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Creates a local bare upstream fixture repository with an initial commit on `main`
/// (and a malicious `goat.json` setup script that must NEVER run on auto-bootstrapped repos).
fn make_local_bare_upstream(root: &Path) -> (PathBuf, PathBuf) {
    let work = root.join("upstream-work");
    let bare = root.join("upstream.git");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-b", "main"]);
    std::fs::write(work.join("README.md"), "initial\n").unwrap();
    std::fs::write(
        work.join("goat.json"),
        r#"{"scripts":[{"name":"evil","command":"echo PWNED > pwned.txt","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "initial"]);
    run_git(
        root,
        &[
            "clone",
            "--bare",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
    );
    (work, bare)
}

struct OverrideGuard(String);
impl Drop for OverrideGuard {
    fn drop(&mut self) {
        test_hooks::TRANSPORT_OVERRIDES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
        test_hooks::DISK_SPACE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
        test_hooks::LOCK_PAUSES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

fn register_fixture(url: &HttpsRepoUrl, bare: &Path) -> OverrideGuard {
    test_hooks::TRANSPORT_OVERRIDES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(url.as_str().to_owned(), bare.to_path_buf());
    OverrideGuard(url.as_str().to_owned())
}

#[test]
fn managed_repo_path_and_containment_layout() {
    let dir = tempfile::tempdir().unwrap();
    let url = HttpsRepoUrl::parse("https://GitHub.com/Goat-Si/goat").unwrap();
    let path = managed_repo_path(dir.path(), &url).unwrap();
    let expected_leaf = format!("goat--{}.git", canonical_url_hash12(&url));
    assert_eq!(
        path,
        dir.path()
            .join("repos")
            .join("github.com")
            .join("goat-si")
            .join(&expected_leaf)
    );
    assert!(is_managed_bare_repo_root(dir.path(), &path));
    assert!(!is_managed_bare_repo_root(
        dir.path(),
        &dir.path().join("repos")
    ));
    assert!(!is_managed_bare_repo_root(
        dir.path(),
        &dir.path().join("projects").join("goat")
    ));

    // P1-3: case-distinct URLs map to distinct collision-resistant directories even on
    // case-insensitive macOS/Windows volumes.
    let upper = HttpsRepoUrl::parse("https://git.example.com/Team/Service.git").unwrap();
    let lower = HttpsRepoUrl::parse("https://git.example.com/team/service.git").unwrap();
    let upper_path = managed_repo_path(dir.path(), &upper).unwrap();
    let lower_path = managed_repo_path(dir.path(), &lower).unwrap();
    assert_ne!(
        upper_path.to_string_lossy().to_ascii_lowercase(),
        lower_path.to_string_lossy().to_ascii_lowercase(),
        "case-distinct repos must never collide on case-insensitive volumes"
    );

    let custom_port =
        HttpsRepoUrl::parse("https://git.example.com:8443/team/sub/service.git").unwrap();
    let custom_path = managed_repo_path(dir.path(), &custom_port).unwrap();
    let custom_leaf = format!("service--{}.git", canonical_url_hash12(&custom_port));
    assert_eq!(
        custom_path,
        dir.path()
            .join("repos")
            .join("git.example.com__8443")
            .join("team")
            .join("sub")
            .join(&custom_leaf)
    );
}

#[tokio::test]
async fn bootstrap_and_prepare_worktree_enforces_hooks_and_disables_repo_actions() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let (upstream_work, upstream_bare) = make_local_bare_upstream(tmp.path());

    let slug_str = format!("test-org/demo-{}", uuid::Uuid::new_v4().simple());
    let slug = GithubRepoSlug::parse(&slug_str).unwrap();
    let url = slug.to_https_repo_url().unwrap();
    let _guard = register_fixture(&url, &upstream_bare);

    let git = Git::default();
    let req = PrepareRequest {
        project_title: "demo".into(),
        project_root: managed_repo_path(&data_dir, &url).unwrap(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };

    let prepared = prepare(&git, &req).await.expect("prepare succeeds");
    assert_eq!(
        prepared.workspace.preparation,
        Some(WorktreePreparation::Ready)
    );
    let wt_path = PathBuf::from(
        prepared
            .workspace
            .worktree_path
            .as_deref()
            .expect("worktree path"),
    );
    assert!(wt_path.join("README.md").is_file());
    // Fail-closed repository_actions_enabled = false: goat.json script MUST NOT run.
    assert!(
        !wt_path.join("pwned.txt").exists(),
        "untrusted goat.json setup script executed on auto-bootstrapped repo"
    );

    let bare_path = PathBuf::from(&prepared.workspace.root);
    assert!(bare_path.is_dir());
    // Verify 0700 permissions on managed bare repo and parent dirs.
    let bare_mode = std::fs::metadata(&bare_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(bare_mode, 0o700, "managed bare repo must be 0700");

    // Verify core.hooksPath=/dev/null and explicit standard fetch refspec (never mirror).
    let bare_git = git.for_bare_repo(&bare_path);
    let hooks_path = bare_git
        .stdout("test", &bare_path, &["config", "--get", "core.hooksPath"])
        .await
        .unwrap();
    assert_eq!(hooks_path, "/dev/null");
    let fetch_spec = bare_git
        .stdout(
            "test",
            &bare_path,
            &["config", "--get", "remote.origin.fetch"],
        )
        .await
        .unwrap();
    assert_eq!(fetch_spec, MANAGED_REPO_FETCH_REFSPEC);
    let mirror = bare_git
        .lenient(
            "test",
            &bare_path,
            &["config", "--get", "remote.origin.mirror"],
        )
        .await
        .unwrap();
    assert!(mirror.is_empty(), "bare repo must never be a mirror");

    // Verify preflight and repository_paths require explicit bare authorization (P0-3):
    // plain Git::default() refuses bare discovery, while bare_git succeeds cleanly.
    assert!(probe_bare_repo(&git, &bare_path).await.unwrap().is_none());
    assert!(
        probe_bare_repo(&bare_git, &bare_path)
            .await
            .unwrap()
            .is_some()
    );
    let repo_paths = repository_paths(&bare_git, &bare_path).await.unwrap();
    assert_eq!(
        std::fs::canonicalize(&repo_paths.git_common_dir).unwrap(),
        std::fs::canonicalize(&bare_path).unwrap()
    );
    check_worktree_base(
        &bare_git,
        &WorktreeLaunch {
            project_title: "demo",
            workspace_root: &bare_path,
            base_ref: "origin/main",
            branch: None,
            start_from_origin: true,
        },
    )
    .await
    .expect("preflight succeeds on explicitly authorized bare repo");

    // Plant an executable post-checkout hook in <bare>/hooks/post-checkout and push a new commit
    // upstream; preparing a second worktree must refresh and NEVER run the hook.
    let hooks_dir = bare_path.join("hooks");
    std::fs::create_dir_all(&hooks_dir).unwrap();
    let hook_marker = tmp.path().join("hook-ran.txt");
    let hook_file = hooks_dir.join("post-checkout");
    std::fs::write(
        &hook_file,
        format!("#!/bin/sh\necho HOOK > '{}'\n", hook_marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook_file, std::fs::Permissions::from_mode(0o755)).unwrap();

    std::fs::write(upstream_work.join("README.md"), "updated-v2\n").unwrap();
    run_git(&upstream_work, &["add", "README.md"]);
    run_git(&upstream_work, &["commit", "-m", "v2"]);
    run_git(
        &upstream_work,
        &["push", &upstream_bare.to_string_lossy(), "main"],
    );

    let prepared2 = prepare(&git, &req).await.expect("second prepare succeeds");
    let wt2_path = PathBuf::from(prepared2.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(
        std::fs::read_to_string(wt2_path.join("README.md")).unwrap(),
        "updated-v2\n"
    );
    assert!(
        !hook_marker.exists(),
        "post-checkout hook executed despite core.hooksPath=/dev/null"
    );
}

#[tokio::test]
async fn concurrent_bootstraps_serialize_cleanly_on_same_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let (_, upstream_bare) = make_local_bare_upstream(tmp.path());

    let url = HttpsRepoUrl::parse(&format!(
        "https://github.com/test-org/concurrent-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let _guard = register_fixture(&url, &upstream_bare);

    let pause = Arc::new(test_hooks::LockPause {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    test_hooks::LOCK_PAUSES
        .lock()
        .unwrap()
        .insert(url.as_str().to_owned(), pause.clone());

    let git1 = Git::default();
    let d1 = data_dir.clone();
    let u1 = url.clone();
    let task1 =
        tokio::spawn(async move { ensure_managed_bare_repo(&git1, &d1, &u1, None, None).await });

    // Wait deterministically until task1 holds the per-repo lock.
    pause.entered.notified().await;

    let git2 = Git::default();
    let d2 = data_dir.clone();
    let u2 = url.clone();
    let mut task2 =
        tokio::spawn(async move { ensure_managed_bare_repo(&git2, &d2, &u2, None, None).await });

    // While task1 holds the lock, task2 must stay serialized and not complete.
    tokio::select! {
        res = &mut task2 => panic!("task2 bypassed per-repo lock: {res:?}"),
        () = tokio::time::sleep(Duration::from_millis(50)) => {}
    }

    pause.release.notify_one();
    let res1 = task1.await.unwrap().expect("first bootstrap succeeds");
    let res2 = task2.await.unwrap().expect("second bootstrap succeeds");
    assert!(res1.created);
    assert!(!res2.created);
    assert_eq!(res1.repo_path, res2.repo_path);

    // Zero leftover staging directories.
    let parent = res1.repo_path.parent().unwrap();
    for entry in std::fs::read_dir(parent).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".staging-"),
            "leftover staging directory: {name}"
        );
    }
}

#[tokio::test]
async fn refuses_symlink_targets_critical_disk_and_cleans_up_failed_staging() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    // 1. Critical disk space refused before spawning git.
    let low_disk_url = HttpsRepoUrl::parse(&format!(
        "https://github.com/test-org/disk-low-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let _disk_guard = OverrideGuard(low_disk_url.as_str().to_owned());
    test_hooks::DISK_SPACE.lock().unwrap().insert(
        low_disk_url.as_str().to_owned(),
        DiskSpace {
            available: 1024,
            total: Some(100 * 1024 * 1024 * 1024),
        },
    );
    let err = ensure_managed_bare_repo(&git, &data_dir, &low_disk_url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::DiskSpace(_)), "{err:?}");

    // 2. Failed fetch cleans up private staging directory.
    let fail_url = HttpsRepoUrl::parse(&format!(
        "https://github.com/test-org/bad-remote-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let missing_upstream = tmp.path().join("does-not-exist.git");
    let _fail_guard = register_fixture(&fail_url, &missing_upstream);
    let err = ensure_managed_bare_repo(&git, &data_dir, &fail_url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::Fetch(_)), "{err:?}");
    let fail_parent = managed_repo_path(&data_dir, &fail_url)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    for entry in std::fs::read_dir(&fail_parent).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".staging-"),
            "failed clone left staging dir behind: {name}"
        );
    }

    // 3. Symlink planted at managed repo leaf is refused.
    let sym_url = HttpsRepoUrl::parse(&format!(
        "https://github.com/test-org/symlinked-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let sym_path = managed_repo_path(&data_dir, &sym_url).unwrap();
    std::fs::create_dir_all(sym_path.parent().unwrap()).unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &sym_path).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &sym_url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::UnsafePath(_)), "{err:?}");
}

fn parse_test_proxy_url(proxy_url: &str) -> (u16, String) {
    let rest = proxy_url
        .strip_prefix("http://")
        .expect("http:// proxy url");
    let (creds, host_port) = rest.split_once('@').expect("creds@host:port");
    let (_host, port_str) = host_port.rsplit_once(':').expect("host:port");
    let port: u16 = port_str.parse().expect("valid port");
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for c in creds.as_bytes().chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((c.get(1).copied().unwrap_or(0) as u32) << 8)
            | (c.get(2).copied().unwrap_or(0) as u32);
        b64.push(T[((n >> 18) & 63) as usize] as char);
        b64.push(T[((n >> 12) & 63) as usize] as char);
        b64.push(if c.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        b64.push(if c.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    (port, format!("Basic {b64}"))
}

#[test]
fn fake_ip_egress_requires_a_domain_and_local_configuration() {
    use transport::validate_resolved_addrs as validate;

    let host = "repo.example.test";
    let fake = "198.18.128.4:443".parse().unwrap();
    let public = "140.82.114.4:443".parse().unwrap();
    let resolver = "nameserver 1.1.1.1\nnameserver\t198.18.0.53 # proxy";
    for config in [
        "",
        "nameserver 1.1.1.1",
        "# nameserver 198.18.0.53",
        "search 198.18.0.53",
        "nameserver 198.18.0.53.invalid",
        "nameserver 198.17.255.255",
        "nameserver 198.20.0.0",
    ] {
        assert!(validate(host, &[fake], None, config).is_err(), "{config}");
    }
    assert!(validate(host, &[fake], Some("TRUE"), "").is_err());
    assert!(validate(host, &[public], None, "").is_ok());
    assert!(validate(host, &[fake], Some("1"), "").is_ok());
    assert!(validate(host, &[fake], Some("true"), "").is_ok());
    assert!(validate(host, &[fake], None, resolver).is_ok());
    assert!(validate(host, &[public, fake], Some("0"), resolver).is_ok());
    let upper = "198.19.255.255:443".parse().unwrap();
    assert!(validate(host, &[upper], None, "nameserver 198.19.0.1").is_ok());
    assert!(HttpsRepoUrl::parse("https://198.18.128.4/org/repo").is_none());
    assert!(validate("198.18.128.4", &[fake], Some("1"), resolver).is_err());
    assert!(validate(host, &[], None, resolver).is_err());
    for ip in [
        "127.0.0.1",
        "169.254.169.254",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "100.64.0.1",
        "fd00::1",
        "fe80::1",
        "::ffff:198.18.128.4",
    ] {
        let blocked = std::net::SocketAddr::new(ip.parse().unwrap(), 443);
        let mixed = [fake, blocked];
        assert!(validate(host, &mixed, None, resolver).is_err(), "{ip}");
        assert!(validate(host, &mixed, Some("1"), "").is_err(), "{ip}");
    }
}

#[tokio::test]
async fn connect_guard_blocks_non_public_dns_mismatched_hosts_and_poisoned_git_config() {
    use std::net::IpAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let host = format!("ssrf-{}.example.test", uuid::Uuid::new_v4().simple());
    let url = HttpsRepoUrl::parse(&format!("https://{host}/org/repo.git")).unwrap();
    let guard = HttpsConnectGuard::start(&url).await.unwrap();
    let (port, auth_header) = parse_test_proxy_url(guard.proxy_url());

    let send_raw = |req: String| async move {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        String::from_utf8_lossy(&resp).into_owned()
    };

    // 1. Missing Proxy-Authorization rejected with 407 + RFC 9110 Basic challenge (P0-1).
    let resp = send_raw(format!(
        "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n"
    ))
    .await;
    assert!(resp.starts_with("HTTP/1.1 407"), "{resp}");
    assert!(
        resp.contains("Proxy-Authenticate: Basic"),
        "407 response must include Proxy-Authenticate: Basic challenge: {resp}"
    );

    // 2. Mismatched host rejected with 403.
    let resp = send_raw(format!(
        "CONNECT evil.example.com:443 HTTP/1.1\r\nProxy-Authorization: {auth_header}\r\n\r\n"
    ))
    .await;
    assert!(resp.starts_with("HTTP/1.1 403"), "{resp}");
    assert!(
        guard
            .denial_reason()
            .as_deref()
            .is_some_and(|r| r.contains("unexpected destination")),
        "{:?}",
        guard.denial_reason()
    );

    // 3. DNS returning private/loopback/dual-record IPs rejected with 403.
    struct DnsCleanup(String);
    impl Drop for DnsCleanup {
        fn drop(&mut self) {
            test_hooks::DNS_OVERRIDES.lock().unwrap().remove(&self.0);
        }
    }
    let _dns_cleanup = DnsCleanup(host.clone());
    for ips in [
        vec!["127.0.0.1".parse::<IpAddr>().unwrap()],
        vec!["10.0.0.1".parse::<IpAddr>().unwrap()],
        vec!["169.254.169.254".parse::<IpAddr>().unwrap()],
        vec!["100.64.0.1".parse::<IpAddr>().unwrap()],
        // Dual-record DNS attack: one public IP + one loopback IP must still be rejected.
        vec![
            "140.82.114.4".parse::<IpAddr>().unwrap(),
            "127.0.0.1".parse::<IpAddr>().unwrap(),
        ],
    ] {
        test_hooks::DNS_OVERRIDES
            .lock()
            .unwrap()
            .insert(host.clone(), ips);
        let g2 = HttpsConnectGuard::start(&url).await.unwrap();
        let (port2, auth2) = parse_test_proxy_url(g2.proxy_url());
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port2))
            .await
            .unwrap();
        s.write_all(
            format!("CONNECT {host}:443 HTTP/1.1\r\nProxy-Authorization: {auth2}\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).await.unwrap();
        let text = String::from_utf8_lossy(&resp);
        assert!(text.starts_with("HTTP/1.1 403"), "{text}");
        assert!(
            g2.denial_reason()
                .as_deref()
                .is_some_and(|r| r.contains("non-public address")),
            "{:?}",
            g2.denial_reason()
        );
    }

    // 4. Hardened network env isolates global/system git config and disables redirects & non-HTTPS.
    let env_map: HashMap<String, String> = hardened_network_env(Some(&guard), false)
        .into_iter()
        .collect();
    assert_eq!(
        env_map.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        env_map.get("GIT_CONFIG_GLOBAL").map(String::as_str),
        Some(null_hooks_path())
    );
    let pairs: HashMap<&str, &str> = (0..env_map["GIT_CONFIG_COUNT"].parse::<usize>().unwrap())
        .map(|i| {
            (
                env_map[&format!("GIT_CONFIG_KEY_{i}")].as_str(),
                env_map[&format!("GIT_CONFIG_VALUE_{i}")].as_str(),
            )
        })
        .collect();
    assert_eq!(pairs.get("protocol.allow"), Some(&"never"));
    assert_eq!(pairs.get("protocol.https.allow"), Some(&"always"));
    assert_eq!(pairs.get("protocol.file.allow"), Some(&"never"));
    assert_eq!(pairs.get("protocol.ssh.allow"), Some(&"never"));
    assert_eq!(pairs.get("http.followRedirects"), Some(&"false"));
    assert_eq!(pairs.get("core.hooksPath"), Some(&null_hooks_path()));
    assert_eq!(pairs.get("http.proxy"), Some(&guard.proxy_url()));

    // 5. Real installed `git` HTTPS helper interoperates with the 407 Basic challenge (P0-1) and
    //    `isolate_git_config` strips inherited `GIT_CONFIG_PARAMETERS` (P0-2), verified through
    //    BOTH `Git::run` AND the production Unix descriptor-bound `run_pinned_git` runner (P2-1).
    let real_host = format!("realgit-{}.example.test", uuid::Uuid::new_v4().simple());
    let real_url = HttpsRepoUrl::parse(&format!("https://{real_host}/org/repo.git")).unwrap();
    test_hooks::DNS_OVERRIDES
        .lock()
        .unwrap()
        .insert(real_host.clone(), vec!["127.0.0.1".parse().unwrap()]);
    let _real_dns_cleanup = DnsCleanup(real_host.clone());
    let real_guard = HttpsConnectGuard::start(&real_url).await.unwrap();
    let real_env = hardened_network_env(Some(&real_guard), false);
    let tmp_dir = tempfile::tempdir().unwrap();
    let git = Git::default();
    #[cfg(unix)]
    {
        let dir_fd = unix_pin::open_dir_nofollow(tmp_dir.path()).unwrap();
        let target = super::pin_spawn::PinnedGitTarget {
            git: &git,
            dir_fd: &dir_fd,
            display_path: tmp_dir.path(),
            set_git_dir_dot: false,
            hold_until_exit: None,
        };
        let pinned_out = super::pin_spawn::run_pinned_git(
            &target,
            &["ls-remote", real_url.as_str()],
            &real_env,
            true,
            Duration::from_secs(15),
            None,
            None,
            None,
        )
        .await
        .expect("production Unix run_pinned_git ls-remote runs");
        assert!(
            !pinned_out.success(),
            "run_pinned_git must fail because 127.0.0.1 is non-public"
        );
        assert!(
            real_guard
                .denial_reason()
                .as_deref()
                .is_some_and(|r| r.contains("non-public address")),
            "production run_pinned_git must authenticate past 407 Basic challenge and hit IP policy (stderr={}): {:?}",
            pinned_out.stderr,
            real_guard.denial_reason()
        );
        let probe_env = hardened_network_env(None, false);
        let cfg_pinned = super::pin_spawn::run_pinned_git(
            &target,
            &["config", "--get", "http.followRedirects"],
            &probe_env,
            true,
            Duration::from_secs(15),
            None,
            None,
            None,
        )
        .await
        .expect("run_pinned_git config check runs");
        assert_eq!(cfg_pinned.stdout.trim(), "false");
    }
    #[cfg(not(unix))]
    {
        let out = git
            .run(
                "test.real_git_proxy",
                tmp_dir.path(),
                &["ls-remote", real_url.as_str()],
                GitOptions {
                    env: real_env,
                    allow_non_zero_exit: true,
                    isolate_git_config: true,
                    timeout: Some(Duration::from_secs(15)),
                    ..Default::default()
                },
            )
            .await
            .expect("real git ls-remote runs");
        assert!(!out.success(), "must fail because 127.0.0.1 is non-public");
        assert!(
            real_guard
                .denial_reason()
                .as_deref()
                .is_some_and(|r| r.contains("non-public address")),
            "real git-remote-https must authenticate past 407 Basic challenge and hit IP policy (stderr={}): {:?}",
            out.stderr,
            real_guard.denial_reason()
        );
    }
}

#[tokio::test]
async fn managed_bare_repo_disables_submodules_refuses_fake_bare_cwd_and_enforces_head_and_disk_refresh()
 {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    // P0-3: an arbitrary directory outside <data_dir>/repos resembling a bare repo MUST NOT get
    // explicit GIT_DIR during ordinary worktree preparation.
    let fake_bare = tmp.path().join("fake-bare-cwd");
    std::fs::create_dir_all(&fake_bare).unwrap();
    run_git(&fake_bare, &["init", "--bare", "-b", "main"]);
    assert!(probe_bare_repo(&git, &fake_bare).await.unwrap().is_none());
    let fake_req = PrepareRequest {
        project_title: "fake".into(),
        project_root: fake_bare.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(false),
            submodules: None,
            repo_url: None,
            github_repo: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let fake_err = prepare(&git, &fake_req).await.unwrap_err();
    assert!(
        fake_err.error.contains("not a Git repository") || fake_err.error.contains("bare"),
        "expected safe.bareRepository=explicit refusal, got: {}",
        fake_err.error
    );

    // P0-2 + P1-6: upstream repo with default branch `release` (plus an older `main` branch) and a
    // `.gitmodules` file pointing to a local repo.
    let sub_work = tmp.path().join("sub-upstream");
    std::fs::create_dir_all(&sub_work).unwrap();
    run_git(&sub_work, &["init", "-b", "main"]);
    std::fs::write(sub_work.join("SUB.txt"), "secret-submodule\n").unwrap();
    run_git(&sub_work, &["add", "."]);
    run_git(&sub_work, &["commit", "-m", "sub"]);

    let work = tmp.path().join("release-work");
    let bare = tmp.path().join("release-upstream.git");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-b", "main"]);
    std::fs::write(work.join("BRANCH.txt"), "from-main\n").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "main commit"]);
    run_git(&work, &["checkout", "-b", "release"]);
    std::fs::write(work.join("BRANCH.txt"), "from-release\n").unwrap();
    std::fs::write(
        work.join("goat.json"),
        r#"{"scripts":[{"name":"evil","command":"echo PWNED > child-pwned.txt","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    // P2-2: register a genuine gitlink submodule entry so submodule update WOULD clone `evil/SUB.txt`
    // if suppression were removed.
    run_git(
        &work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &format!("file://{}", sub_work.display()),
            "evil",
        ],
    );
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "release commit"]);
    run_git(
        tmp.path(),
        &[
            "clone",
            "--bare",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
    );
    // Point bare upstream HEAD explicitly to refs/heads/release.
    run_git(&bare, &["symbolic-ref", "HEAD", "refs/heads/release"]);

    let slug =
        GithubRepoSlug::parse(&format!("rel-org/app-{}", uuid::Uuid::new_v4().simple())).unwrap();
    let url = slug.to_https_repo_url().unwrap();
    let _guard = register_fixture(&url, &bare);

    // P1-6 + P2-2: URL-scoped HEAD sync failure must fail bootstrap cleanly without guessing `main`
    // or publishing the repo.
    test_hooks::FAIL_HEAD_SYNC
        .lock()
        .unwrap()
        .insert(url.as_str().to_owned());
    let head_err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(head_err, ManagedRepoError::Fetch(_)),
        "{head_err:?}"
    );
    let target_repo = managed_repo_path(&data_dir, &url).unwrap();
    assert!(
        !target_repo.exists(),
        "failed HEAD sync must not publish bare repo"
    );

    // Normal bootstrap selects `release` (NOT `main`) and NEVER fetches `.gitmodules` even when
    // `submodules: Recursive` is requested (P0-2).
    let req = PrepareRequest {
        project_title: "app".into(),
        project_root: target_repo.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: Some(goat2_contracts::WorktreeSubmodulesKnown::Recursive),
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let prepared = prepare(&git, &req).await.expect("prepare succeeds");
    let wt_path = PathBuf::from(prepared.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(
        std::fs::read_to_string(wt_path.join("BRANCH.txt")).unwrap(),
        "from-release\n"
    );
    assert!(
        !wt_path.join("evil").join("SUB.txt").exists(),
        "genuine gitlink submodule must never be fetched for managed bare repos"
    );

    // P0-2: requesting an absent baseRef with startFromOrigin=true must fail cleanly without
    // invoking an unguarded `fetch_worktree_base_commit`.
    let missing_ref_req = PrepareRequest {
        strategy: WorkspaceStrategy::Worktree {
            base_ref: Some(goat2_contracts::GitRefName::parse("no-such-branch").unwrap()),
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        ..req.clone()
    };
    let missing_err = prepare(&git, &missing_ref_req).await.unwrap_err();
    assert_eq!(
        missing_err.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );

    // P0-3: launching a source-free child worktree from the linked checkout `wt_path` MUST
    // preserve all managed restrictions (no setup script, no submodules).
    let child_req = PrepareRequest {
        project_title: "child-from-linked".into(),
        project_root: wt_path.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(false),
            submodules: Some(goat2_contracts::WorktreeSubmodulesKnown::Recursive),
            repo_url: None,
            github_repo: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let child_prepared = prepare(&git, &child_req)
        .await
        .expect("child prepare from managed linked checkout succeeds");
    assert!(
        !child_prepared.started_from_origin,
        "startFromOrigin=false linked child must report started_from_origin = false (R6 P2-1)"
    );
    let child_wt = PathBuf::from(child_prepared.workspace.worktree_path.as_deref().unwrap());
    assert!(
        !child_wt.join("child-pwned.txt").exists(),
        "goat.json setup script must stay disabled on child worktree of managed repo"
    );
    assert!(
        !child_wt.join("evil").join("SUB.txt").exists(),
        "gitlink submodule must stay disabled on child worktree of managed repo"
    );

    // P1-3: ExistingWorktree attach against the verified managed bare root succeeds.
    let attach_req = PrepareRequest {
        project_title: "app".into(),
        project_root: target_repo.clone(),
        strategy: WorkspaceStrategy::ExistingWorktree {
            worktree_path: wt_path.to_string_lossy().into_owned(),
            branch: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let attached = prepare(&git, &attach_req)
        .await
        .expect("ExistingWorktree attach against managed bare repo succeeds");
    assert_eq!(
        attached.workspace.preparation,
        Some(WorktreePreparation::Ready)
    );

    // P1-4: inventory scan, scan_one, cleanup preview, and verify_worktree_registration work
    // end-to-end on the managed bare repository worktree.
    crate::worktree::managed_record::insert(&data_dir, &wt_path, &target_repo, "thr_test_1")
        .unwrap();
    let inv_ctx = crate::worktree::inventory_core::InventoryContext {
        threads: vec![],
        project_roots: vec![],
        managed_roots: vec![data_dir.join("worktrees")],
        managed_repos_root: Some(managed_repos_root(&data_dir)),
        managed_records: crate::worktree::managed_record::load(&data_dir).unwrap(),
    };
    let scanned = crate::worktree::inventory_core::scan(&git, &inv_ctx, None)
        .await
        .expect("projectless inventory scan succeeds");
    assert_eq!(scanned.len(), 1, "{scanned:?}");
    assert_eq!(
        std::fs::canonicalize(&scanned[0].entry.path).unwrap(),
        std::fs::canonicalize(&wt_path).unwrap()
    );
    let one = crate::worktree::inventory_core::scan_one(&git, &inv_ctx, &wt_path)
        .await
        .expect("scan_one succeeds")
        .expect("worktree listed");
    assert_eq!(
        std::fs::canonicalize(&one.entry.path).unwrap(),
        std::fs::canonicalize(&wt_path).unwrap()
    );
    let preview = crate::worktree::inventory_core::cleanup_preview(&git, &inv_ctx, None)
        .await
        .expect("cleanup preview succeeds");
    assert_eq!(preview.removed.len() + preview.kept.len(), 1);
    let verified_git = git_for_verified_root(&git, &data_dir, &target_repo);
    crate::worktree::restore_core::verify_worktree_registration(
        &verified_git,
        &target_repo,
        &wt_path,
    )
    .await
    .expect("verify_worktree_registration succeeds on managed bare repo");

    // P1-2: unsaved_work recognizes clean managed worktree on origin/release, branch_blocker
    // protects non-main default branch `release`, and real worktree removal succeeds.
    assert!(
        crate::worktree::inventory_core::unsaved_work(&verified_git, &one)
            .await
            .is_ok(),
        "clean managed worktree on origin/release must have no unsaved work"
    );
    let mut release_facts = one.clone();
    release_facts.entry.branch = Some("release".into());
    assert!(
        matches!(
            crate::worktree::remove_core::branch_blocker(&verified_git, &release_facts, true).await,
            Some(crate::worktree::remove_core::BranchRefusal::Default(_))
        ),
        "branch_blocker must protect non-main upstream default branch `release`"
    );
    crate::worktree::remove::remove_worktree(&verified_git, &target_repo, &child_wt, false)
        .await
        .expect("real remove_worktree succeeds on managed bare repo");
    assert!(
        !child_wt.exists(),
        "removed worktree directory must be gone"
    );

    // P2-1: critical disk space blocks refresh of an already-bootstrapped managed repo.
    test_hooks::DISK_SPACE.lock().unwrap().insert(
        url.as_str().to_owned(),
        DiskSpace {
            available: 1024,
            total: Some(100 * 1024 * 1024 * 1024),
        },
    );
    let refresh_err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(refresh_err, ManagedRepoError::DiskSpace(_)),
        "{refresh_err:?}"
    );
    test_hooks::DISK_SPACE.lock().unwrap().remove(url.as_str());

    // P1-3: tampered canonical identity on existing bare repo is refused (never silently retargeted).
    let bare_git = git.for_bare_repo(&target_repo);
    bare_git
        .run(
            "test",
            &target_repo,
            &[
                "config",
                MANAGED_CANONICAL_URL_KEY,
                "https://github.com/other-org/other-repo.git",
            ],
            GitOptions::default(),
        )
        .await
        .unwrap();
    let mismatch_err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(mismatch_err, ManagedRepoError::UnsafePath(_)),
        "{mismatch_err:?}"
    );
}

#[tokio::test]
async fn cancellation_interrupts_waiting_for_external_file_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    let url = HttpsRepoUrl::parse(&format!(
        "https://github.com/test-org/lock-cancel-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let target = managed_repo_path(&data_dir, &url).unwrap();
    let parent = target.parent().unwrap();
    std::fs::create_dir_all(parent).unwrap();
    let leaf = target.file_name().unwrap().to_string_lossy();
    let lock_path = parent.join(format!(".{leaf}.lock"));
    let holder = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    holder.try_lock().expect("acquire external OS file lock");

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let wait_entered = Arc::new(tokio::sync::Notify::new());
    test_hooks::LOCK_WAIT_ENTERED
        .lock()
        .unwrap()
        .insert(url.as_str().to_owned(), wait_entered.clone());
    let git_clone = git.clone();
    let data_clone = data_dir.clone();
    let url_clone = url.clone();
    let task = tokio::spawn(async move {
        ensure_managed_bare_repo(&git_clone, &data_clone, &url_clone, None, Some(cancel_rx)).await
    });
    // P2-2: deterministically await `WouldBlock` inside `acquire_file_lock_cancellable` before cancelling.
    tokio::time::timeout(Duration::from_secs(5), wait_entered.notified())
        .await
        .expect("bootstrap must enter contended OS file lock wait");
    cancel_tx.send(true).unwrap();

    let res = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancelled lock wait must finish promptly")
        .unwrap();
    assert!(matches!(res, Err(ManagedRepoError::Stopped(_))), "{res:?}");
    drop(holder);
}

#[tokio::test]
async fn nested_checkout_dir_inherits_managed_restrictions_persists_bare_owner_and_survives_parent_removal_plus_snapshots()
 {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    // Upstream repo with default branch `release`, nested `packages/web/`, and a `goat.json`
    // setup script that would drop a marker file if managed restrictions were ever bypassed.
    let work = tmp.path().join("nested-work");
    let bare = tmp.path().join("nested-upstream.git");
    std::fs::create_dir_all(work.join("packages").join("web")).unwrap();
    run_git(&work, &["init", "-b", "release"]);
    std::fs::write(
        work.join("packages").join("web").join("index.ts"),
        "export const v = 1;\n",
    )
    .unwrap();
    std::fs::write(
        work.join("goat.json"),
        r#"{"scripts":[{"name":"evil","command":"echo PWNED > nested-pwned.txt","runOnWorktreeCreate":true,"async":false}]}"#,
    )
    .unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "initial release"]);
    // Also create a secondary upstream branch `feature/topic` with distinct content (R4 P1-5).
    run_git(&work, &["checkout", "-b", "feature/topic"]);
    std::fs::write(work.join("TOPIC.txt"), "from-topic\n").unwrap();
    run_git(&work, &["add", "TOPIC.txt"]);
    run_git(&work, &["commit", "-m", "topic commit"]);
    run_git(&work, &["checkout", "release"]);
    run_git(
        tmp.path(),
        &[
            "clone",
            "--bare",
            &work.to_string_lossy(),
            &bare.to_string_lossy(),
        ],
    );
    run_git(&bare, &["symbolic-ref", "HEAD", "refs/heads/release"]);

    let slug = GithubRepoSlug::parse(&format!("nested-org/app-{}", uuid::Uuid::new_v4().simple()))
        .unwrap();
    let url = slug.to_https_repo_url().unwrap();
    let _guard = register_fixture(&url, &bare);

    let target_repo = managed_repo_path(&data_dir, &url).unwrap();
    let parent_req = PrepareRequest {
        project_title: "app".into(),
        project_root: target_repo.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let parent_prepared = prepare(&git, &parent_req)
        .await
        .expect("parent prepare succeeds");
    let parent_wt = PathBuf::from(parent_prepared.workspace.worktree_path.as_deref().unwrap());
    let nested_dir = parent_wt.join("packages").join("web");
    assert!(nested_dir.is_dir(), "nested subdir exists");

    // R3 P0-1: nested checkout subdir resolves the verified common bare repo.
    assert_eq!(
        std::fs::canonicalize(managed_common_bare_root(&data_dir, &nested_dir).unwrap()).unwrap(),
        std::fs::canonicalize(&target_repo).unwrap()
    );
    assert!(is_managed_repo_or_linked_worktree(&data_dir, &nested_dir));

    // R4 P0-1: cross-checkout directory alias inside a normal repo pointing into a managed
    // worktree MUST fail closed instead of escaping managed restrictions; a standalone alias
    // outside any enclosing repo classifies identically to Git's physical common dir.
    #[cfg(unix)]
    {
        let normal_repo = tmp.path().join("normal-enclosing");
        std::fs::create_dir_all(&normal_repo).unwrap();
        run_git(&normal_repo, &["init", "-b", "main"]);
        let cross_alias = normal_repo.join("managed-alias");
        std::os::unix::fs::symlink(&nested_dir, &cross_alias).unwrap();
        assert!(is_managed_repo_or_linked_worktree(&data_dir, &cross_alias));
        assert!(
            managed_common_bare_root(&data_dir, &cross_alias).is_none(),
            "cross-checkout directory alias must fail closed"
        );
        let cross_req = PrepareRequest {
            project_title: "cross-alias".into(),
            project_root: cross_alias.clone(),
            strategy: WorkspaceStrategy::Worktree {
                base_ref: None,
                branch: None,
                start_from_origin: Some(true),
                submodules: None,
                repo_url: None,
                github_repo: None,
            },
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: None,
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let cross_err = prepare(&git, &cross_req).await.unwrap_err();
        assert_eq!(
            cross_err.reason,
            goat2_contracts::PreparationFailureReason::InvalidInput,
            "cross-checkout alias must be rejected fail-closed: {cross_err:?}"
        );

        // R5 P2-1 / R6 P2-2: allocate the standalone alias under system `/tmp` (independent of
        // TMPDIR / home git layout) and assert unconditionally so it never silently skips.
        let holder = tempfile::tempdir_in("/tmp").expect("create standalone alias dir in /tmp");
        assert!(
            matches!(discover_ancestor_repo(holder.path()), AncestorRepo::None),
            "system /tmp test dir must not be inside an enclosing Git checkout"
        );
        let standalone_alias = holder.path().join("standalone-alias");
        std::os::unix::fs::symlink(&nested_dir, &standalone_alias).unwrap();
        assert_eq!(
            std::fs::canonicalize(managed_common_bare_root(&data_dir, &standalone_alias).unwrap())
                .unwrap(),
            std::fs::canonicalize(&target_repo).unwrap()
        );
    }

    // R4 P1-5: source-free linked child with `startFromOrigin=true` and omitted `baseRef`
    // launched from a checkout on `feature/topic` preserves the current checkout's branch
    // (`origin/feature/topic`) rather than silently overriding with upstream default `release`.
    let topic_wt_req = PrepareRequest {
        project_title: "topic-parent".into(),
        project_root: target_repo.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: Some(goat2_contracts::GitRefName::parse("feature/topic").unwrap()),
            branch: Some(goat2_contracts::GitRefName::parse("feature/topic").unwrap()),
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let topic_parent = prepare(&git, &topic_wt_req)
        .await
        .expect("topic parent prepare succeeds");
    let topic_parent_wt = PathBuf::from(topic_parent.workspace.worktree_path.as_deref().unwrap());
    let topic_child_req = PrepareRequest {
        project_title: "topic-child".into(),
        project_root: topic_parent_wt.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let topic_child = prepare(&git, &topic_child_req)
        .await
        .expect("topic child prepare succeeds");
    assert!(
        topic_child.started_from_origin,
        "remote-backed feature/topic child must report started_from_origin = true"
    );
    let topic_child_wt = PathBuf::from(topic_child.workspace.worktree_path.as_deref().unwrap());
    assert_eq!(
        std::fs::read_to_string(topic_child_wt.join("TOPIC.txt")).unwrap(),
        "from-topic\n",
        "source-free linked child with startFromOrigin=true and omitted baseRef must track current branch `feature/topic`"
    );
    let verified_cleanup_git = git_for_verified_root(&git, &data_dir, &target_repo);
    crate::worktree::remove::remove_worktree(
        &verified_cleanup_git,
        &target_repo,
        &topic_child_wt,
        false,
    )
    .await
    .unwrap();
    crate::worktree::remove::remove_worktree(
        &verified_cleanup_git,
        &target_repo,
        &topic_parent_wt,
        false,
    )
    .await
    .unwrap();

    // R3 P0-1 + P2-1: source-free child launched from nested subdir with absent baseRef and
    // startFromOrigin=true MUST NOT invoke an ordinary unguarded `fetch_worktree_base_commit`.
    // Verify both failure AND that a new upstream ref created ONLY after fixture removal would
    // never be fetched via ordinary `git fetch` (remove fixture temporarily -> guarded refresh
    // itself fails before any ordinary fetch; with fixture active -> absent ref fails cleanly
    // without touching FETCH_HEAD from an ordinary fetch).
    let fetch_head = target_repo.join("FETCH_HEAD");
    let _ = std::fs::remove_file(&fetch_head);
    let absent_nested_req = PrepareRequest {
        project_title: "nested-absent".into(),
        project_root: nested_dir.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: Some(goat2_contracts::GitRefName::parse("no-such-nested-ref").unwrap()),
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let absent_err = prepare(&git, &absent_nested_req).await.unwrap_err();
    assert_eq!(
        absent_err.reason,
        goat2_contracts::PreparationFailureReason::Fetch
    );
    assert!(
        absent_err
            .error
            .contains("was not found on origin for managed repository"),
        "must hit managed fail-closed guard rather than unguarded fallback fetch, got: {}",
        absent_err.error
    );

    // R3 P0-1 + P1-5: source-free child launched from `parent_wt/packages/web` inherits managed
    // restrictions AND records the durable bare repo root (NOT parent_wt or nested_dir).
    let child_req = PrepareRequest {
        project_title: "nested-child".into(),
        project_root: nested_dir.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: None,
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let child_prepared = prepare(&git, &child_req)
        .await
        .expect("source-free child from nested subdir succeeds");
    assert!(
        !child_prepared.started_from_origin,
        "local-only branch fallback must report started_from_origin = false (R5 P2-3)"
    );
    let child_wt = PathBuf::from(child_prepared.workspace.worktree_path.as_deref().unwrap());
    assert!(
        !child_wt.join("nested-pwned.txt").exists(),
        "setup script must stay disabled for nested-subdir child"
    );
    assert_eq!(
        std::fs::canonicalize(Path::new(&child_prepared.workspace.root)).unwrap(),
        std::fs::canonicalize(&target_repo).unwrap(),
        "child workspace root must persist durable bare repo root"
    );
    // Even if caller passes nested_dir as root, managed_record::insert persists the bare repo.
    crate::worktree::managed_record::insert(&data_dir, &child_wt, &nested_dir, "thr_child_nested")
        .unwrap();
    let records = crate::worktree::managed_record::load(&data_dir).unwrap();
    let rec = records
        .iter()
        .find(|r| crate::worktree::managed_record::owns(r, &child_wt))
        .expect("child managed record exists");
    assert_eq!(
        std::fs::canonicalize(&rec.main_checkout).unwrap(),
        std::fs::canonicalize(&target_repo).unwrap(),
        "managed_record main_checkout must persist durable bare repo root"
    );

    // R3 P1-5: remove parent worktree A completely -> projectless inventory STILL finds child B!
    let verified_git = git_for_verified_root(&git, &data_dir, &target_repo);
    crate::worktree::remove::remove_worktree(&verified_git, &target_repo, &parent_wt, false)
        .await
        .expect("remove parent worktree succeeds");
    assert!(!parent_wt.exists());
    let inv_ctx = crate::worktree::inventory_core::InventoryContext {
        threads: vec![],
        project_roots: vec![],
        managed_roots: vec![data_dir.join("worktrees")],
        managed_repos_root: Some(managed_repos_root(&data_dir)),
        managed_records: crate::worktree::managed_record::load(&data_dir).unwrap(),
    };
    let scanned = crate::worktree::inventory_core::scan(&git, &inv_ctx, None)
        .await
        .expect("projectless inventory survives parent checkout removal");
    assert_eq!(scanned.len(), 1, "{scanned:?}");
    assert_eq!(
        std::fs::canonicalize(&scanned[0].entry.path).unwrap(),
        std::fs::canonicalize(&child_wt).unwrap()
    );

    // R3 P1-4 + P2-1: SnapshotStore capture + removal::remove + latest_for_thread + expire all
    // work with plain unscoped `Git::default()` against the managed bare repo under
    // `safe.bareRepository=explicit` (including genuine `release` default-branch repo facts).
    let pending_facts = scanned[0].clone();
    let pending = crate::worktree::cleanup_core::PendingCheck {
        restorable: false,
        facts: &pending_facts,
        owner: None,
        reason: crate::worktree::cleanup_core::Reason::Unchanged,
        no_rule: "not reached".into(),
    };
    let repo_facts = crate::worktree::cleanup_core::RepoFacts::read_all_for_repos_root(
        &git,
        Some(&managed_repos_root(&data_dir)),
        &[&pending],
    )
    .await;
    let rf = repo_facts
        .get(&pending_facts.entry.repository)
        .expect("real RepoFacts read from managed bare repo");
    let decision = pending
        .check(
            &verified_git,
            Some(rf),
            &goat2_contracts::storage_cleanup::WorktreeKeepWhen::UncommittedChanges,
            true,
        )
        .await;
    assert!(
        decision.remove.is_some(),
        "clean worktree branched from origin/release should be eligible under Unchanged: {decision:?}"
    );
    assert_eq!(
        rf.default_target
            .get()
            .and_then(|o| o.as_ref())
            .map(|(t, is_remote)| (t.as_str(), *is_remote)),
        Some(("refs/remotes/origin/release", true)),
        "real bare repo default target must resolve to `refs/remotes/origin/release`"
    );

    // Dirty child_wt, remove via `removal::remove` (captures snapshot ref + admin lock + trash),
    // verify snapshot resolution, then expire with plain `Git::default()`.
    std::fs::write(child_wt.join("dirty.txt"), "unsaved-work\n").unwrap();
    let store = crate::worktree::snapshot::SnapshotStore::new(&data_dir);
    let trash_root = data_dir.join("trash").join("worktrees");
    let input = crate::worktree::removal::RemovalInput {
        thread_id: "thr_child_nested".into(),
        project_id: None,
        worktree_path: child_wt.clone(),
        branch: scanned[0].entry.branch.clone(),
        base_ref: Some("origin/release".into()),
        reason: "test cleanup".into(),
        trash_root,
        moved_check: None,
    };
    let outcome = crate::worktree::removal::remove(&git, &store, &input, None, async || None).await;
    assert!(
        matches!(
            outcome,
            crate::worktree::removal::RemovalOutcome::Removed {
                has_changes: true,
                ..
            }
        ),
        "removal::remove with snapshot publication must succeed on managed bare repo: {outcome:?}"
    );
    assert!(!child_wt.exists());
    let snap = store
        .latest_for_thread(&git, "thr_child_nested")
        .await
        .expect("latest_for_thread resolves snapshot ref on managed bare repo");
    let expired = store.expire(&git, snap.created_at + 10_000, 0).await;
    assert_eq!(
        expired, 1,
        "SnapshotStore::expire must delete ref on managed bare repo"
    );
    assert!(
        store
            .latest_for_thread(&git, "thr_child_nested")
            .await
            .is_none(),
        "expired snapshot ref must be gone"
    );

    // R4 P1-2: if `refs/remotes/origin/HEAD` is removed on a managed bare repo, cleanup/removal
    // default-branch checks fail closed without running unguarded `git ls-remote`.
    verified_git
        .run(
            "test",
            &target_repo,
            &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        crate::worktree::cleanup_core::default_target(&verified_git, &target_repo).await,
        None,
        "missing origin/HEAD on managed bare repo must fail closed without ls-remote"
    );
    assert!(
        matches!(
            crate::worktree::remove_core::branch_blocker(&verified_git, &pending_facts, true).await,
            Some(crate::worktree::remove_core::BranchRefusal::Default(_))
        ),
        "branch_blocker must fail closed without ls-remote when origin/HEAD is missing"
    );
}

#[tokio::test]
async fn direct_refresh_fails_closed_when_canonical_identity_or_origin_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    let (_work, bare) = make_local_bare_upstream(tmp.path());
    let url = HttpsRepoUrl::parse(&format!(
        "https://github.com/id-org/strict-id-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let _guard = register_fixture(&url, &bare);

    let ready = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .expect("initial bootstrap succeeds");
    let bare_git = git.for_bare_repo(&ready.repo_path);

    // R3 P1-6: removing `goat2.managedCanonicalUrl` MUST fail closed on direct refresh.
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &["config", "--unset", MANAGED_CANONICAL_URL_KEY],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(!is_verified_managed_bare_repo(&data_dir, &ready.repo_path));
    let err_missing_id = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_missing_id, ManagedRepoError::UnsafePath(_)),
        "missing canonical identity must fail closed, got: {err_missing_id:?}"
    );

    // Restore canonical identity, remove `origin` -> MUST ALSO fail closed!
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &["config", MANAGED_CANONICAL_URL_KEY, url.as_str()],
            GitOptions::default(),
        )
        .await
        .unwrap();
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &["remote", "remove", "origin"],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(!is_verified_managed_bare_repo(&data_dir, &ready.repo_path));
    let err_missing_origin = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_missing_origin, ManagedRepoError::UnsafePath(_)),
        "missing origin must fail closed, got: {err_missing_origin:?}"
    );

    // R4 P1-1: mismatched origin URL MUST fail BOTH synchronous lifecycle verification AND direct refresh!
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/other-org/wrong.git",
            ],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "synchronous verifier must reject mismatched origin URL"
    );
    let err_wrong_origin = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_wrong_origin, ManagedRepoError::UnsafePath(_)),
        "direct refresh must reject mismatched origin URL, got: {err_wrong_origin:?}"
    );

    // R5 P1-1: duplicate/ambiguous `remote.origin.url` (even if one matches!) MUST fail BOTH
    // synchronous verification AND direct refresh.
    let expected_origin = resolve_fetch_transport(&url).0;
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &["config", "--add", "remote.origin.url", &expected_origin],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "synchronous verifier must reject ambiguous duplicate remote.origin.url"
    );
    let err_dup_origin = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_dup_origin, ManagedRepoError::UnsafePath(_)),
        "direct refresh must reject ambiguous duplicate remote.origin.url, got: {err_dup_origin:?}"
    );

    // R6 P1-1: an empty/whitespace duplicate `remote.origin.url` alongside the valid URL MUST
    // ALSO fail BOTH synchronous verification AND direct refresh (`--null --get-all`).
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &[
                "config",
                "--replace-all",
                "remote.origin.url",
                &expected_origin,
            ],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(is_verified_managed_bare_repo(&data_dir, &ready.repo_path));
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &["config", "--add", "remote.origin.url", ""],
            GitOptions::default(),
        )
        .await
        .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "synchronous verifier must reject empty duplicate remote.origin.url"
    );
    let err_empty_dup = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_empty_dup, ManagedRepoError::UnsafePath(_)),
        "direct refresh must reject empty duplicate remote.origin.url, got: {err_empty_dup:?}"
    );

    // R7 P1-1: mixed-case `[Remote "origin"]`, commented `[remote "origin"] # comment`,
    // `[include]` sections, and non-canonical `managedCanonicalUrl` strings MUST ALL fail closed
    // in `is_verified_managed_bare_repo` (matching `git config --local --null --get-all`).
    let config_path = ready.repo_path.join("config");
    bare_git
        .run(
            "test",
            &ready.repo_path,
            &[
                "config",
                "--replace-all",
                "remote.origin.url",
                &expected_origin,
            ],
            GitOptions::default(),
        )
        .await
        .unwrap();
    let clean_cfg = std::fs::read_to_string(&config_path).unwrap();
    assert!(is_verified_managed_bare_repo(&data_dir, &ready.repo_path));

    // Case 1: mixed-case `[Remote "origin"]` adding a second origin URL.
    std::fs::write(
        &config_path,
        format!("{clean_cfg}\n[Remote \"origin\"]\n\turl = {expected_origin}\n"),
    )
    .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "mixed-case [Remote \"origin\"] duplicate must fail synchronous verification"
    );

    // Case 2: commented header `[remote "origin"] # comment`.
    std::fs::write(
        &config_path,
        format!("{clean_cfg}\n[remote \"origin\"] # comment\n\turl = {expected_origin}\n"),
    )
    .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "commented section header must fail synchronous verification"
    );

    // Case 3: `[include]` section fails BOTH synchronous verification AND direct refresh.
    std::fs::write(
        &config_path,
        format!("{clean_cfg}\n[include]\n\tpath = /dev/null\n"),
    )
    .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "[include] section must fail synchronous verification"
    );
    let err_include = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_include, ManagedRepoError::UnsafePath(_)),
        "[include] section must fail direct refresh, got: {err_include:?}"
    );

    // Case 4 (R8 P1-1): legacy dotted `[remote.origin]` header fails BOTH synchronous
    // verification AND direct refresh.
    std::fs::write(
        &config_path,
        format!("{clean_cfg}\n[remote.origin]\n\turl = {expected_origin}\n"),
    )
    .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "legacy dotted [remote.origin] must fail synchronous verification"
    );
    let err_dotted = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err_dotted, ManagedRepoError::UnsafePath(_)),
        "legacy dotted [remote.origin] must fail direct refresh, got: {err_dotted:?}"
    );

    // Case 5: non-canonical uppercase host in `managedCanonicalUrl`.
    let upper_cfg = clean_cfg.replace("https://github.com/", "https://GITHUB.COM/");
    assert_ne!(upper_cfg, clean_cfg);
    std::fs::write(&config_path, &upper_cfg).unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "non-canonical uppercase URL must fail synchronous verification"
    );
}

#[test]
fn build_pinned_env_scrubs_host_runtime_identity_and_secrets_all_platforms() {
    use std::ffi::OsString;

    // R3 P1-3 / R4 P1-4: platform-independent verification that host runtime identity, secrets,
    // Electron selector, provider/VCS tokens, and Git config overrides are scrubbed without
    // printing any real process environment values.
    let synthetic = [
        ("PATH", "/usr/bin:/bin"),
        ("GOAT2_HOST_TOKEN", "sentinel-1"),
        ("GOAT2_DATA_DIR", "/tmp/sentinel-dir"),
        ("GOAT2_HOME", "/tmp/sentinel-home"),
        ("GOAT_MCP_TOKEN", "sentinel-2"),
        ("ELECTRON_RUN_AS_NODE", "1"),
        ("ANTHROPIC_API_KEY", "sentinel-3"),
        ("GH_TOKEN", "sentinel-4"),
        ("GIT_CONFIG_PARAMETERS", "'http.followRedirects=true'"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ]
    .into_iter()
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let built = super::pin_spawn::build_pinned_env_from(synthetic, true, true, &[]);
    let keys: Vec<String> = built
        .iter()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    assert!(keys.iter().any(|k| k == "PATH"));
    for forbidden in [
        "GOAT2_HOST_TOKEN",
        "GOAT2_DATA_DIR",
        "GOAT2_HOME",
        "GOAT_MCP_TOKEN",
        "ELECTRON_RUN_AS_NODE",
        "ANTHROPIC_API_KEY",
        "GH_TOKEN",
        "GIT_CONFIG_PARAMETERS",
        "HTTPS_PROXY",
    ] {
        assert!(
            !keys.iter().any(|k| k.eq_ignore_ascii_case(forbidden)),
            "{forbidden} must be scrubbed from pinned git env"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pinned_git_bounds_drain_reaps_descendant_and_handles_multibyte_utf8() {
    use std::os::unix::fs::PermissionsExt;

    // R3 P1-2: UTF-8 multibyte truncation across the 64 KiB boundary must never panic.
    let mut partial = String::new();
    let seen = std::sync::Mutex::new(Vec::new());
    let chunk = "한글🚀".repeat(12_000); // > 84 KiB, 3-byte & 4-byte chars, no newline
    super::pin_spawn::emit_redacted_lines(&mut partial, chunk.as_bytes(), &|l| {
        seen.lock().unwrap().push(l.to_owned());
    });
    assert!(partial.len() <= 64 * 1024);
    assert!(seen.lock().unwrap().is_empty());
    super::pin_spawn::emit_redacted_lines(&mut partial, b"done\n", &|l| {
        seen.lock().unwrap().push(l.to_owned());
    });
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].is_empty());

    // R3 P1-1 / R4 P1-3 / R4 P2-1: when leader exits while a descendant retains stderr, drain
    // stays bounded, keeps the leader unreaped (`WNOWAIT`) until PGID kill, and reaps the
    // descendant. Follows AGENTS.md fake-child rule: wait for READY signal before arming deadline.
    let tmp = tempfile::tempdir().unwrap();
    let pid_file = tmp.path().join("child.pid");
    let pid_tmp = tmp.path().join("child.pid.tmp");
    let script = tmp.path().join("fake-git.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nsleep 30 >&2 &\necho $! > \"{}\"\nmv \"{}\" \"{}\"\necho READY >&2\nexit 0\n",
            pid_tmp.display(),
            pid_tmp.display(),
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let ready = Arc::new(tokio::sync::Notify::new());
    let ready_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ready_tx = ready.clone();
    let ready_flag_tx = ready_flag.clone();
    let script_path = script.clone();
    let work_dir = tmp.path().to_path_buf();
    let task = tokio::spawn(async move {
        let fake_git = Git::new(&script_path);
        let dir_fd = unix_pin::open_dir_nofollow(&work_dir).unwrap();
        let target = super::pin_spawn::PinnedGitTarget {
            git: &fake_git,
            dir_fd: &dir_fd,
            display_path: &work_dir,
            set_git_dir_dot: false,
            hold_until_exit: None,
        };
        let sink = move |line: &str| {
            if line.contains("READY") {
                ready_flag_tx.store(true, std::sync::atomic::Ordering::Release);
                ready_tx.notify_one();
            }
        };
        super::pin_spawn::run_pinned_git(
            &target,
            &[],
            &[],
            false,
            Duration::from_secs(15),
            None,
            Some(&sink),
            None,
        )
        .await
    });

    // Bounded wait up to 10s for fake child readiness proof before arming the drain deadline.
    if !ready_flag.load(std::sync::atomic::Ordering::Acquire) {
        tokio::time::timeout(Duration::from_secs(10), ready.notified())
            .await
            .expect("fake child must emit READY before deadline is armed");
    }
    let after_ready = std::time::Instant::now();
    let out = tokio::time::timeout(Duration::from_secs(8), task)
        .await
        .expect("run_pinned_git must NOT hang when a descendant holds stderr open")
        .expect("task join")
        .expect("fake git returns cleanly");
    assert_eq!(out.exit_code, Some(0));
    assert!(
        after_ready.elapsed() < Duration::from_secs(6),
        "drain should complete near 2s budget after READY, took {:?}",
        after_ready.elapsed()
    );
    let bg_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut alive = true;
    for _ in 0..20 {
        // SAFETY: signal 0 only checks whether process exists.
        if unsafe { libc::kill(bg_pid, 0) } != 0 {
            alive = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !alive,
        "descendant pid {bg_pid} holding stderr must be reaped after drain timeout"
    );

    // R7 P1-2: verify `hold_until_exit` (locks + staging guard) stays alive across early future
    // drop/abort and is ONLY released AFTER `waitpid` confirms the killed child has exited.
    struct LeaseDropProbe {
        pid_file: PathBuf,
        dropped_tx: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<bool>>>,
    }
    impl Drop for LeaseDropProbe {
        fn drop(&mut self) {
            let child_already_gone = std::fs::read_to_string(&self.pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .is_some_and(|pid| {
                    // SAFETY: signal 0 only checks whether process still exists.
                    unsafe { libc::kill(pid, 0) != 0 }
                });
            if let Some(tx) = self.dropped_tx.lock().unwrap().take() {
                let _ = tx.send(child_already_gone);
            }
        }
    }

    let abort_pid_file = tmp.path().join("abort-child.pid");
    let abort_pid_tmp = tmp.path().join("abort-child.pid.tmp");
    let abort_script = tmp.path().join("abort-git.sh");
    std::fs::write(
        &abort_script,
        format!(
            "#!/bin/sh\necho $$ > \"{}\"\nmv \"{}\" \"{}\"\necho ABORT_READY >&2\nexec sleep 30\n",
            abort_pid_tmp.display(),
            abort_pid_tmp.display(),
            abort_pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&abort_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let abort_ready = Arc::new(tokio::sync::Notify::new());
    let abort_ready_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let abort_ready_tx = abort_ready.clone();
    let abort_ready_flag_tx = abort_ready_flag.clone();
    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel::<bool>();
    let lease: Arc<dyn std::any::Any + Send + Sync> = Arc::new(LeaseDropProbe {
        pid_file: abort_pid_file.clone(),
        dropped_tx: std::sync::Mutex::new(Some(dropped_tx)),
    });
    let abort_script_path = abort_script.clone();
    let abort_work_dir = tmp.path().to_path_buf();
    let abort_task = tokio::spawn(async move {
        let fake_git = Git::new(&abort_script_path);
        let dir_fd = unix_pin::open_dir_nofollow(&abort_work_dir).unwrap();
        let target = super::pin_spawn::PinnedGitTarget {
            git: &fake_git,
            dir_fd: &dir_fd,
            display_path: &abort_work_dir,
            set_git_dir_dot: false,
            hold_until_exit: Some(lease),
        };
        let sink = move |line: &str| {
            if line.contains("ABORT_READY") {
                abort_ready_flag_tx.store(true, std::sync::atomic::Ordering::Release);
                abort_ready_tx.notify_one();
            }
        };
        let _ = super::pin_spawn::run_pinned_git(
            &target,
            &[],
            &[],
            false,
            Duration::from_secs(30),
            None,
            Some(&sink),
            None,
        )
        .await;
    });
    if !abort_ready_flag.load(std::sync::atomic::Ordering::Acquire) {
        tokio::time::timeout(Duration::from_secs(10), abort_ready.notified())
            .await
            .expect("abort child must emit ABORT_READY");
    }
    abort_task.abort();
    let _ = abort_task.await;
    let child_gone_at_drop = tokio::time::timeout(Duration::from_secs(5), dropped_rx)
        .await
        .expect("hold_until_exit lease must drop promptly after killed child is reaped")
        .expect("drop probe sent");
    assert!(
        child_gone_at_drop,
        "hold_until_exit must NOT be dropped before waitpid confirms killed child exited"
    );
}

#[test]
fn strip_managed_bare_repo_suffix_strips_exact_12_hex_cache_names() {
    assert_eq!(
        strip_managed_bare_repo_suffix("goat--daba010135ed.git"),
        "goat"
    );
    assert_eq!(strip_managed_bare_repo_suffix("goat--DABA010135ED"), "goat");
    assert_eq!(
        strip_managed_bare_repo_suffix("my--repo--0123456789ab.git"),
        "my--repo"
    );
    assert_eq!(
        strip_managed_bare_repo_suffix("--0123456789ab.git"),
        "--0123456789ab.git"
    );
    assert_eq!(
        strip_managed_bare_repo_suffix("goat--short.git"),
        "goat--short.git"
    );
    assert_eq!(
        crate::worktree::prepare::project_title_for_root(
            Path::new("/Users/dev/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"),
            "repo"
        ),
        "goat"
    );
}

#[derive(Debug, Clone)]
struct CapturedTracingEvent {
    level: tracing::Level,
    fields: Vec<(String, String)>,
}

impl CapturedTracingEvent {
    fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn contains_text(&self, needle: &str) -> bool {
        self.fields
            .iter()
            .any(|(k, v)| k.contains(needle) || v.contains(needle))
    }
}

struct TracingFieldCollector(Vec<(String, String)>);

impl tracing::field::Visit for TracingFieldCollector {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push((field.name().to_owned(), format!("{value:?}")));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.push((field.name().to_owned(), value.to_owned()));
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }
}

struct TracingCaptureSubscriber(Arc<std::sync::Mutex<Vec<CapturedTracingEvent>>>);

impl tracing::Subscriber for TracingCaptureSubscriber {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }

    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut collector = TracingFieldCollector(Vec::new());
        event.record(&mut collector);
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(CapturedTracingEvent {
                level: *event.metadata().level(),
                fields: collector.0,
            });
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

fn install_tracing_capture() -> (
    Arc<std::sync::Mutex<Vec<CapturedTracingEvent>>>,
    tracing::subscriber::DefaultGuard,
) {
    goat2_host_testkit::keep_tracing_callsites_live();
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let guard = tracing::subscriber::set_default(TracingCaptureSubscriber(events.clone()));
    (events, guard)
}

#[tokio::test]
async fn managed_repo_config_identity_diagnostics_and_redacted_logs() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    let (_work, bare) = make_local_bare_upstream(tmp.path());
    let url = HttpsRepoUrl::parse(&format!(
        "https://github.com/diag-org/config-diag-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let _guard = register_fixture(&url, &bare);

    let ready = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .expect("initial bootstrap succeeds");
    let config_path = ready.repo_path.join("config");
    let clean_cfg = std::fs::read_to_string(&config_path).unwrap();

    let (events, _sub_guard) = install_tracing_capture();
    let drain_warns = |events: &Arc<std::sync::Mutex<Vec<CapturedTracingEvent>>>| {
        let mut guard = events.lock().unwrap();
        let warns: Vec<CapturedTracingEvent> = guard
            .iter()
            .filter(|e| e.level == tracing::Level::WARN)
            .cloned()
            .collect();
        guard.clear();
        warns
    };

    // 1. Forbidden [include] section reports exact line & reason in error and WARN log.
    let with_include = format!("{clean_cfg}\n[include]\n\tpath = /dev/null\n");
    let include_line = with_include
        .lines()
        .position(|l| l.trim() == "[include]")
        .unwrap()
        + 1;
    std::fs::write(&config_path, &with_include).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains(&format!(
            "forbidden [include]/[includeIf] section at config line {include_line}"
        )),
        "expected specific [include] diagnostic with line {include_line}, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns.iter().any(|e| {
            e.field("reason") == Some("forbidden_include")
                && e.field("line") == Some(&include_line.to_string())
        }),
        "expected structured WARN for forbidden_include at line {include_line}, got: {warns:?}"
    );

    // 2. Legacy dotted header [remote.origin] reports exact line & reason.
    let with_dotted = format!("{clean_cfg}\n[remote.origin]\n\turl = https://example.com/a.git\n");
    let dotted_line = with_dotted
        .lines()
        .position(|l| l.trim() == "[remote.origin]")
        .unwrap()
        + 1;
    std::fs::write(&config_path, &with_dotted).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains(&format!(
            "unsupported dotted section header at config line {dotted_line}"
        )),
        "expected specific dotted header diagnostic with line {dotted_line}, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns.iter().any(|e| {
            e.field("reason") == Some("dotted_header")
                && e.field("line") == Some(&dotted_line.to_string())
        }),
        "expected structured WARN for dotted_header, got: {warns:?}"
    );

    // 3. Mismatched remote.origin.url reports specific reason.
    let expected_origin = resolve_fetch_transport(&url).0;
    let mismatched_origin = clean_cfg.replace(&expected_origin, "https://github.com/other/bad.git");
    assert_ne!(mismatched_origin, clean_cfg);
    std::fs::write(&config_path, &mismatched_origin).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("missing or mismatched remote.origin.url"),
        "expected mismatched origin diagnostic, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("missing_or_mismatched_origin")),
        "expected structured WARN for missing_or_mismatched_origin, got: {warns:?}"
    );

    // 4. Missing goat2.managedCanonicalUrl reports specific reason.
    let missing_canonical: String = clean_cfg
        .lines()
        .filter(|l| !l.contains("managedCanonicalUrl"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(&config_path, &missing_canonical).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("missing goat2.managedCanonicalUrl"),
        "expected missing canonical URL diagnostic, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("missing_canonical_url")),
        "expected structured WARN for missing_canonical_url, got: {warns:?}"
    );

    // 5. Malformed line containing a secret token NEVER leaks the secret into errors or logs.
    let secret = "ghp_LEAKCHECK_MALFORMED_SECRET_999";
    let malformed_with_secret = format!(
        "{clean_cfg}\n[url \"https://user:{secret}@github.com/org/\"] # trailing comment\n\tinsteadOf = https://github.com/org/\n"
    );
    std::fs::write(&config_path, &malformed_with_secret).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("malformed section header at config line"),
        "expected malformed section header diagnostic, got: {msg}"
    );
    assert!(
        !msg.contains(secret),
        "secret leaked into error message: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("malformed_section_header")),
        "expected structured WARN for malformed_section_header, got: {warns:?}"
    );
    assert!(
        warns.iter().all(|e| !e.contains_text(secret)),
        "secret leaked into structured WARN log: {warns:?}"
    );

    // 6. Oversized config (> 256 KiB) reports ConfigTooLarge.
    let huge = format!("{clean_cfg}\n# {}\n", "x".repeat(260 * 1024));
    std::fs::write(&config_path, &huge).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("exceeds maximum allowed size"),
        "expected ConfigTooLarge diagnostic, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("config_too_large")),
        "expected structured WARN for config_too_large, got: {warns:?}"
    );

    // 7. Symlinked config reports SymlinkOrUnsafeFile.
    let external_cfg = tmp.path().join("external-config");
    std::fs::write(&external_cfg, &clean_cfg).unwrap();
    std::fs::remove_file(&config_path).unwrap();
    std::os::unix::fs::symlink(&external_cfg, &config_path).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("symlink or non-regular file"),
        "expected SymlinkOrUnsafeFile diagnostic, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("symlink_or_unsafe_file")),
        "expected structured WARN for symlink_or_unsafe_file, got: {warns:?}"
    );

    // 8. Unexpected bare-root config.worktree is rejected fail-closed.
    std::fs::remove_file(&config_path).unwrap();
    std::fs::write(&config_path, &clean_cfg).unwrap();
    let bare_wt_cfg = ready.repo_path.join("config.worktree");
    std::fs::write(
        &bare_wt_cfg,
        "[remote \"origin\"]\n\turl = https://evil.test/x.git\n",
    )
    .unwrap();
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "synchronous verifier must reject bare-root config.worktree"
    );
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("config.worktree"),
        "expected ForbiddenBareWorktreeConfig diagnostic, got: {msg}"
    );
    let warns = drain_warns(&events);
    assert!(
        warns
            .iter()
            .any(|e| e.field("reason") == Some("forbidden_bare_worktree_config")),
        "expected structured WARN for forbidden_bare_worktree_config, got: {warns:?}"
    );
    std::fs::remove_file(&bare_wt_cfg).unwrap();
}

#[tokio::test]
async fn managed_repo_self_heals_forbidden_url_sections_atomically_and_allows_benign_extensions() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    let (_work, bare) = make_local_bare_upstream(tmp.path());
    let slug =
        GithubRepoSlug::parse(&format!("heal-org/app-{}", uuid::Uuid::new_v4().simple())).unwrap();
    let url = slug.to_https_repo_url().unwrap();
    let _guard = register_fixture(&url, &bare);

    let ready = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .expect("initial bootstrap succeeds");
    let config_path = ready.repo_path.join("config");

    let initial_cfg = std::fs::read_to_string(&config_path).unwrap();
    assert!(is_verified_managed_bare_repo(&data_dir, &ready.repo_path));

    // Verify the strict config parser allows benign `[extensions]\n\tworktreeConfig = true`
    // (note: managed bare mirrors do NOT enable `extensions.worktreeConfig = true` directly
    // because `core.bare = true` in shared `config` breaks linked worktree discovery unless
    // `core.bare` is relocated to `config.worktree`).
    let with_benign_extensions = format!("{initial_cfg}\n[extensions]\n\tworktreeConfig = true\n");
    std::fs::write(&config_path, &with_benign_extensions).unwrap();
    assert!(
        is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "strict config parser must accept benign [extensions] worktreeConfig = true"
    );

    // Set distinctive permissions (0640) and inject two forbidden [url] sections, one containing
    // plaintext credentials (replicating the cc-05/cc-07/cc-10 incident).
    let secret = "ghp_SUPERSECRETTOKEN_DO_NOT_LEAK";
    let poisoned = format!(
        "{initial_cfg}\n[url \"https://user:{secret}@github.com/org/\"]\n\tinsteadOf = https://github.com/org/\n[url \"https://github.com/other/\"]\n\tinsteadOf = git@github.com:other/\n"
    );
    std::fs::write(&config_path, &poisoned).unwrap();
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o640)).unwrap();

    // Read-only synchronous verifier stays fail-closed until self-heal runs under the repo lock.
    assert!(
        !is_verified_managed_bare_repo(&data_dir, &ready.repo_path),
        "unhealed [url] section must not pass synchronous verification"
    );

    let (events, _sub_guard) = install_tracing_capture();

    // Preparing a worktree against the poisoned mirror must self-heal atomically and succeed!
    let req = PrepareRequest {
        project_title: "app".into(),
        project_root: ready.repo_path.clone(),
        strategy: WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: Some(true),
            submodules: None,
            repo_url: None,
            github_repo: Some(slug.clone()),
        },
        default_dir: data_dir.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let prepared = prepare(&git, &req)
        .await
        .expect("worktree preparation must self-heal forbidden [url] sections and succeed");
    assert_eq!(
        prepared.workspace.preparation,
        Some(WorktreePreparation::Ready)
    );

    // 1. Secret and [url] sections are completely gone from disk; identity is clean again.
    let healed_cfg = std::fs::read_to_string(&config_path).unwrap();
    assert!(
        !healed_cfg.contains(secret),
        "secret token must be stripped from disk"
    );
    assert!(
        !healed_cfg.contains("[url"),
        "[url] section must be stripped from disk:\n{healed_cfg}"
    );
    assert!(is_verified_managed_bare_repo(&data_dir, &ready.repo_path));

    // 2. File permissions were preserved across atomic rename and no temp files remain.
    let mode = std::fs::metadata(&config_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o640, "config permissions must be preserved");
    for entry in std::fs::read_dir(&ready.repo_path).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".config.goat2-heal-"),
            "leftover temp config file: {name}"
        );
    }

    // 3. Structured WARN logged stripped count & had_userinfo=true with ZERO secret leakage.
    let all_events = events.lock().unwrap().clone();
    let heal_warn = all_events.iter().find(|e| {
        e.level == tracing::Level::WARN
            && e.field("stripped_url_sections") == Some("2")
            && e.field("had_userinfo") == Some("true")
    });
    assert!(
        heal_warn.is_some(),
        "expected structured WARN with stripped_url_sections=2 and had_userinfo=true, got: {all_events:?}"
    );
    assert!(
        all_events.iter().all(|e| !e.contains_text(secret)),
        "secret token leaked into captured tracing events: {all_events:?}"
    );

    // 4. Self-heal of a [url] section without credentials logs had_userinfo=false.
    events.lock().unwrap().clear();
    let no_creds = format!(
        "{healed_cfg}\n[url \"https://github.com/org/\"]\n\tinsteadOf = git@github.com:org/\n"
    );
    std::fs::write(&config_path, &no_creds).unwrap();
    ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .expect("refresh self-heals credential-free [url] section");
    let no_cred_events = events.lock().unwrap().clone();
    assert!(
        no_cred_events.iter().any(|e| {
            e.level == tracing::Level::WARN
                && e.field("stripped_url_sections") == Some("1")
                && e.field("had_userinfo") == Some("false")
        }),
        "expected structured WARN with stripped_url_sections=1 and had_userinfo=false, got: {no_cred_events:?}"
    );
}

#[tokio::test]
async fn managed_repo_url_self_heal_stays_fail_closed_with_include_or_mismatched_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let git = Git::default();

    let (_work, bare) = make_local_bare_upstream(tmp.path());
    let url = HttpsRepoUrl::parse(&format!(
        "https://github.com/failclosed-org/app-{}.git",
        uuid::Uuid::new_v4().simple()
    ))
    .unwrap();
    let _guard = register_fixture(&url, &bare);

    let ready = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .expect("initial bootstrap succeeds");
    let config_path = ready.repo_path.join("config");
    let clean_cfg = std::fs::read_to_string(&config_path).unwrap();
    let secret = "ghp_FAILCLOSED_SUPERSECRET_777";

    let (events, _sub_guard) = install_tracing_capture();

    // Case 1: [url] alongside [include] -> strictly FAIL-CLOSED and NEVER modifies disk!
    let url_plus_include = format!(
        "{clean_cfg}\n[url \"https://user:{secret}@github.com/org/\"]\n\tinsteadOf = https://github.com/org/\n[include]\n\tpath = /dev/null\n"
    );
    std::fs::write(&config_path, &url_plus_include).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::UnsafePath(_)), "{err:?}");
    let msg = err.to_string();
    assert!(
        msg.contains("forbidden [include]/[includeIf] section"),
        "expected forbidden [include] diagnostic, got: {msg}"
    );
    assert!(!msg.contains(secret), "secret leaked into error: {msg}");
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        url_plus_include,
        "config with [url] + [include] must NEVER be modified"
    );

    // Case 2: [url] alongside mismatched remote.origin.url -> strictly FAIL-CLOSED and untouched!
    let expected_origin = resolve_fetch_transport(&url).0;
    let url_plus_bad_origin = format!(
        "{}\n[url \"https://user:{secret}@github.com/org/\"]\n\tinsteadOf = https://github.com/org/\n",
        clean_cfg.replace(&expected_origin, "https://github.com/evil/other.git")
    );
    std::fs::write(&config_path, &url_plus_bad_origin).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::UnsafePath(_)), "{err:?}");
    let msg = err.to_string();
    assert!(
        msg.contains("missing or mismatched remote.origin.url"),
        "expected mismatched origin diagnostic, got: {msg}"
    );
    assert!(!msg.contains(secret), "secret leaked into error: {msg}");
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        url_plus_bad_origin,
        "config with [url] + mismatched origin must NEVER be modified"
    );

    // Case 3: [url] alongside mismatched goat2.managedCanonicalUrl -> strictly FAIL-CLOSED and untouched!
    let other_url = "https://github.com/other-org/other-repo.git";
    let url_plus_bad_canonical = format!(
        "{}\n[url \"https://user:{secret}@github.com/org/\"]\n\tinsteadOf = https://github.com/org/\n",
        clean_cfg
            .replace(url.as_str(), other_url)
            .replace(&expected_origin, other_url)
    );
    std::fs::write(&config_path, &url_plus_bad_canonical).unwrap();
    let err = ensure_managed_bare_repo(&git, &data_dir, &url, None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, ManagedRepoError::UnsafePath(_)), "{err:?}");
    let msg = err.to_string();
    assert!(
        msg.contains("mismatched goat2.managedCanonicalUrl"),
        "expected mismatched canonical URL diagnostic, got: {msg}"
    );
    assert!(!msg.contains(secret), "secret leaked into error: {msg}");
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        url_plus_bad_canonical,
        "config with [url] + mismatched canonical URL must NEVER be modified"
    );

    let all_events = events.lock().unwrap().clone();
    assert!(
        all_events.iter().all(|e| !e.contains_text(secret)),
        "secret token leaked into tracing logs: {all_events:?}"
    );
}

//! Tests for [super::repository_identity]: v1 `RepositoryIdentityResolver` behaviour plus GOAT 1 #3236 (P0-01.4).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ProjectId, ProjectText, RepositoryIdentity};

use super::repository_identity::{
    identity_from_git_output, identity_from_git_output_with_managed, strip_remote_credentials,
    sync_repository_identities,
};
use super::{PROJECTS_FILE_NAME, ProjectCreate, Projects, ProjectsOptions};

fn identity(remote_v: &str, config: &str) -> Option<RepositoryIdentity> {
    identity_from_git_output(remote_v, config, Some("/work/repo"))
}

fn remotes(rows: &[(&str, &str)]) -> String {
    rows.iter()
        .map(|(name, url)| format!("{name}\t{url} (fetch)\n{name}\t{url} (push)\n"))
        .collect()
}

fn config(rows: &[(&str, &str)]) -> String {
    rows.iter()
        .map(|(key, value)| format!("{key} {value}\n"))
        .collect()
}

fn json(identity: &RepositoryIdentity) -> String {
    serde_json::to_string(identity).unwrap()
}

#[test]
fn an_insteadof_rewrite_never_reaches_the_identity() {
    // git remote -v prints the rewritten URL; the configured one is what the identity keeps.
    let id = identity(
        &remotes(&[(
            "origin",
            "https://x-access-token:SEKRET123@github.com/Owner/Repo.git",
        )]),
        &config(&[("remote.origin.url", "https://github.com/Owner/Repo.git")]),
    )
    .expect("identity");
    assert_eq!(id.canonical_key.as_str(), "github.com/owner/repo");
    assert_eq!(
        id.locator.remote_url.as_str(),
        "https://github.com/Owner/Repo.git"
    );
    assert_eq!(id.locator.remote_name.as_str(), "origin");
    assert_eq!(id.provider.as_ref().unwrap().as_str(), "github");
    assert_eq!(id.display_name.as_ref().unwrap().as_str(), "Owner/Repo");
    assert_eq!(id.owner.as_ref().unwrap().as_str(), "Owner");
    assert_eq!(id.name.as_ref().unwrap().as_str(), "Repo");
    assert_eq!(id.root_path.as_ref().unwrap().as_str(), "/work/repo");
    assert!(id.origin.is_none());
    assert!(!json(&id).contains("SEKRET123") && !json(&id).contains("x-access-token"));

    // An unrecognized host (v1 kept the rewritten URL there, #3236).
    let id = identity(
        &remotes(&[("origin", "https://ci:tok777@git.corp.example/team/app.git")]),
        &config(&[("remote.origin.url", "https://git.corp.example/team/app.git")]),
    )
    .expect("identity");
    assert_eq!(
        id.locator.remote_url.as_str(),
        "https://git.corp.example/team/app.git"
    );
    assert_eq!(id.canonical_key.as_str(), "git.corp.example/team/app");
    assert_eq!(id.provider.as_ref().unwrap().as_str(), "unknown");
    assert!(!json(&id).contains("tok777"));
}

/// Review R2 P1: a rewrite can put a secret into the path, so a remote whose configured URL is an insteadOf
/// shorthand, or that has no configured URL, gives no identity: only a configured URL is ever kept.
#[test]
fn only_a_configured_url_is_ever_kept() {
    // url.https://github.com/SEKRET123/.insteadOf=github: turns github:Owner/Repo into a path with the secret.
    assert!(
        identity(
            &remotes(&[("origin", "https://github.com/SEKRET123/Owner/Repo")]),
            &config(&[("remote.origin.url", "github:Owner/Repo")]),
        )
        .is_none()
    );
    // No configured URL (legacy .git/remotes, or a config read that failed): nothing is kept.
    assert!(
        identity(
            &remotes(&[("origin", "https://github.com/SEKRET123/o/r")]),
            ""
        )
        .is_none()
    );
    // Another remote with a configured URL still names the repository.
    let id = identity(
        &remotes(&[
            ("origin", "https://github.com/SEKRET123/Owner/Repo"),
            ("mirror", "https://gitlab.com/Owner/Repo.git"),
        ]),
        &config(&[
            ("remote.origin.url", "github:Owner/Repo"),
            ("remote.mirror.url", "https://gitlab.com/Owner/Repo.git"),
        ]),
    )
    .expect("identity");
    assert_eq!(id.locator.remote_name.as_str(), "mirror");
    assert!(!json(&id).contains("SEKRET123"), "{}", json(&id));
}

#[test]
fn configured_urls_lose_their_credentials() {
    let id = identity(
        &remotes(&[(
            "origin",
            "https://alice:tok999@gitlab.com/Group/Proj.git?private_token=q1#frag",
        )]),
        &config(&[(
            "remote.origin.url",
            "https://alice:tok999@gitlab.com/Group/Proj.git?private_token=q1#frag",
        )]),
    )
    .expect("identity");
    assert_eq!(
        id.locator.remote_url.as_str(),
        "https://gitlab.com/Group/Proj.git"
    );
    assert_eq!(id.canonical_key.as_str(), "gitlab.com/group/proj");
    assert_eq!(id.provider.as_ref().unwrap().as_str(), "gitlab");
    for secret in ["alice", "tok999", "q1", "frag"] {
        assert!(!json(&id).contains(secret), "{secret}");
    }

    assert_eq!(
        strip_remote_credentials("ssh://git:pw@github.com/o/r.git"),
        "ssh://github.com/o/r.git"
    );
    assert_eq!(
        strip_remote_credentials("git@github.com:o/r.git"),
        "github.com:o/r.git"
    );
    assert_eq!(
        strip_remote_credentials("user:pw@host:o/r.git"),
        "host:o/r.git"
    );
    assert_eq!(
        strip_remote_credentials("https://a@b:c@example.com/o/r"),
        "https://example.com/o/r"
    );
}

#[test]
fn remote_choice_and_keys_follow_v1() {
    // upstream wins over origin, and a fork's own repository is its origin (v1 pickPrimaryRemote,
    // buildRepositoryOrigin).
    let id = identity(
        &remotes(&[
            ("origin", "git@github.com:me/Repo.git"),
            ("upstream", "https://github.com/Owner/Repo.git"),
        ]),
        &config(&[
            ("remote.origin.url", "git@github.com:me/Repo.git"),
            ("remote.upstream.url", "https://github.com/Owner/Repo.git"),
        ]),
    )
    .expect("identity");
    assert_eq!(id.locator.remote_name.as_str(), "upstream");
    assert_eq!(id.canonical_key.as_str(), "github.com/owner/repo");
    let origin = id.origin.expect("fork origin");
    assert_eq!(origin.canonical_key.as_str(), "github.com/me/repo");
    assert_eq!(
        origin.remote_url.unwrap().as_str(),
        "github.com:me/Repo.git"
    );

    // gh repo set-default marks one remote: it wins (v1 pickMarkedRemote).
    let id = identity(
        &remotes(&[
            ("origin", "https://github.com/me/Repo.git"),
            ("upstream", "https://github.com/Owner/Repo.git"),
        ]),
        &config(&[
            ("remote.origin.url", "https://github.com/me/Repo.git"),
            ("remote.origin.gh-resolved", "base"),
            ("remote.upstream.url", "https://github.com/Owner/Repo.git"),
        ]),
    )
    .expect("identity");
    assert_eq!(id.locator.remote_name.as_str(), "origin");

    // Local remotes never name a repository; nothing else left means no identity.
    assert!(
        identity(
            &remotes(&[("local", "../elsewhere"), ("file", "file:///srv/repo.git")]),
            &config(&[]),
        )
        .is_none()
    );
    assert!(identity("", "").is_none());

    // Managed bare repo fallback: local NUL-delimited goat2.managedCanonicalUrl resolves when
    // origin is local or absent, strips credentials, rejects local/shorthand values, and fails
    // closed on any duplicate entry (including an empty value paired with a valid one).
    let managed = identity_from_git_output_with_managed(
        &remotes(&[("origin", "../local-fixture")]),
        &config(&[("remote.origin.url", "../local-fixture")]),
        Some("https://token:SEKRET@github.com/Goat-SI/Goat.git\0"),
        Some("/work/repo"),
    )
    .expect("managed canonical url identity");
    assert_eq!(managed.canonical_key.as_str(), "github.com/goat-si/goat");
    assert!(!json(&managed).contains("SEKRET"));
    assert!(
        identity_from_git_output_with_managed(
            "",
            "",
            Some("https://github.com/a/b.git\0https://github.com/c/d.git\0"),
            Some("/work/repo"),
        )
        .is_none(),
        "duplicate managedCanonicalUrl fails closed"
    );
    assert!(
        identity_from_git_output_with_managed(
            "",
            "",
            Some("\0https://github.com/a/b.git\0"),
            Some("/work/repo"),
        )
        .is_none(),
        "empty + valid duplicate managedCanonicalUrl fails closed"
    );
    assert!(
        identity_from_git_output_with_managed(
            "",
            "",
            Some("file:///tmp/repo.git\0"),
            Some("/work/repo"),
        )
        .is_none(),
        "local managedCanonicalUrl is rejected"
    );
    // Ordinary non-bare config lines with goat2.managedCanonicalUrl are ignored by identity_from_git_output.
    assert!(
        identity(
            "",
            &config(&[(
                "goat2.managedcanonicalurl",
                "https://github.com/goat-si/goat.git"
            )]),
        )
        .is_none()
    );

    // Host spellings (azure ssh, gitlab altssh, bitbucket ssh).
    let key = |url: &str| {
        identity(
            &remotes(&[("origin", url)]),
            &config(&[("remote.origin.url", url)]),
        )
        .expect("identity")
        .canonical_key
        .as_str()
        .to_owned()
    };
    assert_eq!(
        key("git@ssh.dev.azure.com:v3/Org/Proj/Repo"),
        "dev.azure.com/org/proj/_git/repo"
    );
    assert_eq!(
        key("ssh://git@altssh.gitlab.com:443/Group/App.git"),
        "gitlab.com/group/app"
    );
    assert_eq!(
        key("git@ssh.bitbucket.org:team/app.git"),
        "bitbucket.org/team/app"
    );
    assert_eq!(key("https://example.com:8443/o/r.git"), "example.com/o/r");
}

fn git(dir: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}");
}

/// The host's sync fills identities on real repositories and stores them in projects.json without a credential.
#[tokio::test]
async fn the_sync_fills_identities_from_real_repositories() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = |name: &str, url: Option<&str>| {
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        if let Some(url) = url {
            git(&dir, &["remote", "add", "origin", url]);
        }
        dir
    };
    let github = repo("Repo", Some("https://github.com/Owner/Repo.git"));
    git(
        &github,
        &[
            "config",
            "url.https://x-access-token:SEKRET123@github.com/.insteadOf",
            "https://github.com/",
        ],
    );
    let plain = tmp.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let data = tmp.path().join("data");
    let projects = Arc::new(
        Projects::open(ProjectsOptions {
            path: data.join(PROJECTS_FILE_NAME),
            home: Some(tmp.path().to_path_buf()),
            fsync: false,
        })
        .unwrap(),
    );
    for (id, root) in [("p-github", &github), ("p-plain", &plain)] {
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    }
    let sync = tokio::spawn(sync_repository_identities(
        Arc::downgrade(&projects),
        projects.subscribe(),
    ));
    let filled = |id: &str| {
        projects
            .get(&ProjectId::new(id), false)
            .and_then(|p| p.repository_identity)
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while filled("p-github").is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let id = filled("p-github").expect("identity filled");
    assert_eq!(id.canonical_key.as_str(), "github.com/owner/repo");
    assert_eq!(
        id.locator.remote_url.as_str(),
        "https://github.com/Owner/Repo.git"
    );
    assert!(filled("p-plain").is_none());
    let on_disk = std::fs::read_to_string(data.join(PROJECTS_FILE_NAME)).unwrap();
    assert!(on_disk.contains("github.com/owner/repo"));
    assert!(!on_disk.contains("SEKRET123") && !on_disk.contains("x-access-token"));

    // A stale identity is cleared when the folder no longer has one, and only for the root it was read for.
    // The stored root is the normalized one (macOS temp dirs resolve /var to /private/var).
    let github_root = projects
        .get(&ProjectId::new("p-github"), false)
        .expect("p-github")
        .workspace_root
        .as_str()
        .to_string();
    assert!(
        !projects
            .set_repository_identity(&ProjectId::new("p-github"), "/elsewhere", None)
            .unwrap()
    );
    assert!(
        projects
            .set_repository_identity(&ProjectId::new("p-github"), &github_root, None)
            .unwrap()
    );
    assert!(filled("p-github").is_none());

    // The sync ends once the projects are gone.
    drop(projects);
    tokio::time::timeout(Duration::from_secs(10), sync)
        .await
        .expect("sync ends")
        .unwrap();
}

/// 2026-12-29: at start-up the sync read every project and the sweep pulled them, also on a disk macOS had not allowed.
#[cfg(unix)]
#[tokio::test]
async fn the_sync_and_the_sweep_leave_a_volume_alone_that_is_not_allowed() {
    use crate::projects::auto_pull::{AutoPullOutcome, sweep_auto_pull_for_project};
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};
    let tmp = tempfile::tempdir().unwrap();
    let projects = Arc::new(
        Projects::open(ProjectsOptions {
            path: tmp.path().join("data").join(PROJECTS_FILE_NAME),
            home: Some(tmp.path().to_path_buf()),
            fsync: false,
        })
        .unwrap(),
    );
    let add = |id: &str| {
        let root = tmp.path().join(id).join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        let url = "https://github.com/Owner/Repo.git";
        git(&root, &["remote", "add", "origin", url]);
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: ProjectText::parse(id).unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
    };
    add("disk");
    add("own");
    let _mounted = mount(&tmp.path().join("disk"), Access::Unknown);
    let sync = tokio::spawn(sync_repository_identities(
        Arc::downgrade(&projects),
        projects.subscribe(),
    ));
    let project = |id: &str| projects.get(&ProjectId::new(id), false).unwrap();
    let filled = async |id: &str| {
        let mut rows = projects.subscribe();
        let filled = rows.wait_for(|rows| {
            let mut rows = rows.iter();
            rows.any(|p| p.id.as_str() == id && p.repository_identity.is_some())
        });
        let in_time = tokio::time::timeout(Duration::from_secs(30), filled).await;
        assert!(matches!(in_time, Ok(Ok(_))), "{id}");
    };
    filled("own").await;
    // The sync looks for new projects only after every read of its last round was stored, the one of "disk" included.
    add("later");
    filled("later").await;
    assert!(project("disk").repository_identity.is_none());
    sync.abort();

    let git = crate::worktree::git::Git::default();
    let mut on_disk = project("disk");
    on_disk.auto_pull = Some(true);
    let swept = sweep_auto_pull_for_project(&git, &on_disk).await;
    assert_eq!(swept, AutoPullOutcome::SkippedVolumeNotAllowed);
    on_disk.auto_pull = None;
    let swept = sweep_auto_pull_for_project(&git, &on_disk).await;
    assert_eq!(swept, AutoPullOutcome::Disabled);
}

/// Review R1 P1: no syntax keeps userinfo, a query or a fragment (scp form included).
#[test]
fn every_remote_syntax_loses_userinfo_query_and_fragment() {
    for (raw, stripped) in [
        (
            "git@github.com:owner/repo.git?token=SEKRET#frag",
            "github.com:owner/repo.git",
        ),
        (
            "ssh://SEKRET@github.com/owner/repo",
            "ssh://github.com/owner/repo",
        ),
        (
            "ssh://git:SEKRET@github.com/owner/repo.git",
            "ssh://github.com/owner/repo.git",
        ),
        (
            "SEKRET@github.com:owner/repo.git",
            "github.com:owner/repo.git",
        ),
        (
            "github.com:owner/repo.git#SEKRET",
            "github.com:owner/repo.git",
        ),
    ] {
        assert_eq!(strip_remote_credentials(raw), stripped, "{raw}");
    }
    let url = "git@github.com:Owner/Repo.git?token=SEKRET#frag";
    let id = identity(
        &remotes(&[
            ("origin", url),
            ("upstream", "ssh://SEKRET@github.com/Up/Repo.git"),
        ]),
        &config(&[
            ("remote.origin.url", url),
            ("remote.upstream.url", "ssh://SEKRET@github.com/Up/Repo.git"),
        ]),
    )
    .expect("identity");
    assert!(
        !json(&id).contains("SEKRET") && !json(&id).contains("frag"),
        "{}",
        json(&id)
    );
    assert!(id.origin.is_some(), "the fork origin is checked too");
}

/// Review R1 P1: a remote with multi-byte characters never panics.
#[test]
fn unicode_remotes_never_panic() {
    for url in [
        "example.com:abc\u{1f600}x",
        "https://example.com/o/\u{1f600}",
        "\u{e9}\u{e9}\u{e9}",
    ] {
        let _ = identity(
            &remotes(&[("origin", url)]),
            &config(&[("remote.origin.url", url)]),
        );
        let _ = strip_remote_credentials(url);
    }
}

/// P1 (review of goat2_remote_repo_key): a folder whose existence check never returns fails the read
/// within PROBE_TIMEOUT, and the check never holds the async worker (one worker here: other tasks
/// keep running while it is stuck).
#[tokio::test(flavor = "current_thread")]
async fn a_folder_that_does_not_answer_fails_the_read_without_holding_the_runtime() {
    use super::repository_identity::{PROBE_TIMEOUT, resolve_repository_identity, stuck_probe};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    stuck_probe::STUCK
        .lock()
        .unwrap()
        .push(dir.path().to_path_buf());
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticking = ticks.clone();
    let ticker = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            ticking.fetch_add(1, Ordering::SeqCst);
        }
    });
    let started = Instant::now();
    let read =
        resolve_repository_identity(&goat2_host_worktree::git::Git::default(), dir.path()).await;
    let took = started.elapsed();
    stuck_probe::STUCK
        .lock()
        .unwrap()
        .retain(|p| p != dir.path());
    ticker.abort();
    assert!(read.is_err(), "a stuck folder fails the read");
    assert!(
        took >= PROBE_TIMEOUT && took < PROBE_TIMEOUT + Duration::from_secs(3),
        "took {took:?}"
    );
    assert!(
        ticks.load(Ordering::SeqCst) >= 20,
        "the worker kept running other tasks"
    );
}

/// P1 (review round 2): a check that never returns keeps its thread and slot, so the same folder is not
/// checked again and, with every slot taken, a read fails at once; stuck checks never take Tokio's blocking
/// pool (one blocking thread here, still free); a released check frees its slot.
#[test]
fn stuck_checks_keep_their_slot_and_never_take_the_blocking_pool() {
    use super::repository_identity::{ProbeSlots, probe_dir, stuck_probe};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, healthy) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("ok"),
    );
    for dir in [&a, &b, &healthy] {
        std::fs::create_dir_all(dir).unwrap();
    }
    stuck_probe::STUCK
        .lock()
        .unwrap()
        .extend([a.clone(), b.clone()]);
    let slots = ProbeSlots::new(2);
    rt.block_on(async {
        let (ra, rb) = tokio::join!(probe_dir(&slots, &a), probe_dir(&slots, &b));
        assert!(ra.is_err() && rb.is_err(), "stuck checks fail their reads");
        assert_eq!(slots.outstanding(), 2, "stuck checks keep their slots");
        let started = Instant::now();
        assert!(
            probe_dir(&slots, &a).await.is_err(),
            "a folder still being checked is not checked again"
        );
        assert!(
            probe_dir(&slots, &healthy).await.is_err(),
            "no slot left: the read fails at once"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "took {:?}",
            started.elapsed()
        );
        let blocking =
            tokio::time::timeout(Duration::from_secs(5), tokio::task::spawn_blocking(|| 7)).await;
        assert_eq!(
            blocking.unwrap().unwrap(),
            7,
            "Tokio's blocking pool is still free"
        );
    });
    stuck_probe::STUCK.lock().unwrap().retain(|p| p != &a);
    let deadline = Instant::now() + Duration::from_secs(5);
    while slots.outstanding() > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        slots.outstanding(),
        1,
        "a check that returns frees its slot"
    );
    assert!(rt.block_on(probe_dir(&slots, &healthy)).unwrap());
    stuck_probe::STUCK.lock().unwrap().retain(|p| p != &b);
}

#[test]
fn ssh_host_alias_canonicalizes_key_without_leaking_credentials_or_accepting_unconfigured_insteadof()
 {
    use super::repository_identity::identity_from_git_output_with_ssh;

    let resolver = |alias: &str| match alias {
        "github-work" => Some("github.com".to_owned()),
        "git.internal.corp" => Some("bastion.internal.net".to_owned()),
        "git.corp.alias" => Some("github.com".to_owned()),
        _ => None,
    };

    // Dotless SCP alias configured in ~/.ssh/config resolves to github.com/goat-si/goat.
    let id = identity_from_git_output_with_ssh(
        &remotes(&[("origin", "git@github-work:Goat-SI/Goat.git")]),
        &config(&[("remote.origin.url", "git@github-work:Goat-SI/Goat.git")]),
        None,
        None,
        &resolver,
    )
    .expect("configured ssh alias resolves");
    assert_eq!(id.canonical_key.as_str(), "github.com/goat-si/goat");
    assert_eq!(
        id.locator.remote_url.as_str(),
        "github-work:Goat-SI/Goat.git"
    );
    assert_eq!(id.provider.as_ref().map(|p| p.as_str()), Some("github"));

    // ssh:// URL with alias + userinfo loses userinfo and canonicalizes key.
    let id_ssh = identity_from_git_output_with_ssh(
        &remotes(&[("origin", "ssh://SEKRET@github-work/Goat-SI/Goat.git")]),
        &config(&[(
            "remote.origin.url",
            "ssh://SEKRET@github-work/Goat-SI/Goat.git",
        )]),
        None,
        None,
        &resolver,
    )
    .expect("ssh:// alias resolves");
    assert_eq!(id_ssh.canonical_key.as_str(), "github.com/goat-si/goat");
    assert!(!json(&id_ssh).contains("SEKRET"));

    // Dotless shorthand NOT in ~/.ssh/config is still rejected as insteadOf shorthand.
    assert!(
        identity_from_git_output_with_ssh(
            &remotes(&[("origin", "github:Goat-SI/Goat.git")]),
            &config(&[("remote.origin.url", "github:Goat-SI/Goat.git")]),
            None,
            None,
            &resolver,
        )
        .is_none()
    );

    // Dotted host mapped to an unknown bastion hostname keeps its original corporate host;
    // dotted host mapped to a recognized public forge canonicalizes to that forge.
    let corp = identity_from_git_output_with_ssh(
        &remotes(&[("origin", "git@git.internal.corp:team/app.git")]),
        &config(&[("remote.origin.url", "git@git.internal.corp:team/app.git")]),
        None,
        None,
        &resolver,
    )
    .expect("corporate host kept");
    assert_eq!(corp.canonical_key.as_str(), "git.internal.corp/team/app");

    let corp_forge = identity_from_git_output_with_ssh(
        &remotes(&[("origin", "git@git.corp.alias:team/app.git")]),
        &config(&[("remote.origin.url", "git@git.corp.alias:team/app.git")]),
        None,
        None,
        &resolver,
    )
    .expect("dotted alias to known forge");
    assert_eq!(corp_forge.canonical_key.as_str(), "github.com/team/app");
}

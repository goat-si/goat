//! The repository key served on every card (ThreadCard::repository_key): GOAT 1's repository
//! grouping key of the folder the thread works in, so a client on another machine can put the thread
//! under its own project for that repository (v1 groups each machine's projects by repository
//! identity, packages/client-runtime/src/state/projectGrouping.ts:120-167 @ 916b5ccc1b2; a relayed
//! card's projectId names a project on this machine only).
//!
//! The key comes from the folder's configured git remote, without credentials
//! ([crate::projects::repository_identity::resolve_repository_identity], the read that fills a
//! project's identity). It lives in memory, one entry per folder, as the provider wait does: the
//! card carries it when it is served ([super::Inner::with_fence]) and is republished at the same
//! cardSeq when its folder's key becomes known or changes. A folder is read again after
//! POSITIVE_TTL (NEGATIVE_TTL without a key or after a failed read) once one of its cards changes.
//! The reader checks the folder on a detached thread of its own (bounded) and the whole read runs under
//! [READ_TIMEOUT], so a folder on a volume that does not answer never holds an async worker (P0
//! 2026-12-05: a peer panel request blocked on a macOS permission prompt).

use std::path::PathBuf;
use std::sync::Weak;

use tokio::sync::broadcast;
use tokio::time::Instant;

use super::{Host, Inner};
use crate::api::CardUpdate;
use crate::projects::repository_identity::{CONCURRENCY, NEGATIVE_TTL, POSITIVE_TTL};

pub use goat2_host_ports::core::repository_keys::{
    READ_TIMEOUT, RepositoryKeys, folder_of, read_key, read_key_in, take_due,
};

/// Republish every stored card of the folder at its cardSeq, so subscribers get its new key, and
/// note each re-send so a cards subscription resuming from an older cursor sends it again
/// ([Host::read_refreshed_since]).
fn republish(host: &Host, folder: &str) {
    let ids: Vec<_> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|card| card.machine.is_none() && folder_of(card) == Some(folder))
        .map(|card| card.id)
        .collect();
    for id in ids {
        host.note_read_refreshed(&id);
        host.publish_refreshed(&id);
    }
}

/// Keeps every card folder's key known while the host runs: seeded from the stored cards, then each
/// changed card whose folder is due. Ends when the host goes away.
pub(crate) async fn sync(inner: Weak<Inner>) {
    let (data_dir, mut rx, mut pending) = {
        let Some(inner) = inner.upgrade() else { return };
        // Subscribe before reading the store: no card falls between the two.
        let rx = inner.cards_tx.subscribe();
        let cards = inner.store.cards();
        let pending = take_due(inner.forge.repository_keys(), &cards);
        (inner.opts.data_dir.clone(), rx, pending)
    };
    loop {
        let mut reads = tokio::task::JoinSet::new();
        let mut queue = std::mem::take(&mut pending).into_iter();
        loop {
            while reads.len() < CONCURRENCY {
                let Some(folder) = queue.next() else { break };
                let dir = data_dir.clone();
                reads.spawn(async move {
                    let read = read_key_in(Some(&dir), PathBuf::from(&folder)).await;
                    (folder, read)
                });
            }
            let Some(joined) = reads.join_next().await else {
                break;
            };
            let Ok((folder, read)) = joined else { continue };
            let Some(strong) = inner.upgrade() else {
                return;
            };
            let keys = strong.forge.repository_keys();
            let (key, checkout, ttl) = match read {
                Ok((key, checkout)) => {
                    let ttl = if key.is_some() {
                        POSITIVE_TTL
                    } else {
                        NEGATIVE_TTL
                    };
                    (key, checkout, ttl)
                }
                // A failed read keeps the key served so far until the folder is due again.
                Err(()) => (
                    keys.key_of(&folder),
                    keys.checkout_of(&folder),
                    NEGATIVE_TTL,
                ),
            };
            if keys.record(&folder, key, checkout, Instant::now() + ttl) {
                let host = Host { inner: strong };
                let _ = tokio::task::spawn_blocking(move || republish(&host, &folder)).await;
            }
        }
        // Wait for a changed card whose folder is due (a lagged or reset feed reads the store again).
        while pending.is_empty() {
            let msg = rx.recv().await;
            let Some(strong) = inner.upgrade() else {
                return;
            };
            pending = match msg {
                Ok(CardUpdate::Changed(card)) => take_due(strong.forge.repository_keys(), [&*card]),
                Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    let cards = strong.store.cards();
                    take_due(strong.forge.repository_keys(), &cards)
                }
                Ok(_) => Vec::new(),
                Err(broadcast::error::RecvError::Closed) => return,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use goat2_contracts::{ThreadEnvMode, ThreadId, ThreadWorkspace};

    use crate::api::CardUpdate;

    fn git(cwd: &Path, args: &[&str]) {
        let status = goat2_host_testkit::git()
            .args(["-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A thread working in a repository whose configured remote carries a credential: the card is
    /// served and republished (same cardSeq, noted for resumed subscriptions) with GOAT 1's grouping
    /// key, never the URL or the credential, and nothing of it is stored. A folder without a remote
    /// gets no key.
    #[tokio::test]
    async fn cards_carry_their_folders_repository_key_in_memory_only() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("goat2");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://x-access-token:SEKRET123@github.com/Goat-SI/Goat.git",
            ],
        );
        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();

        let data = tmp.path().join("data");
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let thread = |id: &str, root: &Path, workspace: bool| {
            let mut created = crate::test_store::created();
            created.engine.cwd = root.display().to_string();
            if workspace {
                created.workspace = Some(ThreadWorkspace {
                    mode: ThreadEnvMode::Worktree,
                    root: root.display().to_string(),
                    worktree_path: Some(tmp.path().join("wt").display().to_string()),
                    branch: Some("goat2_lane".into()),
                    base_ref: Some("goat2".into()),
                    managed: true,
                    preparation: None,
                    note: None,
                    repository: None,
                    same_repository: None,
                });
            }
            crate::store::ThreadStore::create(&store, &ThreadId::new(id), created).unwrap();
        };
        thread("t-lane", &repo, true);
        thread("t-plain", &plain, false);
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), repo.display().to_string()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let mut updates = host.inner.cards_tx.subscribe();
        let head = host.inner.store.card_head();
        host.start(&[]).await.unwrap();

        let lane = ThreadId::new("t-lane");
        let served = |id: &ThreadId| {
            host.with_fence(host.inner.store.card(id).unwrap())
                .repository_key
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while served(&lane).is_none() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(served(&lane).as_deref(), Some("github.com/goat-si/goat"));
        assert_eq!(served(&ThreadId::new("t-plain")), None);
        let checkout = |id: &ThreadId| host.with_fence(host.inner.store.card(id).unwrap()).checkout;
        while checkout(&ThreadId::new("t-plain")).is_none() && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            checkout(&lane).unwrap().main_root.as_deref(),
            // The host publishes the plain form (std::fs::canonicalize gives \\?\ verbatim paths on Windows).
            goat2_host_worktree::verbatim::plain_path(&std::fs::canonicalize(&repo).unwrap())
                .to_str()
        );
        assert_eq!(checkout(&ThreadId::new("t-plain")).unwrap().main_root, None);

        // Republished at its cardSeq, and a cards subscription resuming from before it sends it again.
        let card_seq = host.inner.store.card(&lane).unwrap().card_seq;
        let refreshed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(CardUpdate::Refreshed(card)) = updates.recv().await
                    && card.id == lane
                {
                    return card;
                }
            }
        })
        .await
        .expect("the lane's card is republished");
        assert_eq!(refreshed.card_seq, card_seq);
        assert!(host.read_refreshed_since(head).contains(&lane));

        // Never the URL or its credential, and never stored.
        let wire =
            serde_json::to_string(&host.with_fence(host.inner.store.card(&lane).unwrap())).unwrap();
        assert!(!wire.contains("SEKRET123") && !wire.contains("x-access-token"));
        let card_file = std::fs::read_to_string(data.join("threads/t-lane/card.json")).unwrap();
        assert!(!card_file.contains("repositoryKey"));
        assert!(!card_file.contains("checkout"));
        host.shutdown().await;
        drop(host);
    }

    /// A bare-repo bootstrapped thread (`githubRepo: "goat-si/goat"`) receives its canonical
    /// `repository_key` immediately upon creation (even before the bare cache directory exists),
    /// keeps it across missing-dir sync ticks, and recovers it from disk after a cold host restart.
    #[tokio::test]
    async fn bare_repo_bootstrap_seeds_and_recovers_repository_key() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
            serde_json::json!({ "type": "worktree", "githubRepo": "goat-si/goat" }),
        )
        .unwrap();
        let https_url = strategy.repo_source_url().unwrap().unwrap();
        let bare_root =
            goat2_host_worktree::managed_repo::managed_repo_path(&data, &https_url).unwrap();
        let bare_root_str = bare_root.to_string_lossy().into_owned();

        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), data.display().to_string()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        let mut new_thread = crate::core::commands::NewThread {
            project_id: None,
            kind: goat2_contracts::ThreadKind::User,
            side_chat_of: None,
            title: "Bare bootstrap".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: crate::test_store::created().engine,
            bot_work_kind: None,
        };
        new_thread.engine.cwd = bare_root_str.clone();
        let created = crate::core::commands::create_thread_with_workspace(
            &host,
            Some(ThreadId::new("t-bare")),
            new_thread,
            Some((&bare_root, strategy)),
        )
        .unwrap();
        assert!(!bare_root.exists(), "bare cache does not exist yet");

        // Immediately available via `with_fence` before any git probe runs.
        let immediate = host.with_fence(created);
        assert_eq!(
            immediate.repository_key.as_deref(),
            Some("github.com/goat-si/goat")
        );
        assert_eq!(
            immediate
                .checkout
                .as_ref()
                .and_then(|c| c.main_root.as_deref()),
            Some(bare_root_str.as_str())
        );
        // A missing-directory probe must not wipe the pre-seeded key while cloning.
        let changed = host.inner.forge.repository_keys().record(
            &bare_root_str,
            None,
            None,
            tokio::time::Instant::now() + Duration::from_secs(60),
        );
        assert!(!changed);
        assert_eq!(
            host.with_fence(host.inner.store.card(&ThreadId::new("t-bare")).unwrap())
                .repository_key
                .as_deref(),
            Some("github.com/goat-si/goat")
        );
        host.shutdown().await;
        drop(host);

        // Materialize a verified managed bare repo on disk and open a fresh host (cold cache).
        std::fs::create_dir_all(&bare_root).unwrap();
        git(&bare_root, &["init", "-q", "--bare"]);
        git(&bare_root, &["remote", "add", "origin", https_url.as_str()]);
        git(
            &bare_root,
            &["config", "goat2.managedCanonicalUrl", https_url.as_str()],
        );
        assert!(
            goat2_host_worktree::managed_repo::is_verified_managed_bare_repo(&data, &bare_root)
        );
        let (store2, _) = crate::store::LaneAStore::open(&data).unwrap();
        let host2 = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), data.display().to_string()),
            Arc::new(store2),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host2.start(&[]).await.unwrap();
        let tid = ThreadId::new("t-bare");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let recovered = loop {
            let card = host2.with_fence(host2.inner.store.card(&tid).unwrap());
            if card.repository_key.is_some() || std::time::Instant::now() >= deadline {
                break card;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        assert_eq!(
            recovered.repository_key.as_deref(),
            Some("github.com/goat-si/goat")
        );
        assert_eq!(
            recovered
                .checkout
                .as_ref()
                .and_then(|c| c.main_root.as_deref()),
            goat2_host_worktree::verbatim::plain_path(&std::fs::canonicalize(&bare_root).unwrap())
                .to_str()
        );
        host2.shutdown().await;
    }
}

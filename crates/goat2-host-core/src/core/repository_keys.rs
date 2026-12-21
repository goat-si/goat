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
    FolderProbe, READ_TIMEOUT, RepositoryKeys, folder_of, read_key, read_key_in, take_due,
};

/// Persist a confirmed identity generation onto every local card in `folder` (without bumping
/// `updated_at` or `applied_seq`) and republish affected cards at their existing `cardSeq`.
/// Returns `true` when one or more cards failed to persist so the sync loop retries after backoff.
fn persist_and_republish(
    host: &Host,
    folder: &str,
    resolved: Option<&crate::projects::repository_identity::FolderIdentity>,
    cache_changed: bool,
) -> bool {
    let cards: Vec<_> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|card| card.machine.is_none() && folder_of(card) == Some(folder))
        .collect();
    let mut any_persist_failed = false;
    for card in cards {
        let mut card_changed = cache_changed;
        if let Some(identity) = resolved {
            match host.inner.store.update_repository_metadata(
                &card.id,
                identity.key.clone(),
                identity.root_commit_sha.clone(),
                Some(identity.checkout.clone()),
            ) {
                Ok(true) => card_changed = true,
                Ok(false) => {}
                Err(_) => any_persist_failed = true,
            }
        }
        if card_changed {
            host.note_read_refreshed(&card.id);
            host.publish_refreshed(&card.id);
        }
    }
    any_persist_failed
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
    let mut retry_folders: Vec<(
        Instant,
        String,
        crate::projects::repository_identity::FolderIdentity,
    )> = Vec::new();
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
            match read {
                Ok(probe) => {
                    let ttl = match &probe {
                        FolderProbe::Resolved(id)
                            if id.key.is_some() || id.root_commit_sha.is_some() =>
                        {
                            POSITIVE_TTL
                        }
                        _ => NEGATIVE_TTL,
                    };
                    let resolved = match &probe {
                        FolderProbe::Resolved(id) => Some(id.clone()),
                        FolderProbe::Missing => None,
                    };
                    let cache_changed = keys.record_probe(&folder, probe, Instant::now() + ttl);
                    if let Some(identity) = resolved {
                        // Replace any older pending persistence retry for this folder with the
                        // freshest confirmed generation.
                        retry_folders.retain(|(_, existing, _)| existing != &folder);
                        let host = Host {
                            inner: strong.clone(),
                        };
                        let folder_for_persist = folder.clone();
                        let identity_for_persist = identity.clone();
                        let failed = tokio::task::spawn_blocking(move || {
                            persist_and_republish(
                                &host,
                                &folder_for_persist,
                                Some(&identity_for_persist),
                                cache_changed,
                            )
                        })
                        .await
                        .unwrap_or(true);
                        if failed {
                            retry_folders.push((Instant::now() + NEGATIVE_TTL, folder, identity));
                        }
                    } else if cache_changed {
                        let host = Host { inner: strong };
                        let _ = tokio::task::spawn_blocking(move || {
                            persist_and_republish(&host, &folder, None, true)
                        })
                        .await;
                    }
                }
                // A failed read keeps the identity served so far until the folder is due again.
                Err(()) => keys.defer_after_error(&folder, Instant::now() + NEGATIVE_TTL),
            }
        }
        // Wait for a changed card whose folder is due, or wake on a scheduled persistence retry
        // (sleeps with zero polling when `retry_folders` is empty).
        while pending.is_empty() {
            let next_retry = retry_folders.iter().map(|(at, _, _)| *at).min();
            let recv = async { rx.recv().await };
            let woke_retry = if let Some(deadline) = next_retry {
                tokio::select! {
                    msg = recv => {
                        let Some(strong) = inner.upgrade() else { return };
                        pending = match msg {
                            Ok(CardUpdate::Changed(card)) => take_due(strong.forge.repository_keys(), [&*card]),
                            Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                                let cards = strong.store.cards();
                                take_due(strong.forge.repository_keys(), &cards)
                            }
                            Ok(_) => Vec::new(),
                            Err(broadcast::error::RecvError::Closed) => return,
                        };
                        false
                    }
                    () = tokio::time::sleep_until(deadline) => true,
                }
            } else {
                let msg = recv.await;
                let Some(strong) = inner.upgrade() else {
                    return;
                };
                pending = match msg {
                    Ok(CardUpdate::Changed(card)) => {
                        take_due(strong.forge.repository_keys(), [&*card])
                    }
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        let cards = strong.store.cards();
                        take_due(strong.forge.repository_keys(), &cards)
                    }
                    Ok(_) => Vec::new(),
                    Err(broadcast::error::RecvError::Closed) => return,
                };
                false
            };
            if woke_retry {
                let Some(strong) = inner.upgrade() else {
                    return;
                };
                let now = Instant::now();
                let mut due_retries = Vec::new();
                let mut still_waiting = Vec::new();
                for entry in std::mem::take(&mut retry_folders) {
                    if entry.0 <= now {
                        due_retries.push((entry.1, entry.2));
                    } else {
                        still_waiting.push(entry);
                    }
                }
                retry_folders = still_waiting;
                for (folder, identity) in due_retries {
                    let host = Host {
                        inner: strong.clone(),
                    };
                    let folder_for_persist = folder.clone();
                    let identity_for_persist = identity.clone();
                    let failed = tokio::task::spawn_blocking(move || {
                        persist_and_republish(
                            &host,
                            &folder_for_persist,
                            Some(&identity_for_persist),
                            false,
                        )
                    })
                    .await
                    .unwrap_or(true);
                    if failed {
                        retry_folders.push((Instant::now() + NEGATIVE_TTL, folder, identity));
                    }
                }
            }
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
    /// served, persisted (`repositoryKey`, `rootCommitSha`, `checkout` in `card.json` without
    /// mutating `updated_at` or `applied_seq`), and republished at the same `cardSeq`, never
    /// exposing the URL or credential. Deleting the worktree and restarting retains persisted
    /// identity; reusing the path as a plain non-Git directory clears stale identity atomically.
    #[tokio::test]
    async fn cards_persist_repository_identity_and_survive_worktree_deletion() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("goat2");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "hello").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        let expected_sha = String::from_utf8(
            goat2_host_testkit::git()
                .args(["rev-parse", "HEAD"])
                .current_dir(&repo)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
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
        let initial_updated_at = crate::store::ThreadStore::card(&store, &ThreadId::new("t-lane"))
            .unwrap()
            .updated_at;
        let initial_applied_seq = crate::store::ThreadStore::card(&store, &ThreadId::new("t-lane"))
            .unwrap()
            .applied_seq;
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
        let expected_root =
            goat2_host_worktree::verbatim::plain_path(&std::fs::canonicalize(&repo).unwrap())
                .to_str()
                .unwrap()
                .to_owned();
        assert_eq!(
            checkout(&lane).unwrap().main_root.as_deref(),
            Some(expected_root.as_str())
        );
        assert_eq!(checkout(&ThreadId::new("t-plain")).unwrap().main_root, None);

        // Wait until card.json carries the persisted repository identity (no updated_at/seq bump).
        let card_path = data.join("threads/t-lane/card.json");
        while !std::fs::read_to_string(&card_path)
            .unwrap_or_default()
            .contains("repositoryKey")
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let stored_lane = host.inner.store.card(&lane).unwrap();
        assert_eq!(stored_lane.updated_at, initial_updated_at);
        assert_eq!(stored_lane.applied_seq, initial_applied_seq);
        assert_eq!(
            stored_lane.repository_key.as_deref(),
            Some("github.com/goat-si/goat")
        );
        assert_eq!(
            stored_lane.root_commit_sha.as_deref(),
            Some(expected_sha.as_str())
        );

        // Republished at its cardSeq, and a cards subscription resuming from before it sends it again.
        let card_seq = stored_lane.card_seq;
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

        // Never the URL or its credential in wire or stored card.json.
        let wire =
            serde_json::to_string(&host.with_fence(host.inner.store.card(&lane).unwrap())).unwrap();
        assert!(!wire.contains("SEKRET123") && !wire.contains("x-access-token"));
        let card_file = std::fs::read_to_string(&card_path).unwrap();
        assert!(card_file.contains("github.com/goat-si/goat"));
        assert!(card_file.contains(&expected_sha));
        assert!(!card_file.contains("SEKRET123") && !card_file.contains("x-access-token"));
        host.shutdown().await;
        drop(host);

        // Delete the repository directory on disk and reopen a fresh host: persisted identity survives!
        std::fs::remove_dir_all(&repo).unwrap();
        let (store2, _) = crate::store::LaneAStore::open(&data).unwrap();
        let host2 = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), data.display().to_string()),
            Arc::new(store2),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host2.start(&[]).await.unwrap();
        // Give sync a moment to probe the missing directory; persisted identity must stay intact.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let after_delete = host2.with_fence(host2.inner.store.card(&lane).unwrap());
        assert_eq!(
            after_delete.repository_key.as_deref(),
            Some("github.com/goat-si/goat")
        );
        assert_eq!(
            after_delete.root_commit_sha.as_deref(),
            Some(expected_sha.as_str())
        );
        assert_eq!(
            after_delete
                .checkout
                .as_ref()
                .and_then(|c| c.main_root.as_deref()),
            Some(expected_root.as_str())
        );
        host2.shutdown().await;
        drop(host2);

        // Recreate the same path as an empty non-Git directory: fresh host clears stale identity atomically.
        std::fs::create_dir_all(&repo).unwrap();
        let (store3, _) = crate::store::LaneAStore::open(&data).unwrap();
        let host3 = crate::core::Host::open(
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), data.display().to_string()),
            Arc::new(store3),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host3.start(&[]).await.unwrap();
        let clear_deadline = std::time::Instant::now() + Duration::from_secs(10);
        while host3
            .with_fence(host3.inner.store.card(&lane).unwrap())
            .repository_key
            .is_some()
            && std::time::Instant::now() < clear_deadline
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let after_reuse = host3.with_fence(host3.inner.store.card(&lane).unwrap());
        assert_eq!(after_reuse.repository_key, None);
        assert_eq!(after_reuse.root_commit_sha, None);
        assert_eq!(after_reuse.checkout.unwrap().main_root, None);
        host3.shutdown().await;
    }

    #[tokio::test]
    async fn bare_bootstrap_seeds_and_persists_repository_identity_immediately() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let strategy: goat2_contracts::WorkspaceStrategy =
            serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "goat2",
                "branch": "feat/bare-seed",
                "startFromOrigin": true,
                "githubRepo": "goat-si/goat"
            }))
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
        let changed = host.inner.forge.repository_keys().record_probe(
            &bare_root_str,
            super::FolderProbe::Missing,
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
    }
}

use std::sync::atomic::AtomicUsize;

use goat2_contracts::MemorySemanticState;
use goat2_memory::MemoryError;
use goat2_memory::paths::INDEX_DIR;
use goat2_memory::semantic::{
    BekkoInferenceBackend, DeterministicHashEmbedder, Embedder as _, VECTOR_INDEX_META_FILE,
};

use super::super::tests::build_mock_bekko_fixture;
use super::*;
use crate::memory::model_manager::{BEKKO_DEFAULT_REVISION, ReqwestBekkoByteSource};
use crate::memory::watcher::ExternalMemoryChange;

type Hook = Box<dyn FnOnce() + Send>;

/// Records the texts it embeds and can run one closure in the middle of an embedding.
#[derive(Default)]
struct RecordingBackend {
    loaded: AtomicBool,
    loads: AtomicUsize,
    texts: Mutex<Vec<String>>,
    during_embed: Mutex<Option<Hook>>,
}

impl RecordingBackend {
    fn take_texts(&self) -> Vec<String> {
        std::mem::take(&mut self.texts.lock().unwrap())
    }
}

impl BekkoInferenceBackend for RecordingBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.loaded.store(true, Ordering::SeqCst);
        Ok(1)
    }
    fn unload(&self) {
        self.loaded.store(false, Ordering::SeqCst);
    }
    fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        self.texts.lock().unwrap().extend_from_slice(texts);
        let hook = self.during_embed.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        DeterministicHashEmbedder::default().embed(texts)
    }
}

const FILES: u32 = 5;
/// The title and the two sections.
const CHUNKS_PER_FILE: u32 = 3;

fn page(name: &str, note: &str) -> EditRequest {
    EditRequest {
        path: format!("projects/{name}.md"),
        content: format!("# {name}\n\n## Current\n- {note}\n\n## Plans\n- Next for {name}.\n"),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: true,
        actor: "ui".to_owned(),
        source: None,
    }
}

fn open_vault(dir: &Path, backend: &Arc<RecordingBackend>) -> Arc<MemoryService> {
    let (manifest, _) = build_mock_bekko_fixture();
    let mm = BekkoModelManager::with_manifest_and_source(
        dir.to_path_buf(),
        true,
        manifest,
        Arc::new(ReqwestBekkoByteSource::with_client(reqwest::Client::new())),
        Duration::from_secs(600),
    );
    mm.set_inference_backend(Arc::clone(backend) as Arc<dyn BekkoInferenceBackend>);
    MemoryService::open_with_model_manager(dir.to_path_buf(), "home-mac", true, false, mm).unwrap()
}

/// A vault of [`FILES`] project files ([`page`]), fully indexed.
async fn indexed_vault(dir: &Path) -> (Arc<MemoryService>, Arc<RecordingBackend>, u32) {
    let (manifest, files) = build_mock_bekko_fixture();
    let model_dir = dir
        .join("models/bekko-embedding-v1-a8m")
        .join(BEKKO_DEFAULT_REVISION);
    fs::create_dir_all(&model_dir).unwrap();
    for artifact in &manifest.artifacts {
        fs::write(model_dir.join(&artifact.filename), &files[&artifact.url]).unwrap();
    }
    let backend = Arc::new(RecordingBackend::default());
    let svc = open_vault(dir, &backend);
    for i in 0..FILES {
        svc.write_file(page(&format!("p{i}"), &format!("Fact {i}.")))
            .await
            .unwrap();
    }
    sync(&svc).await;
    let build = last_build(&svc);
    assert_eq!(build.reason, "missing_or_invalid_index");
    assert_eq!(build.reused_chunks, Some(0));
    let total = build.chunks;
    assert_eq!(total, FILES * CHUNKS_PER_FILE);
    assert_eq!(backend.take_texts().len(), total as usize);
    assert_eq!(svc.model_manager().status().stale_files, 0);
    (svc, backend, total)
}

async fn sync(svc: &Arc<MemoryService>) {
    svc.rebuild_fts_and_vectors(true).await.unwrap();
}

fn last_build(svc: &MemoryService) -> goat2_contracts::MemoryVectorBuildStatus {
    svc.model_manager().status().vector_build.unwrap()
}

fn indexed_paths(svc: &MemoryService) -> BTreeSet<String> {
    svc.with_store(|s| {
        let meta = s.vector_index().meta().expect("index");
        Ok(meta.entries.iter().map(|e| e.path.clone()).collect())
    })
    .unwrap()
}

#[tokio::test]
async fn editing_one_file_embeds_only_that_file_and_reports_it() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, total) = indexed_vault(dir.path()).await;
    svc.write_file(page("p2", "A different fact."))
        .await
        .unwrap();
    sync(&svc).await;

    let texts = backend.take_texts();
    assert_eq!(texts.len(), CHUNKS_PER_FILE as usize);
    assert!(texts.iter().all(|t| t.starts_with("projects/p2.md")));
    let build = last_build(&svc);
    assert_eq!(build.reason, "changed_files");
    assert_eq!(build.outcome, "committed");
    assert_eq!((build.items, build.chunks), (1, CHUNKS_PER_FILE));
    assert_eq!(build.reused_chunks, Some(total - CHUNKS_PER_FILE));
    let status = svc.model_manager().status();
    assert_eq!((status.indexed_chunks, status.stale_files), (total, 0));
}

#[tokio::test]
async fn an_external_edit_embeds_and_indexes_only_that_file() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    let fts = svc.memory_root().join(INDEX_DIR).join("fts.sqlite");
    // Only a rebuild deletes the database file and this mark with it.
    rusqlite::Connection::open(&fts)
        .unwrap()
        .execute(
            "INSERT INTO index_meta (key, value) VALUES ('kept', 'yes')",
            [],
        )
        .unwrap();
    let edited = page("p3", "Edited in another editor.");
    fs::write(svc.memory_root().join(&edited.path), &edited.content).unwrap();
    let mut triggers = svc.sync_triggers.subscribe();
    svc.handle_external_fs_changes(vec![ExternalMemoryChange::Modified {
        path: edited.path.clone(),
        sha256: String::new(),
        content: edited.content,
        record_history_snapshot: false,
    }]);
    // Sent when the rebuild that the change started has finished.
    tokio::time::timeout(Duration::from_secs(20), triggers.recv())
        .await
        .expect("rebuild finished")
        .unwrap();

    let texts = backend.take_texts();
    assert_eq!(texts.len(), CHUNKS_PER_FILE as usize);
    assert!(texts.iter().all(|t| t.starts_with("projects/p3.md")));
    assert_eq!(last_build(&svc).reason, "changed_files");
    let (kept, found): (i64, i64) = rusqlite::Connection::open(&fts)
        .unwrap()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM index_meta WHERE key = 'kept'),
                    (SELECT COUNT(*) FROM docs_fts WHERE docs_fts MATCH '\"another editor\"')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, 1, "an outside edit rebuilt the whole text index");
    assert_eq!(found, 1);
}

#[tokio::test]
async fn deleting_a_file_drops_its_vectors_without_starting_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, total) = indexed_vault(dir.path()).await;
    svc.model_manager().unload();
    svc.remove_file("projects/p1.md".to_owned(), None, "ui")
        .await
        .unwrap();
    sync(&svc).await;

    assert!(backend.take_texts().is_empty());
    assert_eq!(backend.loads.load(Ordering::SeqCst), 1);
    let build = last_build(&svc);
    assert_eq!((build.items, build.chunks), (0, 0));
    assert_eq!(build.reused_chunks, Some(total - CHUNKS_PER_FILE));
    assert!(!indexed_paths(&svc).contains("projects/p1.md"));
    let status = svc.model_manager().status();
    assert_eq!(status.state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(
        (status.indexed_chunks, status.stale_files),
        (total - CHUNKS_PER_FILE, 0)
    );

    // The next edit loads the model again by itself.
    svc.write_file(page("p0", "Edited while unloaded."))
        .await
        .unwrap();
    sync(&svc).await;
    assert_eq!(backend.take_texts().len(), CHUNKS_PER_FILE as usize);
    assert_eq!(backend.loads.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_rebuild_action_and_an_index_without_a_checksum_embed_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, total) = indexed_vault(dir.path()).await;
    // Stale files do not turn an explicit rebuild into an incremental one.
    svc.model_manager().mark_files_stale(1);
    svc.handle_semantic_action("rebuild").await.unwrap();
    assert_eq!(backend.take_texts().len(), total as usize);
    let build = last_build(&svc);
    assert_eq!(build.reason, "requested");
    assert_eq!((build.items, build.chunks), (FILES, total));
    assert_eq!(build.reused_chunks, Some(0));

    // An index written by an older version.
    let mm = Arc::clone(svc.model_manager());
    drop(svc);
    let meta_path = dir
        .path()
        .join("memory")
        .join(INDEX_DIR)
        .join(VECTOR_INDEX_META_FILE);
    let mut meta: serde_json::Value =
        serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
    meta.as_object_mut().unwrap().remove("vectorsSha256");
    fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
    let svc = MemoryService::open_with_model_manager(
        dir.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mm,
    )
    .unwrap();
    svc.write_file(page("p2", "First edit after the update."))
        .await
        .unwrap();
    sync(&svc).await;
    assert_eq!(backend.take_texts().len(), total as usize);
    assert_eq!(last_build(&svc).reason, "version_bump");
    svc.write_file(page("p2", "Second edit after the update."))
        .await
        .unwrap();
    sync(&svc).await;
    assert_eq!(backend.take_texts().len(), CHUNKS_PER_FILE as usize);
}

/// An edit and a permanent forget land while a full rebuild embeds. The next pass keeps the finished
/// vectors, embeds only the new text, and the forgotten file stays out of the index.
#[tokio::test]
async fn a_build_overtaken_by_an_edit_and_a_forget_embeds_only_the_difference() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, total) = indexed_vault(dir.path()).await;
    let store = Arc::clone(&svc.store);
    *backend.during_embed.lock().unwrap() = Some(Box::new(move || {
        let mut s = store.lock().unwrap();
        s.forget(ForgetRequest {
            path: Some("projects/p1.md".to_owned()),
            actor: "ui".to_owned(),
            ..ForgetRequest::default()
        })
        .unwrap();
        s.write_file(page("p4", "Written during the build."))
            .unwrap();
    }));
    svc.handle_semantic_action("rebuild").await.unwrap();

    let texts = backend.take_texts();
    assert_eq!(texts.len(), total as usize + 1);
    assert!(texts[total as usize].contains("Written during the build."));
    let build = last_build(&svc);
    assert_eq!(build.reason, "requested");
    assert_eq!(build.outcome, "committed");
    assert_eq!(build.chunks, total + 1);
    let expected: BTreeSet<String> = ["p0", "p2", "p3", "p4"]
        .iter()
        .map(|name| format!("projects/{name}.md"))
        .collect();
    assert_eq!(indexed_paths(&svc), expected);
}

/// The stale count does not survive a restart; the files do. An edit whose build never ran is found by
/// the next build, and a build with nothing to do leaves the model alone.
#[tokio::test]
async fn an_edit_from_before_a_restart_is_embedded_by_the_next_build() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    svc.write_file(page("p2", "Edited just before the restart."))
        .await
        .unwrap();
    drop(svc);

    let svc = open_vault(dir.path(), &backend);
    assert_eq!(svc.model_manager().status().stale_files, 0);
    sync(&svc).await;
    let texts = backend.take_texts();
    assert_eq!(texts.len(), CHUNKS_PER_FILE as usize);
    assert!(texts.iter().all(|t| t.starts_with("projects/p2.md")));

    let loads = backend.loads.load(Ordering::SeqCst);
    sync(&svc).await;
    assert!(backend.take_texts().is_empty());
    assert_eq!(backend.loads.load(Ordering::SeqCst), loads);
}

/// The saved index makes a restart free: an unchanged vault embeds nothing and does not load the model,
/// and one edit afterwards embeds that file only.
#[tokio::test]
async fn a_restart_reuses_the_saved_vectors() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, total) = indexed_vault(dir.path()).await;
    let paths = indexed_paths(&svc);
    drop(svc);
    let loads = backend.loads.load(Ordering::SeqCst);

    let svc = open_vault(dir.path(), &backend);
    assert_eq!(indexed_paths(&svc), paths, "loaded from disk");
    sync(&svc).await;
    assert_eq!(backend.take_texts(), Vec::<String>::new());
    assert_eq!(backend.loads.load(Ordering::SeqCst), loads);

    svc.write_file(page("p1", "Edited after the restart."))
        .await
        .unwrap();
    sync(&svc).await;
    let texts = backend.take_texts();
    assert_eq!(texts.len(), CHUNKS_PER_FILE as usize);
    assert!(texts.iter().all(|t| t.starts_with("projects/p1.md")));
    assert_eq!(
        last_build(&svc).reused_chunks,
        Some(total - CHUNKS_PER_FILE)
    );
}

/// Two callers that both find the model cold used to start one worker each.
#[tokio::test]
async fn a_warm_model_is_not_loaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    let status = svc.handle_semantic_action("prewarm").await.unwrap();
    assert_eq!(status.state, MemorySemanticState::ReadyWarm);
    assert_eq!(backend.loads.load(Ordering::SeqCst), 1);
}

/// While a build batch holds the embedder, a search gives up on it at half its budget, so the Exact and
/// FTS5 lanes still have time.
#[tokio::test]
async fn a_search_beside_a_build_keeps_half_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, _backend, _) = indexed_vault(dir.path()).await;
    let mm = Arc::clone(svc.model_manager());
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn({
        let mm = Arc::clone(&mm);
        move || {
            mm.with_ready_embedder(|_| {
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
            });
        }
    });
    held_rx.recv().unwrap();
    let budget = Duration::from_secs(4);
    let (vectors, spent) = precompute_query_vectors(&mm, &["fact".to_owned()], budget);
    drop(release_tx);
    holder.join().unwrap();
    assert!(vectors.is_none());
    assert!(spent >= budget / 2 && spent < budget, "{spent:?}");
}

#[tokio::test(start_paused = true)]
async fn a_refresh_that_finds_another_writer_runs_again_a_few_times() {
    use crate::memory::service::background::retry_while_index_locked;
    fn sqlite(code: i32) -> MemoryError {
        MemoryError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
    }
    use rusqlite::ffi::{SQLITE_BUSY, SQLITE_FULL};
    // (error, attempts that fail, attempts still wanted, attempts made)
    for (code, failures, wanted, made) in [
        (SQLITE_BUSY, 2, 99, 3),
        (SQLITE_BUSY, 99, 99, 4),
        (SQLITE_BUSY, 99, 2, 2),
        (SQLITE_FULL, 99, 99, 1),
    ] {
        let mut calls = 1;
        let done = retry_while_index_locked(Err(sqlite(code)), || {
            (calls < wanted).then(|| {
                calls += 1;
                std::future::ready(if calls > failures {
                    Ok(())
                } else {
                    Err(sqlite(code))
                })
            })
        })
        .await;
        assert_eq!(calls, made);
        assert_eq!(done.is_err(), failures == 99 && wanted == 99);
    }
}

/// Edits a file while another connection writes to the index, until the first refresh has given up. Then
/// that connection stops and the text index is free.
async fn edit_during_a_write(dir: &Path) -> (Arc<MemoryService>, impl Fn() -> bool) {
    let (svc, _, _) = indexed_vault(dir).await;
    let fts = svc.memory_root().join(INDEX_DIR).join("fts.sqlite");
    let other = rusqlite::Connection::open(&fts).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let edited = page("p3", "Edited in another editor.");
    fs::write(svc.memory_root().join(&edited.path), &edited.content).unwrap();
    let mut triggers = svc.sync_triggers.subscribe();
    svc.handle_external_fs_changes(vec![ExternalMemoryChange::Modified {
        path: edited.path,
        sha256: String::new(),
        content: edited.content,
        record_history_snapshot: false,
    }]);
    tokio::time::timeout(Duration::from_secs(30), triggers.recv())
        .await
        .expect("first attempt finished")
        .unwrap();
    other.execute_batch("ROLLBACK").unwrap();
    let found = move || {
        let count: i64 = other
            .query_row(
                "SELECT COUNT(*) FROM docs_fts WHERE docs_fts MATCH '\"another editor\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        count == 1
    };
    assert!(!found());
    (svc, found)
}

#[tokio::test]
async fn an_outside_edit_reaches_an_index_that_was_locked() {
    let dir = tempfile::tempdir().unwrap();
    let (_svc, found) = edit_during_a_write(dir.path()).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while !found() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the retry wrote the edit");
}

#[tokio::test]
async fn an_outside_edit_is_not_retried_after_a_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, found) = edit_during_a_write(dir.path()).await;
    svc.shutdown();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!found());
}

fn outside_edit(svc: &Arc<MemoryService>, note: &str) {
    let edited = page("p3", note);
    fs::write(svc.memory_root().join(&edited.path), &edited.content).unwrap();
    svc.handle_external_fs_changes(vec![ExternalMemoryChange::Modified {
        path: edited.path,
        sha256: String::new(),
        content: edited.content,
        record_history_snapshot: false,
    }]);
}

async fn until_embedded(backend: &RecordingBackend, text: &str) {
    tokio::time::timeout(Duration::from_secs(120), async {
        while !backend
            .texts
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains(text))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("not embedded: {text}"));
}

/// The live watcher calls back on its own thread, where no async runtime is entered.
#[tokio::test]
async fn an_outside_edit_the_watcher_finds_is_embedded_and_offered_to_the_peers() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    svc.start_watcher(MemoryWatcherConfig {
        debounce: Duration::from_millis(60),
        history_coalesce: Duration::from_secs(300),
    })
    .unwrap();
    let mut triggers = svc.sync_triggers.subscribe();
    let edited = page("p3", "Edited in another editor.");
    fs::write(svc.memory_root().join(&edited.path), &edited.content).unwrap();
    until_embedded(&backend, "Edited in another editor.").await;
    tokio::time::timeout(Duration::from_secs(60), triggers.recv())
        .await
        .expect("the peers hear of the edit")
        .unwrap();
    svc.shutdown();
}

/// Each of these used to queue its own refresh, which held a thread of the blocking pool until the build
/// before it was done.
#[tokio::test]
async fn outside_edits_during_a_long_build_share_the_next_refresh() {
    const EDITS: usize = 40;
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    *backend.during_embed.lock().unwrap() = Some(Box::new(move || {
        started_tx.send(()).unwrap();
        let _ = release_rx.recv();
    }));
    outside_edit(&svc, "Outside edit 0.");
    tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(20)))
        .await
        .unwrap()
        .expect("the first build embeds");
    for n in 1..=EDITS {
        outside_edit(&svc, &format!("Outside edit {n}."));
        tokio::task::yield_now().await;
    }
    drop(release_tx);
    until_embedded(&backend, &format!("Outside edit {EDITS}.")).await;
    let refreshes = svc.outside_refreshes.load(Ordering::SeqCst);
    assert!(
        refreshes <= 2,
        "{refreshes} refreshes for {} edits",
        EDITS + 1
    );
}

#[test]
fn the_rest_after_a_refresh_grows_with_its_cost_and_is_bounded() {
    use crate::memory::service::background::rest_after_refresh;
    for (took_ms, rest_ms) in [(0, 0), (200, 1_800), (3_000, 27_000), (60_000, 30_000)] {
        assert_eq!(
            rest_after_refresh(Duration::from_millis(took_ms)),
            Duration::from_millis(rest_ms)
        );
    }
}

/// The refresh task ends when it has caught up, and the next edit has to start it again.
#[tokio::test]
async fn each_outside_edit_after_the_last_refresh_ended_starts_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    for n in 0..8 {
        let note = format!("Separate edit {n}.");
        outside_edit(&svc, &note);
        until_embedded(&backend, &note).await;
        // Half of the edits arrive while the task still runs or rests.
        if n % 2 == 0 {
            while svc.outside_edit_worker.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }
}

#[tokio::test]
async fn an_outside_edit_while_memory_is_off_does_not_start_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    svc.model_manager().unload();
    svc.update_settings(false, false);
    svc.set_vector_sync_debounce_ms_for_test(0);
    svc.start_background();
    let loads = backend.loads.load(Ordering::SeqCst);
    let mut triggers = svc.sync_triggers.subscribe();
    outside_edit(&svc, "Edited while memory is off.");
    tokio::time::timeout(Duration::from_secs(60), triggers.recv())
        .await
        .expect("the text index is refreshed")
        .unwrap();
    assert_eq!(backend.loads.load(Ordering::SeqCst), loads);
    assert_eq!(backend.take_texts(), Vec::<String>::new());

    // Turning memory on again embeds it.
    svc.update_settings(true, false);
    until_embedded(&backend, "Edited while memory is off.").await;
}

/// An editor that saves a little slower than a refresh takes would otherwise start one for each save.
#[tokio::test]
async fn an_outside_edit_soon_after_a_refresh_waits_for_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (svc, backend, _) = indexed_vault(dir.path()).await;
    let took = Duration::from_millis(200);
    *backend.during_embed.lock().unwrap() = Some(Box::new(move || std::thread::sleep(took)));
    let mut triggers = svc.sync_triggers.subscribe();
    outside_edit(&svc, "The first save.");
    tokio::time::timeout(Duration::from_secs(60), triggers.recv())
        .await
        .expect("the first refresh ended")
        .unwrap();
    let ended = Instant::now();
    outside_edit(&svc, "The second save.");
    until_embedded(&backend, "The second save.").await;
    let rested = ended.elapsed();
    assert!(rested >= took * 8, "the next refresh came after {rested:?}");
}

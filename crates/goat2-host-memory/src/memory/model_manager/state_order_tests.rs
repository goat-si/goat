//! The semantic state follows the switch and the model, whichever of a load, an unload, a download and a
//! toggle ends last.

use std::sync::mpsc;
use std::thread;

use tempfile::{TempDir, tempdir};

use super::tests::support::{MockByteSource, build_test_manifest};
use super::*;

/// Upper bound for anything a test waits for.
const WAIT: Duration = Duration::from_secs(10);

/// A backend whose loads wait for a permit.
struct GatedBackend {
    loaded: AtomicBool,
    load_started: Mutex<mpsc::Sender<()>>,
    permits: Mutex<mpsc::Receiver<()>>,
}

impl BekkoInferenceBackend for GatedBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
        let _ = self.load_started.lock().unwrap().send(());
        self.permits
            .lock()
            .unwrap()
            .recv_timeout(WAIT)
            .map_err(|_| MemoryError::IndexUnavailable("no load permit".to_owned()))?;
        self.loaded.store(true, Ordering::SeqCst);
        Ok(BEKKO_ESTIMATED_RAM_BYTES)
    }
    fn unload(&self) {
        self.loaded.store(false, Ordering::SeqCst);
    }
    fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Ok(vec![
            vec![0.0; goat2_memory::semantic::BEKKO_EMBEDDING_DIM];
            texts.len()
        ])
    }
}

struct Fixture {
    mgr: Arc<BekkoModelManager>,
    backend: Arc<GatedBackend>,
    load_started: mpsc::Receiver<()>,
    permit: mpsc::Sender<()>,
    _dir: TempDir,
}

/// A manager with an installed model and a [GatedBackend].
fn fixture() -> Fixture {
    let dir = tempdir().unwrap();
    let (model, tokenizer, notice) = (b"onnx".as_slice(), b"tokenizer".as_slice(), b"MIT");
    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        build_test_manifest(model, tokenizer, notice),
        Arc::new(MockByteSource::new(Default::default())),
        Duration::from_secs(600),
    );
    std::fs::create_dir_all(mgr.model_dir()).unwrap();
    let bytes = [model, tokenizer, notice.as_slice()];
    for (artifact, bytes) in mgr.manifest().artifacts.iter().zip(bytes) {
        std::fs::write(mgr.model_dir().join(&artifact.filename), bytes).unwrap();
    }
    let (started_tx, load_started) = mpsc::channel();
    let (permit, permits) = mpsc::channel();
    let backend = Arc::new(GatedBackend {
        loaded: AtomicBool::new(false),
        load_started: Mutex::new(started_tx),
        permits: Mutex::new(permits),
    });
    mgr.set_inference_backend(Arc::clone(&backend) as Arc<dyn BekkoInferenceBackend>);
    Fixture {
        mgr,
        backend,
        load_started,
        permit,
        _dir: dir,
    }
}

impl Fixture {
    fn warm(&self) {
        self.permit.send(()).unwrap();
        assert_eq!(self.mgr.prewarm().state, MemorySemanticState::ReadyWarm);
        self.load_started.recv_timeout(WAIT).unwrap();
    }

    /// Starts a load on its own thread and returns once the backend is inside it.
    fn start_load(&self) -> thread::JoinHandle<MemorySemanticStatus> {
        let mgr = Arc::clone(&self.mgr);
        let load = thread::spawn(move || mgr.prewarm());
        self.load_started.recv_timeout(WAIT).expect("load started");
        load
    }

    fn assert_unloaded(&self, state: MemorySemanticState) {
        let status = self.mgr.status();
        assert_eq!((status.state, status.ram_bytes), (state, 0));
        assert!(!self.backend.is_loaded(), "the model stayed in memory");
        assert!(
            !self.mgr.loaded.load(Ordering::SeqCst),
            "the manager still counts the model as loaded"
        );
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed() < WAIT, "timed out waiting for {what}");
        thread::yield_now();
    }
}

#[test]
fn turning_search_off_during_a_load_ends_disabled_and_unloaded() {
    let f = fixture();
    let load = f.start_load();
    let mgr = Arc::clone(&f.mgr);
    let off = thread::spawn(move || mgr.set_enabled(false));
    wait_until("the switch", || !f.mgr.is_enabled());
    f.permit.send(()).unwrap();
    load.join().unwrap();
    off.join().unwrap();

    f.assert_unloaded(MemorySemanticState::Disabled);
    f.mgr.set_enabled(true);
    f.assert_unloaded(MemorySemanticState::ReadyUnloaded);
    assert!(!f.mgr.is_vector_ready());
}

#[test]
fn an_unload_during_a_load_leaves_nothing_counted_as_loaded() {
    let f = fixture();
    let load = f.start_load();
    let mgr = Arc::clone(&f.mgr);
    let unload = thread::spawn(move || mgr.unload());
    // The load keeps the embedder until its permit, so the unload is always the later one.
    f.permit.send(()).unwrap();
    let warm = load.join().unwrap();
    unload.join().unwrap();

    // The unload either ran before the load took the embedder back or after it. Status and model agree.
    let status = f.mgr.status();
    let loaded = f.backend.is_loaded();
    assert_eq!(f.mgr.loaded.load(Ordering::SeqCst), loaded);
    assert_eq!(status.state == MemorySemanticState::ReadyWarm, loaded);
    assert_eq!(status.ram_bytes > 0, loaded);
    assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
}

/// A quit that waited for a slow load could come to the limit after which the host is killed.
#[test]
fn a_host_that_ends_does_not_wait_for_a_load_and_starts_none() {
    let f = fixture();
    let load = f.start_load();
    f.mgr.shut_down();
    assert!(
        f.mgr.embedder.try_lock().is_err(),
        "the end waited for the load"
    );
    f.permit.send(()).unwrap();
    load.join().unwrap();
    f.assert_unloaded(MemorySemanticState::ReadyUnloaded);

    let f = fixture();
    f.warm();
    f.mgr.shut_down();
    f.assert_unloaded(MemorySemanticState::ReadyUnloaded);
    f.permit.send(()).unwrap();
    f.mgr.prewarm();
    // Both calls make a new embedder, the second one because the first was made while search was off.
    f.mgr.set_enabled(false);
    f.mgr
        .set_inference_backend(Arc::clone(&f.backend) as Arc<dyn BekkoInferenceBackend>);
    f.mgr.set_enabled(true);
    f.mgr.prewarm();
    f.mgr
        .set_inference_backend(Arc::clone(&f.backend) as Arc<dyn BekkoInferenceBackend>);
    f.mgr.prewarm();
    assert!(f.load_started.try_recv().is_err(), "a load after the end");
    f.assert_unloaded(MemorySemanticState::ReadyUnloaded);
}

#[test]
fn memory_pressure_during_a_load_unloads_the_model_after_it() {
    let f = fixture();
    let load = f.start_load();
    f.mgr.trigger_pressure_unload(Duration::from_secs(30));
    f.permit.send(()).unwrap();
    load.join().unwrap();

    wait_until("the pressure unload", || !f.backend.is_loaded());
    wait_until("the unloaded state", || {
        f.mgr.status().state == MemorySemanticState::ReadyUnloaded
    });
    f.assert_unloaded(MemorySemanticState::ReadyUnloaded);
}

#[test]
fn a_repeated_enable_keeps_a_warm_model_warm() {
    let f = fixture();
    f.warm();
    f.mgr.set_enabled(true);
    let status = f.mgr.status();
    assert_eq!(status.state, MemorySemanticState::ReadyWarm);
    assert_eq!(status.ram_bytes, BEKKO_ESTIMATED_RAM_BYTES);
    assert!(f.mgr.is_vector_ready());
}

#[test]
fn late_download_reports_do_not_replace_the_disabled_state() {
    let f = fixture();
    f.mgr.set_enabled(false);
    f.mgr.set_download_progress(1, 2);
    f.assert_unloaded(MemorySemanticState::Disabled);
    f.mgr.record_error_status(&BekkoDownloadError::Cancelled);
    f.assert_unloaded(MemorySemanticState::Disabled);
    f.mgr
        .record_semantic_failure(&MemoryError::IndexUnavailable("late".to_owned()));
    f.assert_unloaded(MemorySemanticState::Disabled);
    assert_eq!(f.mgr.status().error, None);
}

#[test]
fn a_warm_model_whose_files_are_gone_is_unloaded() {
    let f = fixture();
    f.warm();
    std::fs::remove_file(f.mgr.model_dir().join("tokenizer.json")).unwrap();
    f.mgr.prewarm();
    f.assert_unloaded(MemorySemanticState::FallbackFtsOnly);
}

#[test]
fn the_last_status_a_subscriber_sees_is_the_current_one() {
    let f = fixture();
    let rx = f.mgr.watch_status();
    thread::scope(|s| {
        for worker in 0..4 {
            let mgr = &f.mgr;
            s.spawn(move || {
                for i in 0..2_000 {
                    mgr.update_index_counts(i, worker);
                }
            });
        }
    });
    assert_eq!(*rx.borrow(), f.mgr.status());
}

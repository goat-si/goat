//! Helper backend tests. The worker processes are this test binary itself, started with
//! [`FAKE_WORKER_TEST`] as the only test and a mode file in [`FAKE_MODE_FILE_ENV`]: libtest's own stdout
//! lines are not protocol lines, which the client skips. Every test waits for the worker's hello (the
//! client does that before it arms any request deadline), so the deadlines under test start only after
//! the child proved it runs.

use std::io::{BufRead, BufReader, Read, Write as _};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::MemorySemanticState;
use goat2_memory::semantic::{BEKKO_EMBEDDING_DIM, DeterministicHashEmbedder, Embedder};

use super::super::embed_worker::{self, serve};
use super::super::model_manager::{
    BEKKO_DEFAULT_REVISION, BEKKO_LICENSE, BEKKO_MODEL_ID, BekkoArtifactSpec, BekkoModelManifest,
    ReqwestBekkoByteSource, sha256_hex,
};
use super::*;

const FAKE_MODE_FILE_ENV: &str = "GOAT2_TEST_FAKE_EMBED_MODE_FILE";
const FAKE_WORKER_TEST: &str = "memory::embed_helper::tests::fake_embed_worker_process";

/// The fake worker process. In the normal test run (no mode file) it does nothing.
#[test]
fn fake_embed_worker_process() {
    let Some(path) = std::env::var_os(FAKE_MODE_FILE_ENV) else {
        return;
    };
    let mode = std::fs::read_to_string(path).unwrap_or_default();
    std::process::exit(run_fake_worker(mode.trim()));
}

fn sleep_forever() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn run_fake_worker(mode: &str) -> i32 {
    let mut out = std::io::stdout();
    let hello = serde_json::to_string(&embed_worker::Hello::current()).expect("hello json");
    match mode {
        "silent" => sleep_forever(),
        "bad_protocol" => {
            let _ = writeln!(out, r#"{{"hello":"goat2-embed-worker","protocol":99}}"#);
            let _ = out.flush();
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            0
        }
        "stop_reading_after_load" => {
            let _ = writeln!(out, "{hello}");
            let _ = out.flush();
            let mut line = String::new();
            let _ = BufReader::new(std::io::stdin()).read_line(&mut line);
            let id = serde_json::from_str::<embed_worker::Request>(&line).map_or(0, |r| r.id());
            let _ = writeln!(out, r#"{{"id":{id},"ok":true,"ram_bytes":1}}"#);
            let _ = out.flush();
            sleep_forever()
        }
        "recycle_after_embed" => embed_worker::serve_with_limits(
            Arc::new(FakeBackend::new("ok")),
            BufReader::new(std::io::stdin()),
            std::io::stdout(),
            embed_worker::WorkerLimits {
                idle_exit: embed_worker::idle_exit_from_env(),
                idle_trim_after: Duration::from_secs(15),
                max_rss_bytes: 100,
                max_age: None,
            },
            true,
            || Some(200),
        ),
        "slow_then_recycle" => embed_worker::serve_with_limits(
            Arc::new(FakeBackend::new("slow_embed")),
            BufReader::new(std::io::stdin()),
            std::io::stdout(),
            embed_worker::WorkerLimits {
                idle_exit: embed_worker::idle_exit_from_env(),
                idle_trim_after: Duration::from_secs(15),
                max_rss_bytes: 100,
                max_age: None,
            },
            true,
            || Some(200),
        ),
        "check_malloc_arena_max" => {
            if std::env::var("MALLOC_ARENA_MAX").as_deref() != Ok("2") {
                return 77;
            }
            serve(
                Arc::new(FakeBackend::new("ok")),
                BufReader::new(std::io::stdin()),
                std::io::stdout(),
                embed_worker::idle_exit_from_env(),
                true,
            )
        }
        _ => serve(
            Arc::new(FakeBackend::new(mode)),
            BufReader::new(std::io::stdin()),
            std::io::stdout(),
            embed_worker::idle_exit_from_env(),
            true,
        ),
    }
}

struct FakeBackend {
    mode: String,
    loaded: AtomicBool,
}

impl FakeBackend {
    fn new(mode: &str) -> Self {
        Self {
            mode: mode.to_owned(),
            loaded: AtomicBool::new(false),
        }
    }

    /// The mode file is read again for each embedding, so a test can stall a warm worker.
    fn embed_mode(&self) -> String {
        std::env::var_os(FAKE_MODE_FILE_ENV)
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(|| self.mode.clone(), |m| m.trim().to_owned())
    }
}

impl BekkoInferenceBackend for FakeBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
        match self.mode.as_str() {
            "fail_load" => Err(unavailable("fake load failure")),
            "crash_on_load" => std::process::exit(101),
            _ => {
                self.loaded.store(true, Ordering::SeqCst);
                Ok(42)
            }
        }
    }
    fn unload(&self) {
        self.loaded.store(false, Ordering::SeqCst);
    }
    fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        match self.embed_mode().as_str() {
            "crash_on_embed" => std::process::exit(101),
            "hang_on_embed" => {
                // Proves to the test that this worker took the request before it stalls.
                if let Some(path) = std::env::var_os(FAKE_MODE_FILE_ENV) {
                    let _ = std::fs::write(PathBuf::from(path).with_extension("hanging"), b"1");
                }
                sleep_forever()
            }
            "slow_embed" | "slow_then_recycle" => {
                std::thread::sleep(Duration::from_millis(250));
                DeterministicHashEmbedder::default().embed(texts)
            }
            _ => DeterministicHashEmbedder::default().embed(texts),
        }
    }
}

struct Fake {
    _dir: tempfile::TempDir,
    mode_file: PathBuf,
}

impl Fake {
    fn new(mode: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let mode_file = dir.path().join("mode");
        std::fs::write(&mode_file, mode).expect("mode file");
        Self {
            _dir: dir,
            mode_file,
        }
    }

    fn set_mode(&self, mode: &str) {
        std::fs::write(&self.mode_file, mode).expect("mode file");
    }

    fn hanging(&self) -> bool {
        self.mode_file.with_extension("hanging").exists()
    }

    fn config(&self) -> HelperConfig {
        let program = std::env::current_exe().expect("test executable");
        let args = [
            FAKE_WORKER_TEST,
            "--exact",
            "--nocapture",
            "--test-threads=1",
            "-q",
        ];
        let mut config = HelperConfig::new(WorkerCommand {
            program,
            args: args.iter().map(OsString::from).collect(),
        });
        config.extra_env = vec![(FAKE_MODE_FILE_ENV.into(), self.mode_file.clone().into())];
        // Generous: these only bound a worker that is already proven ready, or its startup.
        config.startup_timeout = Duration::from_secs(30);
        config.load_timeout = Duration::from_secs(30);
        config.request_base_timeout = Duration::from_secs(30);
        config.retry_base = Duration::from_millis(400);
        config
    }

    fn backend(&self) -> Arc<HelperBekkoInferenceBackend> {
        Arc::new(HelperBekkoInferenceBackend::new(self.config()))
    }
}

fn texts(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn load(backend: &HelperBekkoInferenceBackend) -> Result<u64, MemoryError> {
    backend.load(Path::new("model.onnx"), Path::new("tokenizer.json"))
}

/// The process is gone and reaped (no zombie): signal 0 fails for it.
fn process_gone(pid: u32) -> bool {
    #[cfg(unix)]
    {
        !std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

fn wait_for(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn worker_serve_answers_hello_load_embed_and_errors_then_exits_at_end_of_input() {
    let input = [
        r#"{"op":"embed","id":1,"texts":["early"]}"#,
        r#"{"op":"load","id":2,"model":"m","tokenizer":"t"}"#,
        "not json",
        r#"{"op":"embed","id":3,"texts":["벡코 메모리","hello"]}"#,
    ]
    .join("\n");
    let mut output = Vec::new();
    let code = serve(
        Arc::new(FakeBackend::new("ok")),
        std::io::Cursor::new(input.into_bytes()),
        &mut output,
        Duration::from_secs(30),
        false,
    );
    assert_eq!(code, 0);
    let lines: Vec<&str> = std::str::from_utf8(&output)
        .expect("utf8")
        .lines()
        .collect();
    assert_eq!(lines.len(), 5, "{lines:?}");
    let hello: embed_worker::Hello = serde_json::from_str(lines[0]).expect("hello");
    assert_eq!(hello, embed_worker::Hello::current());
    let r: Vec<Response> = lines[1..]
        .iter()
        .map(|l| serde_json::from_str(l).expect("response"))
        .collect();
    assert!(!r[0].ok && r[0].id == 1, "embed before load is refused");
    assert!(r[1].ok && r[1].id == 2 && r[1].ram_bytes == Some(42));
    assert!(
        !r[2].ok && r[2].id == 0,
        "a bad line gets an error, the worker keeps going"
    );
    assert!(r[3].ok && r[3].id == 3);
    let expected = DeterministicHashEmbedder::default()
        .embed(&texts(&["벡코 메모리", "hello"]))
        .expect("embed");
    assert_eq!(r[3].vectors.as_ref(), Some(&expected));
}

/// A reader that blocks until its sender is dropped, as an idle stdin does.
struct IdleInput(std::sync::mpsc::Receiver<Vec<u8>>);

impl Read for IdleInput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.recv() {
            Ok(bytes) => {
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            }
            Err(_) => Ok(0),
        }
    }
}

#[test]
fn worker_serve_exits_by_itself_after_its_idle_limit() {
    let (keep_open, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let code = serve(
            Arc::new(FakeBackend::new("ok")),
            BufReader::new(IdleInput(rx)),
            std::io::sink(),
            Duration::from_millis(50),
            false,
        );
        let _ = done_tx.send(code);
    });
    let code = done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("worker exits on idle");
    assert_eq!(code, 0);
    drop(keep_open);
}

#[test]
fn helper_starts_only_on_load_reuses_one_worker_and_reaps_it_on_unload_and_drop() {
    let fake = Fake::new("ok");
    let backend = fake.backend();
    assert!(!backend.is_loaded());
    assert!(backend.embed_batch(&texts(&["x"])).is_err());
    assert_eq!(backend.spawn_count(), 0, "nothing starts before a load");

    assert_eq!(load(&backend).expect("load"), 42);
    let pid = backend.worker_pid().expect("worker runs");
    let inputs = texts(&["folder-first memory", "벡코 임베딩"]);
    let expected = DeterministicHashEmbedder::default()
        .embed(&inputs)
        .expect("embed");
    for _ in 0..5 {
        let vectors = backend.embed_batch(&inputs).expect("embed");
        assert_eq!(vectors, expected, "vectors cross the pipe unchanged");
        assert_eq!(vectors[0].len(), BEKKO_EMBEDDING_DIM);
    }
    assert!(backend.is_loaded());
    assert_eq!(
        backend.worker_pid(),
        Some(pid),
        "a burst reuses the warm worker"
    );
    assert_eq!(backend.spawn_count(), 1);

    backend.unload();
    assert!(!backend.is_loaded());
    assert_eq!(backend.worker_pid(), None);
    wait_for("unload to reap the worker", Duration::from_secs(20), || {
        process_gone(pid)
    });

    load(&backend).expect("reload");
    let second = backend.worker_pid().expect("new worker");
    assert_ne!(second, pid);
    assert_eq!(backend.spawn_count(), 2);
    drop(backend);
    assert!(
        process_gone(second),
        "dropping the backend reaps its worker"
    );
}

#[test]
fn a_worker_crash_during_an_embedding_fails_fast_reaps_it_and_allows_a_retry() {
    let fake = Fake::new("crash_on_embed");
    let backend = fake.backend();
    load(&backend).expect("load");
    let pid = backend.worker_pid().expect("worker");
    let started = Instant::now();
    assert!(backend.embed_batch(&texts(&["boom"])).is_err());
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(!backend.is_loaded());
    assert_eq!(backend.worker_pid(), None);
    assert!(process_gone(pid));
    assert!(backend.can_retry_load(), "a first failure retries at once");
    fake.set_mode("ok");
    load(&backend).expect("reload after a crash");
    assert!(backend.embed_batch(&texts(&["fine"])).is_ok());
    assert_eq!(backend.consecutive_failures(), 0);
}

#[test]
fn a_hung_worker_is_killed_at_the_request_deadline() {
    let fake = Fake::new("hang_on_embed");
    let mut config = fake.config();
    config.request_base_timeout = Duration::from_millis(300);
    config.per_text_timeout = Duration::ZERO;
    let backend = HelperBekkoInferenceBackend::new(config);
    load(&backend).expect("load");
    let pid = backend.worker_pid().expect("worker");
    let started = Instant::now();
    assert!(backend.embed_batch(&texts(&["stuck"])).is_err());
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(300), "{took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert!(process_gone(pid), "the hung worker is killed and reaped");
}

#[test]
fn a_worker_that_stops_reading_cannot_block_a_request_larger_than_the_pipe() {
    let fake = Fake::new("stop_reading_after_load");
    let mut config = fake.config();
    config.request_base_timeout = Duration::from_millis(500);
    config.per_text_timeout = Duration::ZERO;
    let backend = HelperBekkoInferenceBackend::new(config);
    load(&backend).expect("load");
    let pid = backend.worker_pid().expect("worker");
    let big = vec!["x".repeat(1024 * 1024); 4];
    let started = Instant::now();
    assert!(backend.embed_batch(&big).is_err());
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(process_gone(pid));
}

#[test]
fn a_search_deadline_gives_up_on_a_slow_worker_and_its_hard_deadline_kills_it() {
    let fake = Fake::new("ok");
    let mut config = fake.config();
    config.request_base_timeout = Duration::from_millis(1500);
    config.per_text_timeout = Duration::ZERO;
    let backend = HelperBekkoInferenceBackend::new(config);
    load(&backend).expect("load");
    let pid = backend.worker_pid().expect("worker");
    fake.set_mode("hang_on_embed");

    let started = Instant::now();
    let first = goat2_memory::semantic::with_embed_deadline(
        Instant::now() + Duration::from_millis(100),
        || backend.embed_batch(&texts(&["query"])),
    );
    assert!(first.is_err());
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(1000),
        "search budget, not the hard timeout: {took:?}"
    );
    wait_for(
        "the worker to take the request",
        Duration::from_secs(20),
        || fake.hanging(),
    );
    assert!(
        !process_gone(pid),
        "a slow worker is kept for the next search"
    );
    assert!(backend.is_loaded());

    let started = Instant::now();
    let second = goat2_memory::semantic::with_embed_deadline(
        Instant::now() + Duration::from_millis(100),
        || backend.embed_batch(&texts(&["query"])),
    );
    assert!(second.is_err());
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "a busy worker answers at once"
    );

    wait_for(
        "the hard deadline to end the worker",
        Duration::from_secs(20),
        || !backend.is_loaded(),
    );
    assert_eq!(backend.worker_pid(), None);
    assert!(process_gone(pid));
}

#[test]
fn a_missing_program_a_silent_worker_and_a_wrong_protocol_fail_cleanly() {
    let fake = Fake::new("ok");
    let mut config = fake.config();
    config.command.program = fake._dir.path().join("no-such-worker");
    let backend = HelperBekkoInferenceBackend::new(config);
    assert!(load(&backend).is_err());
    assert_eq!(backend.worker_pid(), None);

    for mode in ["bad_protocol", "silent", "crash_on_load", "fail_load"] {
        let fake = Fake::new(mode);
        let mut config = fake.config();
        if mode == "silent" {
            config.startup_timeout = Duration::from_millis(500);
        }
        let backend = HelperBekkoInferenceBackend::new(config);
        assert!(load(&backend).is_err(), "{mode}");
        assert_eq!(backend.worker_pid(), None, "{mode}");
        assert_eq!(backend.spawn_count(), 1, "{mode}");
        assert!(!backend.is_loaded(), "{mode}");
    }
}

#[test]
fn repeated_failures_back_off_without_spawning_then_recover() {
    let fake = Fake::new("fail_load");
    let backend = fake.backend();
    assert!(load(&backend).is_err());
    assert!(backend.can_retry_load(), "first failure: no cooldown");
    assert!(load(&backend).is_err());
    assert_eq!(backend.spawn_count(), 2);
    assert!(
        !backend.can_retry_load(),
        "second failure starts the cooldown"
    );
    let err = load(&backend).expect_err("cooling down");
    assert!(err.to_string().contains("cooling down"), "{err}");
    assert_eq!(backend.spawn_count(), 2, "no spawn while cooling down");
    wait_for("cooldown", Duration::from_secs(20), || {
        backend.can_retry_load()
    });
    fake.set_mode("ok");
    load(&backend).expect("load after cooldown");
    backend.embed_batch(&texts(&["ok"])).expect("embed");
    assert_eq!(backend.consecutive_failures(), 0);
    assert!(!backend.can_retry_load());
}

#[test]
fn helper_selection_follows_the_registered_command_and_the_off_switch() {
    assert!(helper_allowed(None));
    assert!(helper_allowed(Some("1")));
    for off in ["0", "false", "OFF", " no "] {
        assert!(!helper_allowed(Some(off)), "{off}");
    }
    // Bekko semantic recall is on by default.
    assert!(goat2_contracts::HostSettings::default().memory_semantic_enabled);
}

/// Writes fake model artifacts where the manager looks and returns their manifest.
fn install_fake_model(data_dir: &Path) -> BekkoModelManifest {
    let model = vec![0x5Au8; 4096];
    let tokenizer = br#"{"version":"1.0"}"#.to_vec();
    let dir = data_dir
        .join("models")
        .join("bekko-embedding-v1-a8m")
        .join(BEKKO_DEFAULT_REVISION);
    std::fs::create_dir_all(&dir).expect("model dir");
    std::fs::write(dir.join("model_quantized.onnx"), &model).expect("model");
    std::fs::write(dir.join("tokenizer.json"), &tokenizer).expect("tokenizer");
    let spec = |filename: &str, bytes: &[u8]| BekkoArtifactSpec {
        filename: filename.to_owned(),
        url: format!("https://example.test/bekko/{filename}"),
        sha256: sha256_hex(bytes),
        size_bytes: bytes.len() as u64,
    };
    BekkoModelManifest {
        model_id: BEKKO_MODEL_ID.to_owned(),
        revision: BEKKO_DEFAULT_REVISION.to_owned(),
        license: BEKKO_LICENSE.to_owned(),
        artifacts: vec![
            spec("model_quantized.onnx", &model),
            spec("tokenizer.json", &tokenizer),
        ],
    }
}

fn manager_with_helper(
    data_dir: &Path,
    backend: &Arc<HelperBekkoInferenceBackend>,
    idle: Duration,
) -> Arc<BekkoModelManager> {
    let manifest = install_fake_model(data_dir);
    let mm = BekkoModelManager::with_manifest_and_source(
        data_dir.to_path_buf(),
        true,
        manifest,
        Arc::new(ReqwestBekkoByteSource::with_client(reqwest::Client::new())),
        idle,
    );
    mm.set_inference_backend(Arc::clone(backend) as Arc<dyn BekkoInferenceBackend>);
    mm
}

#[test]
fn the_manager_marks_a_lost_worker_unloaded_and_rewarms_with_a_new_one() {
    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(backend.spawn_count(), 0, "installed but unused: no worker");

    assert_eq!(mm.prewarm().state, MemorySemanticState::ReadyWarm);
    let pid = backend.worker_pid().expect("worker");
    let ok = mm.with_ready_embedder(|e| e.map(|e| e.embed(&texts(&["hello"])).is_ok()));
    assert_eq!(ok, Some(true));

    backend.kill_worker_for_test();
    assert!(mm.with_ready_embedder(|e| e.is_none()), "search falls back");
    assert!(!mm.is_vector_ready());
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);
    assert!(process_gone(pid));

    assert_eq!(mm.prewarm().state, MemorySemanticState::ReadyWarm);
    assert_ne!(backend.worker_pid(), Some(pid));
    assert_eq!(backend.spawn_count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_idle_reaper_stops_the_worker_and_rearms_a_failed_helper() {
    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_millis(150));
    let reaper = mm.start_idle_reaper(Duration::from_millis(20));

    let mm2 = Arc::clone(&mm);
    let warm = tokio::task::spawn_blocking(move || mm2.prewarm())
        .await
        .expect("prewarm");
    assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
    let pid = backend.worker_pid().expect("worker");
    let b = Arc::clone(&backend);
    tokio::task::spawn_blocking(move || {
        wait_for("idle exit", Duration::from_secs(20), || {
            b.worker_pid().is_none()
        })
    })
    .await
    .expect("wait");
    // Idle unload returns the worker's memory to the OS.
    tokio::task::spawn_blocking(move || {
        wait_for(
            "idle unload to reap the worker",
            Duration::from_secs(20),
            || process_gone(pid),
        )
    })
    .await
    .expect("wait");
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);

    fake.set_mode("fail_load");
    let mm2 = Arc::clone(&mm);
    let failed = tokio::task::spawn_blocking(move || mm2.prewarm())
        .await
        .expect("prewarm");
    assert_eq!(failed.state, MemorySemanticState::Error);
    let mm2 = Arc::clone(&mm);
    tokio::task::spawn_blocking(move || {
        wait_for("re-arm", Duration::from_secs(20), || {
            mm2.status().state == MemorySemanticState::ReadyUnloaded
        })
    })
    .await
    .expect("wait");
    fake.set_mode("ok");
    let mm2 = Arc::clone(&mm);
    let warm = tokio::task::spawn_blocking(move || mm2.prewarm())
        .await
        .expect("prewarm");
    assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
    reaper.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_keeps_exact_and_fts_when_the_worker_dies_and_rewarms_in_the_background() {
    use goat2_memory::search::HybridSearchV2Request;

    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");
    svc.write_file(goat2_memory::EditRequest {
        path: "projects/bekko.md".to_owned(),
        content:
            "# Bekko\n\n## Current\n- Folder-first Markdown memory with local semantic vectors.\n"
                .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    assert_eq!(
        svc.handle_semantic_action("prewarm")
            .await
            .expect("prewarm")
            .state,
        MemorySemanticState::ReadyWarm
    );
    svc.handle_semantic_action("rebuild")
        .await
        .expect("rebuild");
    let request = || HybridSearchV2Request {
        query: "semantic vectors".to_owned(),
        time_budget_ms: Some(30_000),
        ..Default::default()
    };
    let warm = svc.search_hybrid(request()).await.expect("search");
    assert!(
        warm.used_semantic,
        "the warm worker serves the semantic lane"
    );
    assert!(!warm.hits.is_empty());

    let pid = backend.worker_pid().expect("worker");
    backend.kill_worker_for_test();
    let degraded = svc
        .search_hybrid(request())
        .await
        .expect("search never errors");
    assert!(!degraded.used_semantic);
    assert!(!degraded.hits.is_empty(), "Exact + FTS5 still answer");
    assert!(process_gone(pid));

    let (mm2, b) = (Arc::clone(&mm), Arc::clone(&backend));
    tokio::task::spawn_blocking(move || {
        wait_for("background rewarm", Duration::from_secs(20), || {
            mm2.is_vector_ready() && b.worker_pid().is_some_and(|p| p != pid)
        })
    })
    .await
    .expect("wait");
    let again = svc.search_hybrid(request()).await.expect("search");
    assert!(
        again.used_semantic,
        "semantic recall is back without a restart"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn searches_beside_a_stalled_rebuild_answer_from_fts_within_their_own_budgets() {
    use goat2_memory::search::HybridSearchV2Request;

    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let mut config = fake.config();
    config.request_base_timeout = Duration::from_secs(4);
    config.per_text_timeout = Duration::ZERO;
    let backend = Arc::new(HelperBekkoInferenceBackend::new(config));
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");
    svc.write_file(goat2_memory::EditRequest {
        path: "projects/bekko.md".to_owned(),
        content:
            "# Bekko\n\n## Current\n- Folder-first Markdown memory with local semantic vectors.\n"
                .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    assert_eq!(
        svc.handle_semantic_action("prewarm")
            .await
            .expect("prewarm")
            .state,
        MemorySemanticState::ReadyWarm
    );

    // The rebuild's worker stalls inside a batch while it holds the embedder.
    fake.set_mode("hang_on_embed");
    let rebuild_svc = Arc::clone(&svc);
    let rebuild = tokio::spawn(async move { rebuild_svc.handle_semantic_action("rebuild").await });
    let mode_file = fake.mode_file.clone();
    tokio::task::spawn_blocking(move || {
        wait_for(
            "the rebuild batch to stall",
            Duration::from_secs(20),
            || mode_file.with_extension("hanging").exists(),
        )
    })
    .await
    .expect("wait");

    // Six concurrent searches of 500 ms each: queued one behind the other's embedder wait they
    // would need 3 s; waiting side by side (the store lock never waits for the embedder) about 0.5 s.
    let started = Instant::now();
    let searches: Vec<_> = (0..6)
        .map(|_| {
            let svc = Arc::clone(&svc);
            tokio::spawn(async move {
                svc.search_hybrid(HybridSearchV2Request {
                    query: "semantic vectors".to_owned(),
                    time_budget_ms: Some(500),
                    ..Default::default()
                })
                .await
            })
        })
        .collect();
    for search in searches {
        let result = search
            .await
            .expect("search task")
            .expect("search never errors");
        assert!(!result.used_semantic);
        assert!(!result.hits.is_empty(), "Exact + FTS5 answer meanwhile");
    }
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(1500),
        "each search is bounded by its own budget: {took:?}"
    );

    // The stalled batch hits its hard deadline: the worker is killed and the rebuild ends.
    let _ = tokio::time::timeout(Duration::from_secs(30), rebuild)
        .await
        .expect("rebuild ends after the hard deadline");
    assert_eq!(backend.worker_pid(), None);
}

#[cfg(unix)]
#[test]
fn the_worker_runs_at_a_lower_priority_than_the_host() {
    let nice_of = |pid: u32| -> i32 {
        let out = std::process::Command::new("ps")
            .args(["-o", "nice=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .expect("nice value")
    };
    let fake = Fake::new("ok");
    let backend = fake.backend();
    load(&backend).expect("load");
    let worker = backend.worker_pid().expect("worker");
    assert_eq!(
        nice_of(worker),
        (nice_of(std::process::id()) + WORKER_NICE).min(19)
    );
}

/// A worker killed while idle (the OS short of memory, say) must not fail the next index build.
#[tokio::test]
async fn an_index_build_replaces_a_worker_that_died_while_idle() {
    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mm,
    )
    .expect("open service");
    svc.write_file(goat2_memory::EditRequest {
        path: "projects/killed.md".to_owned(),
        content: "# Killed\n\n## Current\n- The next build starts a new worker.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    svc.handle_semantic_action("rebuild")
        .await
        .expect("rebuild");
    backend.kill_worker_for_test();

    let status = svc
        .handle_semantic_action("rebuild")
        .await
        .expect("a dead worker is replaced");
    assert_eq!(status.state, MemorySemanticState::ReadyWarm);
    assert_eq!(status.vector_build.expect("build").outcome, "committed");
    assert_eq!(backend.spawn_count(), 2);
}

/// The reported idle problem: engine sessions that start one after another, without any embedding,
/// kept the worker running. It must exit, stay gone, and come back for the next search.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_starts_do_not_keep_an_idle_worker_and_a_search_brings_it_back() {
    use goat2_memory::search::HybridSearchV2Request;

    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(1));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");
    svc.write_file(goat2_memory::EditRequest {
        path: "projects/idle.md".to_owned(),
        content: "# Idle\n\n## Current\n- The worker leaves when nothing embeds.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    svc.handle_semantic_action("rebuild")
        .await
        .expect("rebuild");
    let first = backend.worker_pid().expect("worker");
    let reaper = mm.start_idle_reaper(Duration::from_millis(20));

    let (svc2, b) = (Arc::clone(&svc), Arc::clone(&backend));
    tokio::task::spawn_blocking(move || {
        wait_for(
            "idle exit while sessions start",
            Duration::from_secs(20),
            || {
                svc2.on_session_started();
                b.worker_pid().is_none()
                    && process_gone(first)
                    && svc2.model_manager().status().state == MemorySemanticState::ReadyUnloaded
            },
        );
    })
    .await
    .expect("wait");
    svc.on_session_started();
    assert_eq!(backend.spawn_count(), 1);
    assert_eq!(
        backend.consecutive_failures(),
        0,
        "a clean exit, not a crash"
    );
    let status = svc.semantic_status();
    assert_eq!(status.state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(status.ram_bytes, 0);
    assert_eq!(status.error, None);

    // Every search answers; once the worker is back the semantic lane takes part again.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let found = svc
            .search_hybrid(HybridSearchV2Request {
                query: "worker leaves".to_owned(),
                time_budget_ms: Some(30_000),
                ..Default::default()
            })
            .await
            .expect("search never errors");
        assert!(!found.hits.is_empty());
        if found.used_semantic {
            break;
        }
        let in_time = Instant::now() < deadline;
        assert!(in_time, "the worker did not come back");
        tokio::task::yield_now().await;
    }
    assert!(backend.spawn_count() >= 2);
    reaper.abort();
}

#[test]
fn worker_serve_with_limits_recycles_cleanly_on_rss_and_max_age_and_idle_trim() {
    // 1. RSS ceiling exceeded after Embed: sets `recycling: true`, flushes response, exits 0.
    let input = [
        r#"{"op":"load","id":1,"model":"m","tokenizer":"t"}"#,
        r#"{"op":"embed","id":2,"texts":["recycle-me"]}"#,
        r#"{"op":"embed","id":3,"texts":["never-read"]}"#,
    ]
    .join("\n");
    let mut output = Vec::new();
    let code = embed_worker::serve_with_limits(
        Arc::new(FakeBackend::new("ok")),
        std::io::Cursor::new(input.into_bytes()),
        &mut output,
        embed_worker::WorkerLimits {
            idle_exit: Duration::from_secs(30),
            idle_trim_after: Duration::from_secs(15),
            max_rss_bytes: 512,
            max_age: None,
        },
        false,
        || Some(1024),
    );
    assert_eq!(code, 0);
    let lines: Vec<&str> = std::str::from_utf8(&output).unwrap().lines().collect();
    // Hello + Load + first Embed (recycled before reading id=3).
    assert_eq!(lines.len(), 3, "{lines:?}");
    let load_resp: Response = serde_json::from_str(lines[1]).unwrap();
    assert!(load_resp.ok && !load_resp.recycling);
    let embed_resp: Response = serde_json::from_str(lines[2]).unwrap();
    assert!(embed_resp.ok && embed_resp.id == 2 && embed_resp.recycling);

    // 2. Max-age recycle while idle (even when idle_exit is much longer).
    let (keep_open, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let code = embed_worker::serve_with_limits(
            Arc::new(FakeBackend::new("ok")),
            BufReader::new(IdleInput(rx)),
            std::io::sink(),
            embed_worker::WorkerLimits {
                idle_exit: Duration::from_secs(60),
                idle_trim_after: Duration::from_millis(20),
                max_rss_bytes: 0,
                max_age: Some(Duration::from_millis(80)),
            },
            false,
            || Some(100),
        );
        let _ = done_tx.send(code);
    });
    assert_eq!(
        done_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker exits on max_age"),
        0
    );
    drop(keep_open);

    // 3. Idle trim firing after a real request does not extend the idle_exit deadline.
    let (keep_open2, rx2) = std::sync::mpsc::channel::<Vec<u8>>();
    let (done_tx2, done_rx2) = std::sync::mpsc::channel();
    keep_open2
        .send(br#"{"op":"load","id":1,"model":"m","tokenizer":"t"}"#.to_vec())
        .unwrap();
    keep_open2.send(b"\n".to_vec()).unwrap();
    let started = Instant::now();
    std::thread::spawn(move || {
        let code = embed_worker::serve_with_limits(
            Arc::new(FakeBackend::new("ok")),
            BufReader::new(IdleInput(rx2)),
            std::io::sink(),
            embed_worker::WorkerLimits {
                idle_exit: Duration::from_millis(80),
                idle_trim_after: Duration::from_millis(20),
                max_rss_bytes: 0,
                max_age: None,
            },
            false,
            || Some(100),
        );
        let _ = done_tx2.send(code);
    });
    assert_eq!(
        done_rx2
            .recv_timeout(Duration::from_secs(10))
            .expect("worker exits on idle_exit after idle_trim"),
        0
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    drop(keep_open2);

    // 4. Idle trim exits cleanly before idle_exit if footprint stays above max_rss_bytes.
    let (keep_open3, rx3) = std::sync::mpsc::channel::<Vec<u8>>();
    let (done_tx3, done_rx3) = std::sync::mpsc::channel();
    keep_open3
        .send(br#"{"op":"load","id":1,"model":"m","tokenizer":"t"}"#.to_vec())
        .unwrap();
    keep_open3.send(b"\n".to_vec()).unwrap();
    let started3 = Instant::now();
    std::thread::spawn(move || {
        let code = embed_worker::serve_with_limits(
            Arc::new(FakeBackend::new("ok")),
            BufReader::new(IdleInput(rx3)),
            std::io::sink(),
            embed_worker::WorkerLimits {
                idle_exit: Duration::from_secs(60),
                idle_trim_after: Duration::from_millis(25),
                max_rss_bytes: 512,
                max_age: None,
            },
            false,
            || Some(1024),
        );
        let _ = done_tx3.send(code);
    });
    assert_eq!(
        done_rx3
            .recv_timeout(Duration::from_secs(10))
            .expect("worker exits on idle_trim RSS ceiling"),
        0
    );
    assert!(started3.elapsed() < Duration::from_secs(5));
    drop(keep_open3);
}

#[test]
fn helper_handles_worker_rss_recycle_cleanly_without_recording_failure() {
    let fake = Fake::new("recycle_after_embed");
    let backend = fake.backend();
    load(&backend).expect("load");
    let first_pid = backend.worker_pid().expect("worker");

    let vectors = backend
        .embed_batch(&texts(&["hello"]))
        .expect("embed succeeds");
    assert_eq!(vectors.len(), 1);
    assert!(!backend.is_loaded(), "recycled worker unloads cleanly");
    assert_eq!(backend.worker_pid(), None);
    assert_eq!(
        backend.consecutive_failures(),
        0,
        "planned RSS recycle must not count as a failure"
    );
    wait_for("recycled worker exit", Duration::from_secs(20), || {
        process_gone(first_pid)
    });

    // Fresh worker starts cleanly with zero cooldown.
    load(&backend).expect("reload after recycle");
    let second_pid = backend.worker_pid().expect("second worker");
    assert_ne!(second_pid, first_pid);
    assert_eq!(backend.spawn_count(), 2);
}

#[test]
fn helper_handles_abandoned_request_then_recycle_and_eof_without_failure() {
    let fake = Fake::new("slow_then_recycle");
    let backend = fake.backend();
    load(&backend).expect("load");
    let pid = backend.worker_pid().expect("worker");

    // Soft deadline expires before the 250ms slow_embed completes, leaving id=2 abandoned.
    let err = goat2_memory::semantic::with_embed_deadline(
        Instant::now() + Duration::from_millis(40),
        || backend.embed_batch(&texts(&["slow"])),
    );
    assert!(err.is_err());
    assert_eq!(backend.consecutive_failures(), 0);

    // Wait until the worker finishes id=2 (with `recycling: true`), exits cleanly (code 0), and
    // `is_loaded()` drains events, settles id=2, reaps the worker, and transitions cleanly without
    // incrementing failure count.
    wait_for(
        "slow_then_recycle to settle and unload cleanly",
        Duration::from_secs(20),
        || !backend.is_loaded(),
    );
    assert_eq!(
        backend.consecutive_failures(),
        0,
        "settled abandoned request + clean recycle must not record a failure"
    );
    wait_for("slow_then_recycle reaped", Duration::from_secs(20), || {
        process_gone(pid)
    });
}

#[cfg(target_os = "linux")]
#[test]
fn linux_worker_sets_malloc_arena_max_to_2() {
    let fake = Fake::new("check_malloc_arena_max");
    let backend = fake.backend();
    load(&backend).expect("worker must see MALLOC_ARENA_MAX=2 on Linux");
    assert!(backend.embed_batch(&texts(&["arena-check"])).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mid_rebuild_worker_recycle_finishes_rebuild_without_wedging_fallback() {
    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("recycle_after_embed");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");

    // Write enough chunks (>4, since build embeds 4 chunks per batch) so multiple batches run
    // and the worker recycles mid-rebuild after batch 1.
    for i in 0..6 {
        svc.write_file(goat2_memory::EditRequest {
            path: format!("concepts/recycle-{i}.md"),
            content: format!("# Topic {i}\n\n## Current\n- Fact number {i} for recycle test.\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write");
    }

    let status = svc
        .handle_semantic_action("rebuild")
        .await
        .expect("rebuild must survive mid-build worker recycle");
    assert_ne!(
        status.state,
        MemorySemanticState::FallbackFtsOnly,
        "clean mid-rebuild recycle must never wedge into FallbackFtsOnly: {status:?}"
    );
    assert_eq!(
        status.vector_build.as_ref().map(|b| b.outcome.as_str()),
        Some("committed"),
        "{status:?}"
    );
    assert!(status.indexed_chunks >= 6);
    assert!(
        backend.spawn_count() >= 2,
        "expected transparent worker respawn across batches, got {}",
        backend.spawn_count()
    );
    assert_eq!(backend.consecutive_failures(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h23_watchdog_unloads_warm_worker_suppresses_prewarm_and_keeps_exact_fts_recall() {
    use goat2_host_kit::low_memory_watchdog::WatchdogConfig;
    use goat2_host_kit::pressure::{KernelPressure, Monitor, Sample, Settings, Snapshot};
    use goat2_memory::search::HybridSearchV2Request;
    use std::time::UNIX_EPOCH;

    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");

    let now = UNIX_EPOCH + Duration::from_secs(10_000);
    let monitor = Monitor::new_with_watchdog(Settings::default(), now, WatchdogConfig::default());
    let (pressure_tx, pressure_rx) = tokio::sync::watch::channel(Snapshot::quiet(now));
    svc.attach_pressure_monitor(&monitor, pressure_rx);

    svc.write_file(goat2_memory::EditRequest {
        path: "projects/pressure.md".to_owned(),
        content:
            "# Pressure\n\n## Current\n- Exact and FTS5 recall stay alive under memory pressure.\n"
                .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    assert_eq!(
        svc.handle_semantic_action("prewarm")
            .await
            .expect("prewarm")
            .state,
        MemorySemanticState::ReadyWarm
    );
    let first_pid = backend.worker_pid().expect("warm worker running");
    let spawns_before = backend.spawn_count();

    // Trigger H-23 low-memory watchdog + publish critical pressure snapshot.
    let crit_sample = Sample {
        macos: true,
        kernel_memory_pressure: Some(KernelPressure::Critical),
        ..Sample::default()
    };
    let snap = monitor.feed_resources(&crit_sample, Duration::from_secs(30), now);
    pressure_tx.send_replace(snap);

    let b = Arc::clone(&backend);
    tokio::task::spawn_blocking(move || {
        wait_for(
            "watchdog unload to reap worker",
            Duration::from_secs(20),
            || b.worker_pid().is_none() && process_gone(first_pid),
        )
    })
    .await
    .expect("wait");
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);
    assert!(svc.is_memory_pressure_active());

    // Turn recall with `allow_embed_prewarm = false` and `search_hybrid` must still return Exact+FTS5
    // hits WITHOUT respawning the embed-worker while memory pressure holds.
    let found = svc
        .search_hybrid(HybridSearchV2Request {
            query: "Exact and FTS5 recall".to_owned(),
            time_budget_ms: Some(10_000),
            ..Default::default()
        })
        .await
        .expect("search works under pressure");
    assert!(!found.used_semantic);
    assert!(!found.hits.is_empty());
    svc.trigger_turn_prewarm();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        backend.spawn_count(),
        spawns_before,
        "embed-worker must not respawn during memory pressure"
    );

    // Vector rebuild under pressure skips cleanly and does NOT wedge into FallbackFtsOnly.
    let after_rebuild = svc
        .handle_semantic_action("rebuild")
        .await
        .expect("rebuild skips cleanly under pressure");
    assert_eq!(after_rebuild.state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(backend.spawn_count(), spawns_before);
}

#[test]
fn helper_idle_unload_env_parses_positive_override_and_defaults_to_60s() {
    assert_eq!(HELPER_IDLE_UNLOAD, Duration::from_secs(60));
    assert_eq!(helper_idle_unload_from_env(None), Duration::from_secs(60));
    assert_eq!(
        helper_idle_unload_from_env(Some("")),
        Duration::from_secs(60)
    );
    assert_eq!(
        helper_idle_unload_from_env(Some("0")),
        Duration::from_secs(60)
    );
    assert_eq!(
        helper_idle_unload_from_env(Some("invalid")),
        Duration::from_secs(60)
    );
    assert_eq!(
        helper_idle_unload_from_env(Some(" 45 ")),
        Duration::from_secs(45)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_background_with_up_to_date_vectors_spawns_zero_embed_workers() {
    let data = tempfile::tempdir().expect("tempdir");
    // Phase 1: create one memory file and build its vector index cleanly.
    {
        let fake = Fake::new("ok");
        let backend = fake.backend();
        let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
        let svc = super::super::service::MemoryService::open_with_model_manager(
            data.path().to_path_buf(),
            "home-mac",
            true,
            false,
            Arc::clone(&mm),
        )
        .expect("open service");
        svc.write_file(goat2_memory::EditRequest {
            path: "concepts/lazy-boot.md".to_owned(),
            content: "# Lazy Boot\n\n## Current\n- Startup must not spawn an idle ONNX worker when vectors are current.\n"
                .to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "ui".to_owned(),
            source: None,
        })
        .await
        .expect("write");
        let rebuilt = svc
            .handle_semantic_action("rebuild")
            .await
            .expect("rebuild");
        assert!(rebuilt.indexed_chunks > 0);
        svc.shutdown();
    }

    // Phase 2: reopen and run `start_background()` on the already up-to-date vault.
    let fake = Fake::new("ok");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("reopen service");
    svc.start_background();

    // Wait for the startup vector sync task to finish checking the index.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if mm.status().indexed_chunks > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(
        backend.spawn_count(),
        0,
        "idle startup with up-to-date vectors must not spawn --memory-embed-worker"
    );
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);
    assert_eq!(backend.worker_pid(), None);
    svc.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clean_recycle_during_search_does_not_immediately_respawn_worker() {
    use goat2_memory::search::HybridSearchV2Request;

    let data = tempfile::tempdir().expect("tempdir");
    let fake = Fake::new("recycle_after_embed");
    let backend = fake.backend();
    let mm = manager_with_helper(data.path(), &backend, Duration::from_secs(600));
    let svc = super::super::service::MemoryService::open_with_model_manager(
        data.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");

    svc.write_file(goat2_memory::EditRequest {
        path: "projects/recycle-search.md".to_owned(),
        content: "# Recycle\n\n## Current\n- Semantic search stays lazy after a planned recycle.\n"
            .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write");
    let rebuilt = svc
        .handle_semantic_action("rebuild")
        .await
        .expect("rebuild");
    assert!(rebuilt.indexed_chunks > 0);
    assert_eq!(
        svc.handle_semantic_action("prewarm")
            .await
            .expect("prewarm")
            .state,
        MemorySemanticState::ReadyWarm
    );
    let spawns_before_search = backend.spawn_count();

    // Search embeds the query and the worker cleanly recycles on that response (`recycling: true`).
    let res = svc
        .search_hybrid(HybridSearchV2Request {
            query: "planned recycle".to_owned(),
            time_budget_ms: Some(10_000),
            ..Default::default()
        })
        .await
        .expect("search");
    assert!(res.used_semantic);
    assert!(!res.hits.is_empty());

    // Wait briefly to confirm NO immediate background respawn happened right after the clean recycle.
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        backend.spawn_count(),
        spawns_before_search,
        "search must not immediately respawn a worker that cleanly recycled"
    );
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);

    // A subsequent search lazily respawns the worker on demand.
    let _ = svc
        .search_hybrid(HybridSearchV2Request {
            query: "planned recycle".to_owned(),
            time_budget_ms: Some(10_000),
            ..Default::default()
        })
        .await
        .expect("second search");
    let b = Arc::clone(&backend);
    tokio::task::spawn_blocking(move || {
        wait_for(
            "lazy respawn on next search",
            Duration::from_secs(10),
            || b.spawn_count() > spawns_before_search,
        )
    })
    .await
    .expect("wait");
    svc.shutdown();
}

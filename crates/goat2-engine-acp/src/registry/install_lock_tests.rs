//! #4769: ACP Registry install locks, receipts, uv extras and Volta's npm shim.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

const NPM_FIXTURE: &str = include_str!("testing/npm.fixture.sh");
const UV_FIXTURE: &str = include_str!("testing/uv.fixture.sh");

fn installer(dir: &Path, download: Arc<dyn ArchiveDownload>) -> Installer {
    Installer {
        cache_dir: dir.to_path_buf(),
        tools_dir: dir.join("tools"),
        platform: "linux".into(),
        architecture: "x64".into(),
        host_environment: Environment::new(),
        download,
    }
}

fn agent(distribution: serde_json::Value) -> Agent {
    serde_json::from_value(json!({
        "id": "example-agent", "name": "Example", "version": "1.2.3",
        "description": "d", "distribution": distribution
    }))
    .expect("agent")
}

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    crate::test_script::write_script(path, body);
}

/// An npm toolchain at `bin` (the v1 fixture) whose installs log and hold for `hold` seconds.
fn npm_env(dir: &Path, bin: &Path, hold: &str) -> (Environment, PathBuf) {
    script(&bin.join("npm"), NPM_FIXTURE);
    let log = dir.join("npm.log");
    std::fs::write(&log, "").unwrap();
    let env: Environment = [
        ("PATH".to_owned(), format!("{}:/usr/bin:/bin", bin.display())),
        ("FAKE_NPM_LOG".to_owned(), log.display().to_string()),
        (
            "FAKE_NPM_PREFIX".to_owned(),
            dir.join("external-npm-global").display().to_string(),
        ),
        ("FAKE_NPM_INSTALL_HOLD".to_owned(), hold.to_owned()),
        (
            "FAKE_NPM_MANIFEST".to_owned(),
            json!({"name": "@example/acp", "version": "1.2.3", "bin": {"example-agent": "dist/cli.js"}})
                .to_string(),
        ),
    ]
    .into();
    (env, log)
}

struct NoDownload;
#[async_trait]
impl ArchiveDownload for NoDownload {
    async fn open(&self, _: &str) -> Result<ByteStream, String> {
        Err("no download in this test".into())
    }
}

/// Two installs of one agent in one host process (two catalogs, one per environment) run npm once,
/// one after the other, and leave one receipt and no temporary receipt files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parallel_package_installs_take_turns_and_share_one_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (env, log) = npm_env(&root, &root.join("fake-node/bin"), "1");
    let agent = agent(json!({"npx": {"package": "@example/acp@1.2.3"}}));
    let a = installer(&root, Arc::new(NoDownload));
    let b = installer(&root, Arc::new(NoDownload));
    let (first, second) = tokio::join!(
        a.ensure_global_package(&agent, PackageKind::Npx, "@example/acp@1.2.3", &env),
        b.ensure_global_package(&agent, PackageKind::Npx, "@example/acp@1.2.3", &env),
    );
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.executable_path, second.executable_path);
    let log = std::fs::read_to_string(log).unwrap();
    assert!(!log.contains("OVERLAP"), "{log}");
    assert_eq!(
        log.lines().filter(|l| l.starts_with("install ")).count(),
        1,
        "{log}"
    );
    let receipts: Vec<String> = std::fs::read_dir(a.package_receipts_directory())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        receipts.iter().all(|name| !name.ends_with(".tmp")),
        "{receipts:?}"
    );
    assert_eq!(
        receipts.iter().filter(|n| n.ends_with(".json")).count(),
        1,
        "{receipts:?}"
    );
}

/// The first download never ends (its 20 minute bound ends it).
struct Stalled(Arc<tokio::sync::Notify>);
#[async_trait]
impl ArchiveDownload for Stalled {
    async fn open(&self, _: &str) -> Result<ByteStream, String> {
        self.0.notify_one();
        Ok(futures::stream::pending().boxed())
    }
}

/// When the second download opened, on tokio's clock.
struct Opened(
    Arc<AtomicUsize>,
    tokio::time::Instant,
    Arc<std::sync::Mutex<Option<Duration>>>,
);
#[async_trait]
impl ArchiveDownload for Opened {
    async fn open(&self, _: &str) -> Result<ByteStream, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        *self.2.lock().unwrap() = Some(self.1.elapsed());
        Err("second download refused".into())
    }
}

/// A binary install whose download runs longer than the old 5 minute stale age keeps its lock: a
/// second install (another catalog in this process) never takes it over, however old the lock
/// file's mtime, and only downloads once the first has ended.
#[tokio::test(start_paused = true)]
async fn a_long_download_keeps_its_install_lock() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let agent = agent(json!({"binary": {"linux-x86_64": {
        "archive": "https://registry.test/agent.tar.gz", "cmd": "./bin/example-agent"}}}));
    let target = agent.distribution.binary.as_ref().unwrap()["linux-x86_64"].clone();
    let opened = Arc::new(tokio::sync::Notify::new());
    let first = Arc::new(installer(&root, Arc::new(Stalled(opened.clone()))));
    let start = tokio::time::Instant::now();
    let when = Arc::new(std::sync::Mutex::new(None));
    let count = Arc::new(AtomicUsize::new(0));
    let second = installer(&root, Arc::new(Opened(count.clone(), start, when.clone())));
    let root_path = first.binary_paths(&agent, &target).unwrap().install_root;
    // Before #4769 the lock was `<install root>.lock`; now it is kept out of the install tree.
    let lock = [
        PathBuf::from(format!("{}.lock", root_path.display())),
        first.install_lock_path(&format!("binary\0{}", root_path.display())),
    ];
    let running = {
        let (first, agent, target) = (first.clone(), agent.clone(), target.clone());
        tokio::spawn(async move { first.install_binary(&agent, &target).await })
    };
    opened.notified().await;
    let held = lock
        .iter()
        .find(|p| p.exists())
        .expect("the first install's lock file");
    std::fs::File::options()
        .write(true)
        .open(held)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let _ = second.install_binary(&agent, &target).await;
    assert!(running.is_finished(), "the first install still runs");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let at = when.lock().unwrap().expect("second download opened");
    assert!(
        at >= ARCHIVE_REQUEST_TIMEOUT,
        "the second download opened {at:?} in, while the first held the lock"
    );
}

/// `pkg[extra]==1.0.0` is listed by `uv tool list` as `pkg v1.0.0`.
#[tokio::test]
async fn a_uv_package_with_extras_is_found_after_install() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let bin = root.join("fake-uv/bin");
    script(&bin.join("uv"), UV_FIXTURE);
    let log = root.join("uv.log");
    std::fs::write(&log, "").unwrap();
    let env: Environment = [
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", bin.display()),
        ),
        ("FAKE_UV_LOG".to_owned(), log.display().to_string()),
        (
            "FAKE_UV_BIN".to_owned(),
            root.join("external-uv-bin").display().to_string(),
        ),
    ]
    .into();
    let spec = "fast-agent-acp[cli]==0.10.1";
    let agent = agent(json!({"uvx": {"package": spec}}));
    let i = installer(&root, Arc::new(NoDownload));
    let installed = i
        .ensure_global_package(&agent, PackageKind::Uvx, spec, &env)
        .await
        .unwrap();
    assert!(installed.executable_path.ends_with("fast-agent"));
    i.ensure_global_package(&agent, PackageKind::Uvx, spec, &env)
        .await
        .unwrap();
    let log = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        log.lines()
            .filter(|l| l.starts_with("tool install"))
            .count(),
        1,
        "{log}"
    );
}

/// Volta's `npm` shim installs into Volta's own toolchain whatever `--prefix` says, so it is
/// refused before anything runs; a real npm inside Volta's tool image is used as usual.
#[tokio::test]
async fn voltas_npm_shim_is_refused_and_its_real_npm_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let volta = root.join(".volta");
    let (mut env, log) = npm_env(&root, &volta.join("tools/image/node/22.0.0/bin"), "0");
    script(&volta.join("bin/volta-shim"), "#!/bin/sh\nexit 64\n");
    std::os::unix::fs::symlink(volta.join("bin/volta-shim"), volta.join("bin/npm")).unwrap();
    let real_path = env["PATH"].clone();
    env.insert(
        "PATH".into(),
        format!("{}:{real_path}", volta.join("bin").display()),
    );
    let agent = agent(json!({"npx": {"package": "@example/acp@1.2.3"}}));
    let i = installer(&root, Arc::new(NoDownload));
    let error = i
        .ensure_global_package(&agent, PackageKind::Npx, "@example/acp@1.2.3", &env)
        .await
        .unwrap_err();
    assert_eq!(error.reason, Reason::RunnerUnavailable);
    assert!(error.detail.contains("Volta"), "{}", error.detail);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "");

    env.insert("PATH".into(), real_path);
    i.ensure_global_package(&agent, PackageKind::Npx, "@example/acp@1.2.3", &env)
        .await
        .unwrap();
}

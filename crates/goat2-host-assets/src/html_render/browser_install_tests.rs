use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

/// The folders the cleanups deleted or looked at, and the threads they ran on.
static REMOVALS: Mutex<Vec<(PathBuf, std::thread::ThreadId)>> = Mutex::new(Vec::new());

pub(super) fn note_removal(path: &Path) {
    let noted = (path.to_path_buf(), std::thread::current().id());
    REMOVALS.lock().unwrap().push(noted);
}

/// How many folders in `root` were removed. Deleting a browser of hundreds of files must not hold the async worker
/// (#7116), so a removal on the calling thread fails.
#[track_caller]
pub(in crate::html_render) fn removals_off_this_thread(root: &Path) -> usize {
    let threads: Vec<_> = REMOVALS
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with(root))
        .map(|(_, thread)| *thread)
        .collect();
    assert!(!threads.contains(&std::thread::current().id()));
    threads.len()
}

/// Sets when a folder was last changed. Windows opens a folder only when asked to, and changes one only for a writer.
pub(in crate::html_render) fn set_folder_modified(folder: &Path, at: std::time::SystemTime) {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    options.read(true);
    options
        .open(folder)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(at))
        .unwrap();
}

#[tokio::test]
async fn stale_cleanup_only_removes_old_matching_directories() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&root).unwrap();
    let dir = tempfile::tempdir_in(root).unwrap();
    for name in [".install-old", ".install-new", "other-old"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    for name in [".install-old", "other-old"] {
        set_folder_modified(&dir.path().join(name), old);
    }
    remove_stale_dirs(dir.path(), ".install-").await.unwrap();
    assert!(!dir.path().join(".install-old").exists());
    assert!(dir.path().join(".install-new").exists());
    assert!(dir.path().join("other-old").exists());
    remove_stale_dirs(dir.path(), "").await.unwrap();
    assert!(!dir.path().join("other-old").exists());
    assert!(dir.path().join(".install-new").exists());
    assert_eq!(removals_off_this_thread(dir.path()), 2);
}

fn archive(entries: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir =
        tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")).unwrap();
    let mut zip =
        zip::ZipWriter::new(std::fs::File::create(dir.path().join("archive.zip")).unwrap());
    for (name, body) in entries {
        zip.start_file(*name, SimpleFileOptions::default().unix_permissions(0o755))
            .unwrap();
        zip.write_all(body).unwrap();
    }
    zip.finish().unwrap();
    dir
}

#[test]
fn pinned_releases_match_v1() {
    assert_eq!(release("linux", "x86_64").unwrap().bytes, 127_965_683);
    assert_eq!(
        release("macos", "aarch64").unwrap().sha256,
        "17bf66d53c1b1104dcb641c5b331cd4ac5d200c778f5feed0934a0b92deaf8d6"
    );
    assert_eq!(release("windows", "aarch64").unwrap().platform, "win64");
    assert!(release("linux", "x86").is_none());
    assert_eq!(
        release("linux", "x86_64").unwrap().url(),
        "https://storage.googleapis.com/chrome-for-testing-public/157.0.8103.78/linux64/chrome-headless-shell-linux64.zip"
    );
}

#[test]
fn extracts_expected_executable_and_rejects_traversal_and_missing() {
    let good = archive(&[("root/chrome-headless-shell", b"browser")]);
    extract(
        &good.path().join("archive.zip"),
        &good.path().join("out"),
        "root/",
        "chrome-headless-shell",
    )
    .unwrap();
    assert_eq!(
        std::fs::read(good.path().join("out/chrome-headless-shell")).unwrap(),
        b"browser"
    );
    let bad = archive(&[("root/../escape", b"bad")]);
    assert!(
        extract(
            &bad.path().join("archive.zip"),
            &bad.path().join("out"),
            "root/",
            "chrome-headless-shell"
        )
        .is_err()
    );
    assert!(!bad.path().join("escape").exists());
    let missing = archive(&[("root/other", b"other")]);
    assert!(
        extract(
            &missing.path().join("archive.zip"),
            &missing.path().join("out"),
            "root/",
            "chrome-headless-shell"
        )
        .is_err()
    );
}

#[test]
fn rejects_escaping_and_cyclic_links() {
    let mut links = HashMap::new();
    links.insert(PathBuf::from("a"), PathBuf::from("../outside"));
    assert!(!resolve_link(Path::new("a"), &links));
    links.insert(PathBuf::from("a"), PathBuf::from("b"));
    links.insert(PathBuf::from("b"), PathBuf::from("a"));
    assert!(!resolve_link(Path::new("a"), &links));
    links.insert(PathBuf::from("b"), PathBuf::from("dir/file"));
    assert!(resolve_link(Path::new("a"), &links));
}

#[test]
fn extraction_rejects_symlink_escape() {
    let dir =
        tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")).unwrap();
    let archive = dir.path().join("archive.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file(
        "root/chrome-headless-shell",
        SimpleFileOptions::default().unix_permissions(0o755),
    )
    .unwrap();
    zip.write_all(b"browser").unwrap();
    zip.add_symlink("root/link", "../../outside", SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    assert!(
        extract(
            &archive,
            &dir.path().join("out"),
            "root/",
            "chrome-headless-shell"
        )
        .is_err()
    );
    assert!(!dir.path().join("outside").exists());
}

#[cfg(unix)]
#[test]
fn cached_executable_reads_the_override_root_then_the_data_dir_root() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let shared = tmp.path().join("shared");
    let release = release("linux", "x86_64").unwrap();
    let place = |root: &Path| {
        let bin = release.executable(root);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    };
    let roots = goat2_host_kit::chromium::cache_roots(&data, Some(shared.as_os_str()));
    assert_eq!(cached_executable(&roots, release), None);
    let in_data = place(&goat2_host_kit::chromium::default_cache_root(&data));
    assert_eq!(cached_executable(&roots, release), Some(in_data));
    let in_shared = place(&shared);
    assert_eq!(cached_executable(&roots, release), Some(in_shared.clone()));
    assert_eq!(roots[0], shared, "installs go to the override root");
    assert_eq!(install_root(roots.clone(), release).unwrap(), shared);

    // Agents behind a Vault fence can put a browser into the override root, so neither it nor an install there counts.
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.writable = shared.clone();
    let _seen = fence_for_this_thread(fence.shared());
    let in_data = release.executable(&roots[1]);
    assert_eq!(cached_executable(&roots, release), Some(in_data));
    assert_eq!(install_root(roots.clone(), release).unwrap(), roots[1]);
    let only_open = helper_roots(roots);
    assert_eq!(cached_executable(&only_open, release), None);
    assert_eq!(install_root(only_open, release).unwrap_err(), FENCED_FOLDER);
}

#[tokio::test]
async fn pinned_download_installs_when_requested() {
    let Some(dir) = std::env::var_os("GOAT2_TEST_INSTALL_DIR") else {
        eprintln!("skipping browser download: GOAT2_TEST_INSTALL_DIR is unset");
        return;
    };
    let release = release(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    let installed = install(Path::new(&dir), release, &release.url())
        .await
        .unwrap();
    assert!(runnable(&installed));
}

/// A local HTTP server that answers every GET with `body` and counts the requests (no internet).
async fn serve(body: Vec<u8>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/chrome-headless-shell-linux64.zip",
        listener.local_addr().unwrap()
    );
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let body = body.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                // Slow enough that concurrent callers overlap with the one download.
                // discipline-allow: test-fixed-sleep fake server latency; the test asserts the hit count, not a file read after it
                tokio::time::sleep(Duration::from_millis(200)).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (url, hits)
}

/// A pinned-shaped release for a fixture zip: the real linux64 layout with the fixture's size and digest.
fn fixture_release(zip: &[u8], sha256: Option<&str>) -> Release {
    let digest: String = Sha256::digest(zip)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Release {
        platform: "linux64",
        binary: "chrome-headless-shell",
        bytes: zip.len() as u64,
        sha256: Box::leak(sha256.map(str::to_owned).unwrap_or(digest).into_boxed_str()),
    }
}

fn fixture_zip() -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "chrome-headless-shell-linux64/chrome-headless-shell",
        SimpleFileOptions::default().unix_permissions(0o755),
    )
    .unwrap();
    zip.write_all(b"#!/bin/sh\nexit 0\n").unwrap();
    zip.finish().unwrap().into_inner()
}

#[cfg(unix)]
fn leftovers(root: &Path) -> Vec<String> {
    let platform = root.join("linux64");
    std::fs::read_dir(&platform)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_downloads_once_for_concurrent_callers_then_reuses_the_cache() {
    use std::sync::atomic::Ordering;
    let zip = fixture_zip();
    let (url, hits) = serve(zip.clone()).await;
    let release = fixture_release(&zip, None);
    let tmp = tempfile::tempdir().unwrap();
    let roots = vec![tmp.path().join("cache")];
    let calls = (0..4).map(|_| ensure_in(roots.clone(), release, url.clone(), true));
    let results = futures_util::future::join_all(calls).await;
    let installed = release.executable(&roots[0]);
    for result in results {
        assert_eq!(result.unwrap(), installed);
    }
    assert!(runnable(&installed));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "one download for four callers"
    );
    assert_eq!(
        ensure_in(roots.clone(), release, url, true).await.unwrap(),
        installed
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a cached shell is never fetched again"
    );
    assert_eq!(
        leftovers(&roots[0]),
        [VERSION],
        "no staging folder left behind"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_fails_closed_on_a_digest_mismatch_and_leaves_no_files() {
    let zip = fixture_zip();
    let (url, _) = serve(zip.clone()).await;
    let release = fixture_release(&zip, Some(&"0".repeat(64)));
    let tmp = tempfile::tempdir().unwrap();
    let roots = vec![tmp.path().join("cache")];
    let error = ensure_in(roots.clone(), release, url, true)
        .await
        .unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");
    assert!(!runnable(&release.executable(&roots[0])));
    assert!(
        leftovers(&roots[0]).is_empty(),
        "{:?}",
        leftovers(&roots[0])
    );
}

#[tokio::test]
async fn ensure_refuses_without_a_download_when_auto_install_is_off() {
    ensure_refuses_without_a_download_when_auto_install_is_off_body().await;
}

/// The helper sees only the first root, so a shell in the data directory's root behind an empty override does
/// not count: the install goes into the override.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_for_the_helper_installs_into_the_override_root_only() {
    use std::sync::atomic::Ordering;
    let zip = fixture_zip();
    let (url, hits) = serve(zip.clone()).await;
    let release = fixture_release(&zip, None);
    let tmp = tempfile::tempdir().unwrap();
    let roots = chromium::cache_roots(
        &tmp.path().join("data"),
        Some(tmp.path().join("override").as_os_str()),
    );
    let in_default = release.executable(&roots[1]);
    std::fs::create_dir_all(in_default.parent().unwrap()).unwrap();
    std::fs::write(&in_default, b"#!/bin/sh\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&in_default, std::fs::Permissions::from_mode(0o755)).unwrap();
    let installed = ensure_in(helper_roots(roots.clone()), release, url, true)
        .await
        .unwrap();
    assert_eq!(installed, release.executable(&roots[0]));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

async fn ensure_refuses_without_a_download_when_auto_install_is_off_body() {
    use std::sync::atomic::Ordering;
    let zip = fixture_zip();
    let (url, hits) = serve(zip.clone()).await;
    let release = fixture_release(&zip, None);
    let tmp = tempfile::tempdir().unwrap();
    let roots = vec![tmp.path().join("cache")];
    let error = ensure_in(roots.clone(), release, url, false)
        .await
        .unwrap_err();
    assert!(error.contains("GOAT2_BROWSER_AUTO_INSTALL=0"), "{error}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(!roots[0].exists());
}

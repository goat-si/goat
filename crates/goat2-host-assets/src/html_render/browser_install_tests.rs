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

/// A zip of executables, and of links for names that end in @.
fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
    let options = SimpleFileOptions::default().unix_permissions(0o755);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in entries {
        if let Some(link) = name.strip_suffix('@') {
            zip.add_symlink(link, *body, options).unwrap();
        } else {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
    }
    zip.finish().unwrap().into_inner()
}

/// Unpacks a zip whose browser is App/MacOS/Chrome into the folder "out".
fn unpack(entries: &[(&str, &str)], limit: u64) -> (tempfile::TempDir, Result<(), String>) {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("archive.zip");
    std::fs::write(&archive, zip_of(entries)).unwrap();
    let out = dir.path().join("out");
    let result = extract(&archive, &out, "root/", "App/MacOS/Chrome", limit);
    (dir, result)
}

#[test]
fn pinned_releases_cover_every_platform() {
    for (os, arch, archive) in [
        ("linux", "x86_64", "linux64/chrome-linux64.zip"),
        ("linux", "aarch64", "linux-arm64/chrome-linux-arm64.zip"),
        ("macos", "aarch64", "mac-arm64/chrome-mac-arm64.zip"),
        ("macos", "x86_64", "mac-x64/chrome-mac-x64.zip"),
        ("windows", "x86", "win32/chrome-win32.zip"),
        ("windows", "aarch64", "win64/chrome-win64.zip"),
    ] {
        let release = release(os, arch).unwrap();
        let base = "https://storage.googleapis.com/chrome-for-testing-public/157.0.8103.78";
        assert_eq!(release.url(), format!("{base}/{archive}"));
        assert!(release.bytes < MAX_BYTES && release.sha256.len() == 64);
    }
    assert!(release("linux", "x86").is_none());
}

const BROWSER: (&str, &str) = ("root/App/MacOS/Chrome", "browser");

#[cfg(unix)]
#[test]
fn unpacks_a_browser_with_links_that_stay_inside() {
    let library = ("root/App/F/1/lib", "library");
    let links = [
        ("root/App/F/Current@", "1"),
        ("root/App/lib@", "F/Current/lib"),
    ];
    let (dir, result) = unpack(&[BROWSER, library, links[0], links[1]], 14);
    result.unwrap();
    let read = |path: &str| std::fs::read_to_string(dir.path().join("out/App").join(path));
    assert_eq!(read("MacOS/Chrome").unwrap(), "browser");
    assert_eq!(read("lib").unwrap(), "library");
    let (_dir, too_large) = unpack(&[BROWSER, library], 13);
    assert!(too_large.unwrap_err().contains("too large"));
}

#[test]
fn refuses_archives_that_leave_their_folder_or_lack_the_browser() {
    for (name, body) in [
        ("root/../escape", "bad"),
        ("other/file", "bad"),
        ("root/link@", "../../escape"),
        ("root/link@", "/etc/hosts"),
        ("root/link@", "missing/file"),
        ("root/link@", "link"),
        ("root/link@", "../out/App/MacOS/Chrome"),
    ] {
        let (dir, result) = unpack(&[BROWSER, (name, body)], 100);
        assert!(result.is_err(), "{name} {body}");
        assert!(!dir.path().join("escape").exists());
    }
    assert!(unpack(&[("root/Chrome", "elsewhere")], 100).1.is_err());
}

#[cfg(unix)]
#[test]
fn folders_are_never_created_through_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let (base, outside) = (dir.path().join("base"), dir.path().join("outside"));
    std::fs::create_dir(&base).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, base.join("link")).unwrap();
    create_plain_dirs(&base, Path::new("a/b")).unwrap();
    assert!(base.join("a/b").is_dir());
    assert!(create_plain_dirs(&base, Path::new("link/b")).is_err());
    assert!(!outside.join("b").exists());
    let undeclared = is_plain_tree(&base, &HashMap::new());
    assert!(!undeclared.unwrap());
}

/// Puts an executable where a browser is expected.
#[cfg(unix)]
fn place(bin: PathBuf) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[cfg(unix)]
#[test]
fn cached_executable_reads_the_override_root_then_the_data_dir_root() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let shared = tmp.path().join("shared");
    let release = release("linux", "x86_64").unwrap();
    let roots = goat2_host_kit::chromium::cache_roots(&data, Some(shared.as_os_str()));
    assert_eq!(cached_executable(&roots, release), None);
    let in_data = place(release.executable(&chromium::default_cache_root(&data)));
    assert_eq!(cached_executable(&roots, release), Some(in_data));
    let in_shared = place(release.executable(&shared));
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
    let address = listener.local_addr().unwrap();
    let url = format!("http://{address}/chrome-linux64.zip");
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

/// A served fixture release with the real linux64 layout, its size and its digest, and an empty cache root.
struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    release: Release,
    url: String,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Fixture {
    /// A browser with this many files beside it.
    async fn new(count: usize, sha256: Option<&str>) -> Self {
        let names: Vec<_> = (0..count).map(|i| format!("chrome-linux64/{i}")).collect();
        let mut entries = vec![("chrome-linux64/chrome", "#!/bin/sh\nexit 0\n")];
        entries.extend(names.iter().map(|name| (name.as_str(), "x")));
        let zip = zip_of(&entries);
        let digest = Sha256::digest(&zip);
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let release = Release {
            platform: chromium::shell_platform("linux", "x86_64").unwrap(),
            bytes: zip.len() as u64,
            sha256: Box::leak(sha256.map(str::to_owned).unwrap_or(digest).into_boxed_str()),
        };
        let (url, hits) = serve(zip).await;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        Self {
            _tmp: tmp,
            root,
            release,
            url,
            hits,
        }
    }

    async fn ensure(&self, managed: Managed) -> InstallResult {
        let (roots, url) = (vec![self.root.clone()], self.url.clone());
        ensure_in(roots, self.release, url, managed).await
    }

    fn downloads(&self) -> usize {
        self.hits.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// What is in the platform folder, but for its lock files.
    fn versions(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.root.join("chrome-linux64")).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != INSTALL_LOCK && !name.starts_with(".use-"))
            .collect();
        names.sort();
        names
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_downloads_once_for_concurrent_callers_then_reuses_the_cache() {
    let fixture = Fixture::new(0, None).await;
    let installed = fixture.release.executable(&fixture.root);
    let calls = (0..4).map(|_| fixture.ensure(Managed::Install));
    for result in futures_util::future::join_all(calls).await {
        assert_eq!(result.unwrap(), installed);
    }
    assert!(runnable(&installed));
    assert_eq!(fixture.downloads(), 1, "one download for four callers");
    assert_eq!(fixture.ensure(Managed::Install).await.unwrap(), installed);
    assert_eq!(fixture.downloads(), 1, "a cached browser is kept");
    assert_eq!(fixture.versions(), [VERSION], "no staging folder");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_fails_closed_on_a_digest_mismatch_and_leaves_no_files() {
    let fixture = Fixture::new(0, Some(&"0".repeat(64))).await;
    let error = fixture.ensure(Managed::Install).await.unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");
    assert_eq!(fixture.downloads(), 1);
    assert!(fixture.versions().is_empty(), "{:?}", fixture.versions());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_install_waits_for_another_host_then_repairs_and_prunes() {
    for other_host_finishes in [false, true] {
        let fixture = Fixture::new(0, None).await;
        let folder = fixture.root.join("chrome-linux64");
        for version in ["100.0.0.1", "101.0.0.1", "999.0.0.1"] {
            place(folder.join(version).join("chrome"));
        }
        std::fs::create_dir_all(folder.join(VERSION).join("half")).unwrap();
        std::fs::create_dir(folder.join(".download-left")).unwrap();
        let in_use = chromium::use_lock_path(&folder, "101.0.0.1");
        let _running = BrowserLock::try_take(&in_use, true).unwrap().unwrap();
        let other = BrowserLock::try_take(&folder.join(INSTALL_LOCK), false).unwrap();
        let install = fixture.ensure(Managed::Install);
        tokio::pin!(install);
        let early = tokio::time::timeout(Duration::from_millis(400), &mut install).await;
        assert!(early.is_err() && fixture.downloads() == 0);
        let installed = fixture.release.executable(&fixture.root);
        if other_host_finishes {
            place(installed.clone());
        }
        drop(other);
        assert_eq!(install.await.unwrap(), installed);
        assert_eq!(fixture.downloads(), usize::from(!other_host_finishes));
        if !other_host_finishes {
            assert_eq!(fixture.versions(), ["101.0.0.1", VERSION, "999.0.0.1"]);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_install_keeps_its_lock_until_its_files_are_gone() {
    let fixture = Fixture::new(3000, None).await;
    let folder = fixture.root.join("chrome-linux64");
    let (root, release, url) = (fixture.root.clone(), fixture.release, fixture.url.clone());
    let installing = tokio::spawn(async move { install(&root, release, &url).await });
    let unpacks = || {
        let mut found = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        found.any(|entry| entry.path().join("browser").exists())
    };
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while !unpacks() {
        let waits = !installing.is_finished() && std::time::Instant::now() < until;
        assert!(waits, "no unpacking was seen");
        tokio::time::sleep(Duration::from_millis(1)).await; // discipline-allow: test-fixed-sleep poll inside a 20 s deadline
    }
    installing.abort();
    let _ = installing.await;
    let lock = lock_installs(&folder, Duration::from_secs(20)).await;
    assert!(lock.is_ok());
    assert_eq!(fixture.versions(), [VERSION], "no staging folder");
    let files = std::fs::read_dir(folder.join(VERSION)).unwrap();
    assert_eq!(files.count(), 3001);
}

#[cfg(unix)]
#[tokio::test]
async fn ensure_refuses_without_a_download_when_auto_install_is_off() {
    let fixture = Fixture::new(0, None).await;
    let turned_off = |name| Managed::from_values(move |key| (key == name).then(|| "0".into()));
    let cached_only = turned_off("GOAT2_BROWSER_AUTO_INSTALL");
    let error = fixture.ensure(cached_only).await.unwrap_err();
    assert!(error.contains("GOAT2_BROWSER_AUTO_INSTALL=0"), "{error}");
    assert!(!fixture.root.exists());
    let cached = place(fixture.release.executable(&fixture.root));
    assert_eq!(fixture.ensure(cached_only).await.unwrap(), cached);
    let off = turned_off("GOAT2_MANAGED_CHROME");
    let error = fixture.ensure(off).await.unwrap_err();
    assert!(error.contains("GOAT2_MANAGED_CHROME=0"), "{error}");
    assert_eq!(fixture.downloads(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_shell_stays_until_it_is_removed_and_no_browser_goes_while_it_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, root) = (tmp.path(), chromium::default_cache_root(tmp.path()));
    let platform = chromium::current_shell_platform().unwrap();
    let [shell, chrome] = [chromium::legacy_shell(platform), platform]
        .map(|kind| place(chromium::pinned_shell(&root, kind)));
    let cached = managed_executable(data, Managed::CachedOnly).unwrap();
    assert_eq!(cached, shell);
    let off = managed_executable(data, Managed::Off).unwrap_err();
    assert!(off.contains("GOAT2_MANAGED_CHROME=0"), "{off}");
    let release = release(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    let install = |replace, managed| install_into(vec![root.clone()], release, replace, managed);
    assert_eq!(install(false, Managed::CachedOnly).await.unwrap(), shell);
    assert_eq!(install(true, Managed::CachedOnly).await.unwrap(), chrome);
    assert_eq!(install(true, Managed::Off).await.unwrap_err(), off);
    let running = chromium::use_lock(&shell).unwrap();
    let remove = |only_shells| remove_from(vec![root.clone()], platform, only_shells);
    assert_eq!(remove(true).await.unwrap(), [shell.parent().unwrap()]);
    drop(running);
    assert!(remove(true).await.unwrap().is_empty());
    assert_eq!(chromium::cached_browsers(&root, platform), [chrome]);
    let download = root.join(platform.key).join(".download-left");
    let old_shells = root.join(chromium::legacy_shell(platform).key);
    let unfinished = [download, old_shells.join(".install-left")];
    for folder in &unfinished {
        std::fs::create_dir(folder).unwrap();
        set_folder_modified(folder, std::time::UNIX_EPOCH);
    }
    assert!(remove(false).await.unwrap().is_empty());
    assert!(chromium::cached_browsers(&root, platform).is_empty());
    assert!(!unfinished.iter().any(|folder| folder.exists()));
}

/// The helper sees only the first root, so a browser in the data directory's root behind an empty override does
/// not count: the install goes into the override.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_for_the_helper_installs_into_the_override_root_only() {
    let fixture = Fixture::new(0, None).await;
    let data = fixture.root.with_file_name("data");
    let roots = chromium::cache_roots(&data, Some(fixture.root.as_os_str()));
    place(fixture.release.executable(&roots[1]));
    let (release, url) = (fixture.release, fixture.url.clone());
    let installed = ensure_in(helper_roots(roots), release, url, Managed::Install);
    assert_eq!(installed.await.unwrap(), release.executable(&fixture.root));
    assert_eq!(fixture.downloads(), 1);
}

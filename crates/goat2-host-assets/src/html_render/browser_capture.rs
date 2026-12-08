//! One isolated CDP capture, adapted from v1's htmlRender/headlessChrome.ts.
//! The caller owns the profile directory and must supply a public-only SOCKS5 proxy.
//!
//! The browser is started with `posix_spawn` called directly, never `Command::pre_exec`: any
//! pre_exec hook makes std fork and exec, and on macOS a fork while another host thread is inside a
//! libSystem once-initializer (libnotify, reached through `getpwuid_r` and name lookups) aborts the
//! forked child in `_notify_fork_child` (SIGKILL) before exec (same note as
//! `goat2-engine-acp/src/process.rs`). Chrome's `--remote-debugging-pipe` fixes the CDP pipe at
//! fds 3 (Chrome reads) and 4 (Chrome writes), which std cannot place without a hook, so
//! [spawn_browser] does it with `posix_spawn_file_actions_adddup2`.

use std::path::Path;
#[cfg(any(unix, test))]
use std::{collections::HashMap, time::Duration};

#[cfg(any(unix, test))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
#[cfg(any(unix, test))]
use serde_json::{Value, json};
#[cfg(unix)]
use tokio::io::AsyncReadExt;
#[cfg(any(unix, test))]
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};

use super::preview::Appearance;

#[cfg(any(unix, test))]
const PAGE_ORIGIN: &str = "http://t3-page.localhost";
#[cfg(any(unix, test))]
const PAGE_URL: &str = "http://t3-page.localhost/page.html";
#[cfg(any(unix, test))]
const SETTLE: &str = "document.fonts.ready.then(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))))";
#[cfg(any(unix, test))]
const MEASURE: &str = "(() => { const root = document.documentElement; return root.scrollHeight > root.clientHeight ? root.scrollHeight : root.getBoundingClientRect().height; })()";
#[cfg(any(unix, test))]
const MAX_CONSOLE_MESSAGES: usize = 20;
#[cfg(any(unix, test))]
const MAX_CONSOLE_TEXT_UNITS: usize = 500;
#[cfg(any(unix, test))]
const MAX_CAPTURE_HEIGHT: u32 = 4000;

#[derive(Debug, thiserror::Error)]
#[error("Headless Chrome could not render the page: {0}.")]
pub struct BrowserCaptureError(pub String);

const ROOT_ERROR: &str = "GOAT server is running as root; Chrome's sandbox cannot start. Run GOAT as a nonroot user. Otherwise set `GOAT_SERVER_BROWSER_SANDBOX=0` in the GOAT server's environment and restart the server; this disables Chrome's sandbox. `goat browser setup` cannot fix root sandboxing";
const SANDBOX_ERROR: &str = "This host blocks the sandbox GOAT's browser runs in (AppArmor on Ubuntu 23.10+). Install an AppArmor profile at /etc/apparmor.d/goat-chrome-headless-shell containing:\nabi <abi/4.0>,\ninclude <tunables/global>\nprofile goat-chrome-headless-shell /**/tools/chrome-headless-shell/*/*/chrome-headless-shell flags=(unconfined) {\n  userns,\n  include if exists <local/goat-chrome-headless-shell>\n  include if exists <local/t3-chrome-headless-shell>\n}\nThen run `sudo apparmor_parser -r /etc/apparmor.d/goat-chrome-headless-shell` and try again. If using a system browser, its executable needs a matching AppArmor profile";

impl BrowserCaptureError {
    pub fn is_setup_error(&self) -> bool {
        self.0 == ROOT_ERROR || self.0 == SANDBOX_ERROR
    }
}

#[cfg(any(unix, test))]
fn diagnose_stderr(stderr: &[u8], root: bool) -> Option<BrowserCaptureError> {
    let text = String::from_utf8_lossy(stderr);
    if text.contains("Running as root without --no-sandbox")
        || (root && text.contains("No usable sandbox"))
    {
        Some(BrowserCaptureError(ROOT_ERROR.into()))
    } else if text.contains("No usable sandbox") {
        Some(BrowserCaptureError(SANDBOX_ERROR.into()))
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsoleMessage {
    pub level: String,
    pub text: String,
}

#[derive(Debug)]
pub struct BrowserCapture {
    pub png: String,
    pub content_height: u32,
    pub captured_height: u32,
    pub console_messages: Vec<ConsoleMessage>,
    pub console_message_count: usize,
}

/// Capture a page. `profile_directory` must be an empty, private directory dedicated to this
/// invocation. `no_sandbox` must only be enabled where the caller has selected that policy.
/// Dropping the future kills the child; on normal completion and timeout it is also reaped.
#[cfg(unix)]
pub async fn capture_html_screenshot(
    executable: &Path,
    html: &str,
    width: u32,
    appearance: Appearance,
    proxy_port: u16,
    profile_directory: &Path,
    no_sandbox: bool,
) -> Result<BrowserCapture, BrowserCaptureError> {
    capture_with_pool_ttl(
        executable,
        html,
        width,
        appearance,
        proxy_port,
        profile_directory,
        no_sandbox,
        Duration::from_secs(90),
    )
    .await
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
async fn capture_with_pool_ttl(
    executable: &Path,
    html: &str,
    width: u32,
    appearance: Appearance,
    proxy_port: u16,
    profile_directory: &Path,
    no_sandbox: bool,
    idle_ttl: Duration,
) -> Result<BrowserCapture, BrowserCaptureError> {
    if width == 0 || proxy_port == 0 {
        return Err(BrowserCaptureError("invalid width or proxy port".into()));
    }
    let mut entries = tokio::fs::read_dir(profile_directory)
        .await
        .map_err(|_| BrowserCaptureError("the browser profile is not accessible".into()))?;
    if entries
        .next_entry()
        .await
        .map_err(|_| BrowserCaptureError("the browser profile is not accessible".into()))?
        .is_some()
    {
        return Err(BrowserCaptureError(
            "the browser profile must be empty".into(),
        ));
    }
    let root = profile_directory
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("/tmp"));
    let key = PoolKey {
        executable: executable.to_owned(),
        no_sandbox,
        root: root.to_owned(),
    };
    let mut entry = take_pooled(&key);
    let reused = entry.is_some();
    if entry.is_none() {
        entry = Some(spawn_pooled(&key)?);
    }
    let mut browser = entry.expect("browser was just acquired");
    let mut context = browser.create_context(proxy_port).await;
    if reused && context.is_err() {
        browser.shutdown().await;
        browser = spawn_pooled(&key)?;
        context = browser.create_context(proxy_port).await;
    }
    let context = match context {
        Ok(context) => context,
        Err(error) => return Err(browser.shutdown_with_error(error).await),
    };
    browser.cdp.as_mut().expect("live CDP").reset(html);
    let capture = timeout(
        Duration::from_secs(20),
        browser
            .cdp
            .as_mut()
            .expect("live CDP")
            .capture_in_context(width, appearance, &context),
    )
    .await
    .unwrap_or_else(|_| {
        Err(BrowserCaptureError(
            "the page did not finish loading within 20 seconds".into(),
        ))
    });
    let disposed = timeout(
        Duration::from_secs(2),
        browser.cdp.as_mut().expect("live CDP").command(
            "Target.disposeBrowserContext",
            json!({"browserContextId":context}),
            false,
        ),
    )
    .await;
    let reusable = capture.is_ok()
        && matches!(disposed, Ok(Ok(_)))
        && matches!(browser.child.try_reap(), Ok(false));
    if reusable {
        put_pooled(key, browser, idle_ttl);
        capture
    } else {
        let result = match (capture, disposed) {
            (Err(error), _) => Err(error),
            (Ok(_), Err(_)) => Err(BrowserCaptureError(
                "browser context disposal timed out".into(),
            )),
            (Ok(_), Ok(Err(error))) => Err(error),
            (Ok(capture), Ok(Ok(_))) => Ok(capture),
        };
        match result {
            Err(error) => Err(browser.shutdown_with_error(error).await),
            Ok(capture) => {
                browser.shutdown().await;
                Ok(capture)
            }
        }
    }
}

#[cfg(unix)]
fn spawn_pooled(key: &PoolKey) -> Result<PooledBrowser, BrowserCaptureError> {
    let profile = super::browser_install::PoolProfile::create(&key.root)
        .map_err(|_| BrowserCaptureError("the browser profile could not be created".into()))?;
    let executable = &key.executable;
    let profile_directory = &profile.0;
    let no_sandbox = key.no_sandbox;
    let mut args: Vec<std::ffi::OsString> = [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--hide-scrollbars",
        "--mute-audio",
        "--block-new-web-contents",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    args.push("--proxy-server=socks5://127.0.0.1:1".into());
    let mut user_data_dir = std::ffi::OsString::from("--user-data-dir=");
    user_data_dir.push(profile_directory.as_os_str());
    args.push(user_data_dir);
    if no_sandbox {
        args.push("--no-sandbox".into());
    }
    args.push("about:blank".into());
    // Duplicate the child ends above fd 4: pipe creation may have allocated fd 2, 3 or 4, and a
    // spawn dup2 must never overwrite another source (see [spawn_browser]).
    use std::os::fd::{AsFd, AsRawFd};
    let pipe_error = || BrowserCaptureError("could not create the browser pipes".into());
    // mio marks a new pipe close-on-exec in a second call on macOS: all three are made under the
    // host's spawn lock (goat2_engine_api::spawn_guard), so no guarded spawn inherits one.
    let pipes = goat2_engine_api::spawn_guard::create_locked(|| {
        Ok::<_, std::io::Error>((
            tokio::net::unix::pipe::pipe()?,
            tokio::net::unix::pipe::pipe()?,
            tokio::net::unix::pipe::pipe()?,
        ))
    });
    let ((input, child_input), (child_output, output), (child_stderr, mut stderr)) =
        pipes.map_err(|_| pipe_error())?;
    let child_input_fd = child_fd(child_input.as_raw_fd()).map_err(|_| pipe_error())?;
    let child_output_fd = child_fd(child_output.as_raw_fd()).map_err(|_| pipe_error())?;
    let child_stderr_fd = child_fd(child_stderr.as_raw_fd()).map_err(|_| pipe_error())?;
    drop(child_input);
    drop(child_output);
    drop(child_stderr);
    let spawned = spawn_browser(
        executable,
        &args,
        ChildFds {
            cdp_input: child_input_fd.as_fd(),
            cdp_output: child_output_fd.as_fd(),
            stderr: child_stderr_fd.as_fd(),
        },
    );
    // The child holds its own copies now; release the parent's so EOF reaches both sides.
    drop(child_input_fd);
    drop(child_output_fd);
    drop(child_stderr_fd);
    let child =
        spawned.map_err(|_| BrowserCaptureError("the browser could not be started".into()))?;
    let stderr_task = tokio::spawn(async move {
        let mut tail = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&chunk[..n]);
            if tail.len() > 16 * 1024 {
                tail.drain(..tail.len() - 16 * 1024);
            }
        }
        tail
    });
    Ok(PooledBrowser {
        cdp: Some(Cdp::new(output, input, "")),
        child,
        stderr_task: Some(stderr_task),
        profile,
    })
}

#[cfg(unix)]
#[derive(Clone, PartialEq, Eq)]
struct PoolKey {
    executable: std::path::PathBuf,
    no_sandbox: bool,
    root: std::path::PathBuf,
}

#[cfg(unix)]
struct PooledBrowser {
    cdp: Option<Cdp>,
    child: BrowserProcess,
    stderr_task: Option<tokio::task::JoinHandle<Vec<u8>>>,
    profile: super::browser_install::PoolProfile,
}

#[cfg(unix)]
impl Drop for PooledBrowser {
    fn drop(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

#[cfg(unix)]
impl PooledBrowser {
    async fn create_context(&mut self, proxy_port: u16) -> Result<String, BrowserCaptureError> {
        let result = timeout(Duration::from_secs(20), self.cdp.as_mut().expect("live CDP").command(
            "Target.createBrowserContext", json!({"disposeOnDetach":true,"proxyServer":format!("socks5://127.0.0.1:{proxy_port}"),"proxyBypassList":"<-loopback>"}), false)).await
            .map_err(|_| BrowserCaptureError("browser context creation timed out".into()))??;
        Ok(required_str(&result, "browserContextId")?.to_owned())
    }
    async fn shutdown(&mut self) -> Vec<u8> {
        if let Some(mut cdp) = self.cdp.take() {
            let _ = timeout(
                Duration::from_secs(2),
                cdp.post("Browser.close", json!({}), false),
            )
            .await;
            drop(cdp);
        }
        if !self.child.wait_for_exit(Duration::from_secs(2)).await {
            self.child.kill();
            self.child.wait_for_exit(Duration::from_secs(2)).await;
        }
        let stderr = if let Some(mut task) = self.stderr_task.take() {
            match timeout(Duration::from_millis(200), &mut task).await {
                Ok(Ok(bytes)) => bytes,
                _ => {
                    task.abort();
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let _ = super::browser_install::remove_stale_dirs(
            self.profile.0.parent().unwrap_or(Path::new("/tmp")),
            "pool-",
        )
        .await;
        stderr
    }
    async fn shutdown_with_error(&mut self, error: BrowserCaptureError) -> BrowserCaptureError {
        let stderr = self.shutdown().await;
        diagnose_stderr(&stderr, unsafe { libc::geteuid() == 0 }).unwrap_or(error)
    }
}

#[cfg(unix)]
struct PoolSlot {
    key: PoolKey,
    browser: PooledBrowser,
    generation: u64,
}
#[cfg(unix)]
static POOL: std::sync::Mutex<Option<PoolSlot>> = std::sync::Mutex::new(None);
#[cfg(unix)]
static POOL_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(unix)]
fn take_pooled(key: &PoolKey) -> Option<PooledBrowser> {
    let mut slot = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|entry| &entry.key == key) {
        slot.take().map(|entry| entry.browser)
    } else {
        None
    }
}

#[cfg(unix)]
fn put_pooled(key: PoolKey, browser: PooledBrowser, idle_ttl: Duration) {
    let generation = POOL_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut slot = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return;
    }
    *slot = Some(PoolSlot {
        key,
        browser,
        generation,
    });
    drop(slot);
    tokio::spawn(async move {
        tokio::time::sleep(idle_ttl).await;
        let entry = {
            let mut slot = POOL.lock().unwrap_or_else(|e| e.into_inner());
            if slot
                .as_ref()
                .is_some_and(|entry| entry.generation == generation)
            {
                slot.take()
            } else {
                None
            }
        };
        if let Some(mut entry) = entry {
            entry.browser.shutdown().await;
        }
    });
}

/// Lowest fd a spawn source may use: 0-4 are the child's targets.
#[cfg(unix)]
const FIRST_FREE_FD: libc::c_int = 5;

/// A CLOEXEC copy of a pipe end at or above [FIRST_FREE_FD], switched to blocking: Chrome expects
/// blocking pipe endpoints (std's piped stderr is blocking too). The parent ends are separate
/// open files and remain nonblocking.
#[cfg(unix)]
fn child_fd(fd: libc::c_int) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: fcntl duplicates a valid pipe fd; ownership of the new fd is unique.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, FIRST_FREE_FD) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(copy) };
    let flags = unsafe { libc::fcntl(copy, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(copy, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(owned)
}

/// The parent-side copies placed into the child. Each must be at or above [FIRST_FREE_FD] (so no
/// dup2 onto 2-4 overwrites a later source) and CLOEXEC (so only the copy at its target number
/// survives exec: dup2 clears CLOEXEC on the new fd, the source keeps it).
#[cfg(unix)]
struct ChildFds<'a> {
    /// Becomes fd 3: Chrome reads CDP from it.
    cdp_input: std::os::fd::BorrowedFd<'a>,
    /// Becomes fd 4: Chrome writes CDP to it.
    cdp_output: std::os::fd::BorrowedFd<'a>,
    /// Becomes fd 2.
    stderr: std::os::fd::BorrowedFd<'a>,
}

/// Starts `program` with `posix_spawnp` (a bare name is searched on PATH, as `Command` does):
/// stdin and stdout on /dev/null, [ChildFds] on 2, 3 and 4, the host's environment, the calling
/// thread's signal mask and SIGPIPE back at its default (as std's spawn in Rust 1.95; the host
/// ignores SIGPIPE). On macOS `POSIX_SPAWN_CLOEXEC_DEFAULT` also closes every other inherited fd;
/// elsewhere the host's fds are CLOEXEC (Rust opens them so). No fork: glibc uses
/// `clone(CLONE_VFORK)` and runs no atfork handlers, macOS has a posix_spawn system call.
///
/// The executable must be a binary or a script with a `#!` line: `posix_spawnp` returns ENOEXEC
/// for a shebang-less script, which `execvp` would have run with /bin/sh. Chrome, Chromium,
/// chrome-headless-shell and their distribution wrappers (shebang scripts) all qualify.
#[cfg(unix)]
fn spawn_browser(
    program: &Path,
    args: &[std::ffi::OsString],
    fds: ChildFds<'_>,
) -> std::io::Result<BrowserProcess> {
    use std::{
        ffi::{CString, OsStr},
        io::{Error, ErrorKind},
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        ptr,
    };
    let sources = [
        (fds.stderr.as_raw_fd(), 2),
        (fds.cdp_input.as_raw_fd(), 3),
        (fds.cdp_output.as_raw_fd(), 4),
    ];
    if sources.iter().any(|(source, _)| *source < FIRST_FREE_FD) {
        return Err(Error::new(ErrorKind::InvalidInput, "spawn fd below 5"));
    }
    // Reserved before the browser exists, so a dropped handle always has a thread to reap on.
    let reaper = reaper()?;
    let c_string = |value: &OsStr| {
        CString::new(value.as_bytes())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "nul byte in spawn argument"))
    };
    let program = c_string(program.as_os_str())?;
    let mut argv_owned = vec![program.clone()];
    for arg in args {
        argv_owned.push(c_string(arg)?);
    }
    // vars_os copies under std's environment lock, so a concurrent set_var cannot race the read.
    let envp_owned = std::env::vars_os()
        .filter_map(|(key, value)| {
            let mut pair = key;
            pair.push("=");
            pair.push(value);
            CString::new(pair.as_bytes()).ok()
        })
        .collect::<Vec<_>>();
    let mut argv: Vec<*mut libc::c_char> = argv_owned
        .iter()
        .map(|arg| arg.as_ptr().cast_mut())
        .collect();
    argv.push(ptr::null_mut());
    let mut envp: Vec<*mut libc::c_char> = envp_owned
        .iter()
        .map(|pair| pair.as_ptr().cast_mut())
        .collect();
    envp.push(ptr::null_mut());
    let check = |code: libc::c_int| {
        if code == 0 {
            Ok(())
        } else {
            Err(Error::from_raw_os_error(code))
        }
    };

    struct Actions(libc::posix_spawn_file_actions_t);
    impl Drop for Actions {
        fn drop(&mut self) {
            // SAFETY: initialised in spawn_browser before the guard was built.
            unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
        }
    }
    struct Attributes(libc::posix_spawnattr_t);
    impl Drop for Attributes {
        fn drop(&mut self) {
            // SAFETY: initialised in spawn_browser before the guard was built.
            unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
        }
    }

    // SAFETY: every pointer passed below outlives the call: the action and attribute objects are
    // initialised before their guards exist and destroyed once by them; argv/envp point into
    // CStrings held until after posix_spawnp returns, and both arrays end with a null pointer.
    unsafe {
        let mut actions = std::mem::MaybeUninit::uninit();
        check(libc::posix_spawn_file_actions_init(actions.as_mut_ptr()))?;
        let mut actions = Actions(actions.assume_init());
        let mut attributes = std::mem::MaybeUninit::uninit();
        check(libc::posix_spawnattr_init(attributes.as_mut_ptr()))?;
        let mut attributes = Attributes(attributes.assume_init());

        let null = c"/dev/null";
        check(libc::posix_spawn_file_actions_addopen(
            &mut actions.0,
            0,
            null.as_ptr(),
            libc::O_RDONLY,
            0,
        ))?;
        check(libc::posix_spawn_file_actions_addopen(
            &mut actions.0,
            1,
            null.as_ptr(),
            libc::O_WRONLY,
            0,
        ))?;
        for (source, target) in sources {
            check(libc::posix_spawn_file_actions_adddup2(
                &mut actions.0,
                source,
                target,
            ))?;
        }

        let mut defaults = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        check(libc::sigemptyset(defaults.as_mut_ptr()))?;
        check(libc::sigaddset(defaults.as_mut_ptr(), libc::SIGPIPE))?;
        check(libc::posix_spawnattr_setsigdefault(
            &mut attributes.0,
            defaults.as_ptr(),
        ))?;
        #[allow(unused_mut)]
        let mut flags = libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETPGROUP;
        check(libc::posix_spawnattr_setpgroup(&mut attributes.0, 0))?;
        #[cfg(target_vendor = "apple")]
        {
            flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
        }
        check(libc::posix_spawnattr_setflags(
            &mut attributes.0,
            flags as libc::c_short,
        ))?;

        let mut pid: libc::pid_t = 0;
        // Under the host's spawn lock (goat2_engine_api::spawn_guard): Linux has no
        // POSIX_SPAWN_CLOEXEC_DEFAULT, so a pipe another thread is still marking must not reach Chrome.
        check(goat2_engine_api::spawn_guard::spawn_locked(|| {
            libc::posix_spawnp(
                &mut pid,
                program.as_ptr(),
                &actions.0,
                &attributes.0,
                argv.as_ptr(),
                envp.as_ptr(),
            )
        }))?;
        Ok(BrowserProcess {
            pid,
            reaped: false,
            reaper,
        })
    }
}

/// The one thread that reaps browsers whose handle was dropped before they exited, started on
/// first use (and again if starting it failed before). Pids it receives were SIGKILLed.
#[cfg(unix)]
fn reaper() -> std::io::Result<std::sync::mpsc::Sender<libc::pid_t>> {
    static REAPER: std::sync::Mutex<Option<std::sync::mpsc::Sender<libc::pid_t>>> =
        std::sync::Mutex::new(None);
    let mut reaper = REAPER.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(sender) = reaper.as_ref() {
        return Ok(sender.clone());
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("browser-reaper".into())
        .spawn(move || {
            for pid in receiver {
                wait_blocking(pid);
            }
        })?;
    *reaper = Some(sender.clone());
    Ok(sender)
}

/// Blocking waitpid on our own child, retried only on EINTR.
#[cfg(unix)]
fn wait_blocking(pid: libc::pid_t) {
    let mut status = 0;
    // SAFETY: plain waitpid on a child this process started and has not reaped.
    while unsafe { libc::waitpid(pid, &mut status, 0) } < 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR)
    {}
}

/// A child started by [spawn_browser]. Only this handle reaps it, so the pid cannot be reused
/// while `reaped` is false and signalling it is safe. Dropping it kills an unreaped child and reaps
/// it (on the [reaper] thread if it is not gone at once), like `kill_on_drop`.
#[cfg(unix)]
#[derive(Debug)]
struct BrowserProcess {
    pid: libc::pid_t,
    reaped: bool,
    reaper: std::sync::mpsc::Sender<libc::pid_t>,
}

#[cfg(unix)]
impl BrowserProcess {
    /// Reaps the child if it has exited. An error other than ECHILD leaves it unreaped.
    fn try_reap(&mut self) -> std::io::Result<bool> {
        while !self.reaped {
            let mut status = 0;
            // SAFETY: plain waitpid on our own child; WNOHANG never blocks.
            let result = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if result == self.pid {
                self.reaped = true;
            } else if result == 0 {
                return Ok(false);
            } else {
                let error = std::io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::EINTR) => {}
                    // Reaped elsewhere (SIGCHLD ignored, or a waitpid(-1)): never signal it again.
                    Some(libc::ECHILD) => self.reaped = true,
                    _ => return Err(error),
                }
            }
        }
        Ok(true)
    }

    /// Polls until the child has exited and is reaped, at most `limit`. Returns whether it was.
    async fn wait_for_exit(&mut self, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match self.try_reap() {
                Ok(true) => return true,
                Ok(false) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                _ => return false,
            }
        }
    }

    fn kill(&mut self) {
        if !self.reaped {
            // SAFETY: the child is unreaped (at worst a zombie), so its pid is still ours.
            unsafe { libc::kill(-self.pid, libc::SIGKILL) };
        }
    }
}

#[cfg(unix)]
impl Drop for BrowserProcess {
    fn drop(&mut self) {
        self.kill();
        if matches!(self.try_reap(), Ok(true)) {
            return;
        }
        // A SIGKILLed child exits promptly; wait for it off the async runtime. The reaper thread
        // never ends while REAPER holds a sender, so a failed send means it panicked: then wait
        // here rather than leave a zombie.
        if self.reaper.send(self.pid).is_err() {
            wait_blocking(self.pid);
        }
    }
}

#[cfg(not(unix))]
pub async fn capture_html_screenshot(
    _executable: &Path,
    _html: &str,
    _width: u32,
    _appearance: Appearance,
    _proxy_port: u16,
    _profile_directory: &Path,
    _no_sandbox: bool,
) -> Result<BrowserCapture, BrowserCaptureError> {
    Err(BrowserCaptureError(
        "private browser pipes are unsupported on this platform".into(),
    ))
}

#[cfg(any(unix, test))]
const MAX_CDP_MESSAGE: usize = 64 * 1024 * 1024;
#[cfg(any(unix, test))]
type Reader = BufReader<Box<dyn AsyncRead + Unpin + Send>>;
#[cfg(any(unix, test))]
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

#[cfg(any(unix, test))]
struct Cdp {
    reader: Reader,
    writer: Writer,
    html: String,
    next_id: u64,
    session: String,
    main_frame: String,
    loaded: bool,
    console: Vec<ConsoleMessage>,
    omitted: usize,
    background: HashMap<u64, String>,
}

#[cfg(test)]
async fn capture_with_deadline(
    cdp: &mut Cdp,
    width: u32,
    appearance: Appearance,
    deadline: Duration,
) -> Result<BrowserCapture, BrowserCaptureError> {
    let result = timeout(deadline, cdp.capture(width, appearance))
        .await
        .unwrap_or_else(|_| {
            Err(BrowserCaptureError(
                "the page did not finish loading within 20 seconds".into(),
            ))
        });
    // v1 headlessChrome.ts:383-394: close on every exit, even timeout or CDP failure.
    let _ = timeout(
        Duration::from_secs(2),
        cdp.post("Browser.close", json!({}), false),
    )
    .await;
    result
}

#[cfg(any(unix, test))]
impl Cdp {
    fn new(
        reader: impl AsyncRead + Unpin + Send + 'static,
        writer: impl AsyncWrite + Unpin + Send + 'static,
        html: &str,
    ) -> Self {
        Self {
            reader: BufReader::new(Box::new(reader)),
            writer: Box::new(writer),
            html: html.to_owned(),
            next_id: 0,
            session: String::new(),
            main_frame: String::new(),
            loaded: false,
            console: Vec::new(),
            omitted: 0,
            background: HashMap::new(),
        }
    }

    #[cfg(unix)]
    fn reset(&mut self, html: &str) {
        self.html = html.to_owned();
        self.session.clear();
        self.main_frame.clear();
        self.loaded = false;
        self.console.clear();
        self.omitted = 0;
        self.background.clear();
    }

    async fn post(
        &mut self,
        method: &str,
        params: Value,
        session: bool,
    ) -> Result<u64, BrowserCaptureError> {
        self.next_id += 1;
        let id = self.next_id;
        let mut message = json!({"id": id, "method": method, "params": params});
        if session {
            message["sessionId"] = json!(self.session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|_| BrowserCaptureError("the browser connection failed".into()))?;
        Ok(id)
    }

    async fn command(
        &mut self,
        method: &str,
        params: Value,
        session: bool,
    ) -> Result<Value, BrowserCaptureError> {
        let id = self.post(method, params, session).await?;
        loop {
            if let Some((reply_id, result)) = self.receive().await? {
                if reply_id == id {
                    return result;
                }
                if let Some(method) = self.background.remove(&reply_id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
    }

    async fn receive(
        &mut self,
    ) -> Result<Option<(u64, Result<Value, BrowserCaptureError>)>, BrowserCaptureError> {
        let mut bytes = Vec::new();
        loop {
            let available = self
                .reader
                .fill_buf()
                .await
                .map_err(|_| BrowserCaptureError("the browser connection failed".into()))?;
            if available.is_empty() {
                return Err(BrowserCaptureError("the browser disconnected".into()));
            }
            let end = available.iter().position(|byte| *byte == 0);
            let count = end.unwrap_or(available.len());
            if bytes.len().saturating_add(count) > MAX_CDP_MESSAGE {
                return Err(BrowserCaptureError("browser response too large".into()));
            }
            bytes.extend_from_slice(&available[..count]);
            self.reader.consume(count + usize::from(end.is_some()));
            if end.is_some() {
                break;
            }
        }
        let message: Value = serde_json::from_slice(&bytes)
            .map_err(|_| BrowserCaptureError("invalid browser response".into()))?;
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let result = if message.get("error").is_some() {
                Err(BrowserCaptureError("browser command failed".into()))
            } else {
                Ok(message.get("result").cloned().unwrap_or(Value::Null))
            };
            return Ok(Some((id, result)));
        }
        if message.get("sessionId").and_then(Value::as_str) != Some(self.session.as_str()) {
            return Ok(None);
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = &message["params"];
        match method {
            "Fetch.requestPaused" => {
                let request_id = required_str(params, "requestId")?;
                let url = params
                    .pointer("/request/url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| BrowserCaptureError("invalid paused request".into()))?;
                let action = request_action(
                    url,
                    params.get("resourceType").and_then(Value::as_str),
                    params.get("frameId").and_then(Value::as_str),
                    &self.main_frame,
                );
                let (command, args) = match action {
                    RequestAction::Fulfill => (
                        "Fetch.fulfillRequest",
                        json!({"requestId":request_id,"responseCode":200,"responseHeaders":[{"name":"Content-Type","value":"text/html; charset=utf-8"}],"body":STANDARD.encode(&self.html)}),
                    ),
                    RequestAction::Continue => {
                        ("Fetch.continueRequest", json!({"requestId":request_id}))
                    }
                    RequestAction::Deny => (
                        "Fetch.failRequest",
                        json!({"requestId":request_id,"errorReason":"AccessDenied"}),
                    ),
                };
                let id = self.post(command, args, true).await?;
                self.background.insert(id, command.into());
            }
            "Page.loadEventFired" => self.loaded = true,
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                if frame.get("id").and_then(Value::as_str) == Some(self.main_frame.as_str()) {
                    let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
                    if url != "about:blank" && url.split('#').next() != Some(PAGE_URL) {
                        return Err(BrowserCaptureError(
                            "the main frame left the preview page".into(),
                        ));
                    }
                }
            }
            _ => {
                if let Some(message) = console_message(method, params) {
                    if self.console.len() < MAX_CONSOLE_MESSAGES {
                        self.console.push(message);
                    } else {
                        self.omitted += 1;
                    }
                }
            }
        }
        Ok(None)
    }

    #[cfg(test)]
    async fn capture(
        &mut self,
        width: u32,
        appearance: Appearance,
    ) -> Result<BrowserCapture, BrowserCaptureError> {
        let context = self
            .command("Target.createBrowserContext", json!({}), false)
            .await?;
        let context_id = required_str(&context, "browserContextId")?;
        self.capture_in_context(width, appearance, context_id).await
    }

    async fn capture_in_context(
        &mut self,
        width: u32,
        appearance: Appearance,
        context_id: &str,
    ) -> Result<BrowserCapture, BrowserCaptureError> {
        let target = self
            .command(
                "Target.createTarget",
                json!({"url":"about:blank","browserContextId":context_id}),
                false,
            )
            .await?;
        self.main_frame = required_str(&target, "targetId")?.to_owned();
        let attached = self
            .command(
                "Target.attachToTarget",
                json!({"targetId":self.main_frame,"flatten":true}),
                false,
            )
            .await?;
        self.session = required_str(&attached, "sessionId")?.to_owned();
        for method in ["Page.enable", "Runtime.enable", "Log.enable"] {
            self.command(method, json!({}), true).await?;
        }
        let color = match appearance {
            Appearance::Dark => "dark",
            Appearance::Light => "light",
        };
        self.command(
            "Emulation.setEmulatedMedia",
            json!({"features":[{"name":"prefers-color-scheme","value":color}]}),
            true,
        )
        .await?;
        self.command("Page.addScriptToEvaluateOnNewDocument", json!({"source":"delete window.RTCPeerConnection; delete window.webkitRTCPeerConnection;", "runImmediately":true}), true).await?;
        self.command("Fetch.enable", json!({"patterns":[{"urlPattern":format!("{PAGE_ORIGIN}/*")},{"urlPattern":"file://*"},{"urlPattern":"*","resourceType":"Document"}]}), true).await?;
        self.command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":800,"deviceScaleFactor":1,"mobile":false}),
            true,
        )
        .await?;
        self.loaded = false;
        let nav = self
            .command("Page.navigate", json!({"url":PAGE_URL}), true)
            .await?;
        if nav.get("errorText").is_some() {
            return Err(BrowserCaptureError("the page could not be opened".into()));
        }
        while !self.loaded {
            if let Some((id, result)) = self.receive().await? {
                if let Some(method) = self.background.remove(&id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
        let settled = self
            .command(
                "Runtime.evaluate",
                json!({"expression":SETTLE,"awaitPromise":true}),
                true,
            )
            .await?;
        if settled.get("exceptionDetails").is_some() {
            return Err(BrowserCaptureError("the page could not settle".into()));
        }
        let measure = self
            .command(
                "Runtime.evaluate",
                json!({"expression":MEASURE,"returnByValue":true}),
                true,
            )
            .await?;
        let value = measure
            .pointer("/result/value")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= u32::MAX as f64)
            .ok_or_else(|| BrowserCaptureError("the page height could not be measured".into()))?;
        let content_height = value.ceil() as u32;
        let captured_height = content_height.clamp(1, MAX_CAPTURE_HEIGHT);
        let screenshot = self.command("Page.captureScreenshot", json!({"format":"png","captureBeyondViewport":true,"clip":{"x":0,"y":0,"width":width,"height":captured_height,"scale":1}}), true).await?;
        let png = required_str(&screenshot, "data")?.to_owned();
        while !self.background.is_empty() {
            if let Some((id, result)) = self.receive().await? {
                if let Some(method) = self.background.remove(&id) {
                    result.map_err(|_| BrowserCaptureError(format!("{method} failed")))?;
                } else {
                    return Err(BrowserCaptureError("unexpected browser response".into()));
                }
            }
        }
        let console_message_count = self.console.len() + self.omitted;
        Ok(BrowserCapture {
            png,
            content_height,
            captured_height,
            console_messages: std::mem::take(&mut self.console),
            console_message_count,
        })
    }
}

#[cfg(any(unix, test))]
fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str, BrowserCaptureError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BrowserCaptureError(format!("invalid browser response: {key}")))
}

#[cfg(any(unix, test))]
#[derive(Debug, PartialEq, Eq)]
enum RequestAction {
    Fulfill,
    Continue,
    Deny,
}

#[cfg(any(unix, test))]
fn request_action(
    url: &str,
    resource: Option<&str>,
    frame: Option<&str>,
    main: &str,
) -> RequestAction {
    let url = url.split('#').next().unwrap_or(url);
    if url == PAGE_URL {
        return RequestAction::Fulfill;
    }
    if url.to_ascii_lowercase().starts_with("file:") {
        return RequestAction::Deny;
    }
    if resource == Some("Document")
        && frame.is_some()
        && frame != Some(main)
        && !url.starts_with(&format!("{PAGE_ORIGIN}/"))
    {
        RequestAction::Continue
    } else {
        RequestAction::Deny
    }
}

#[cfg(any(unix, test))]
fn clip_text(text: &str) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, ch) in text.char_indices() {
        if units + ch.len_utf16() > MAX_CONSOLE_TEXT_UNITS {
            return format!("{}…", &text[..end]);
        }
        units += ch.len_utf16();
        end = i + ch.len_utf8();
    }
    text.to_owned()
}

#[cfg(any(unix, test))]
fn console_message(method: &str, params: &Value) -> Option<ConsoleMessage> {
    let (level, text) = match method {
        "Runtime.consoleAPICalled" => {
            let level = match params.get("type")?.as_str()? {
                "log" | "debug" | "dir" | "dirxml" | "table" | "trace" => "log",
                "info" => "info",
                "warning" => "warning",
                "error" | "assert" => "error",
                _ => return None,
            };
            let text = params
                .get("args")?
                .as_array()?
                .iter()
                .map(|arg| {
                    if let Some(s) = arg.get("value").and_then(Value::as_str) {
                        s.to_owned()
                    } else if let Some(s) = arg.get("description").and_then(Value::as_str) {
                        s.to_owned()
                    } else if let Some(value) = arg.get("value") {
                        value.to_string()
                    } else {
                        arg.get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            (level, text)
        }
        "Runtime.exceptionThrown" => {
            let details = params.get("exceptionDetails")?;
            (
                "error",
                details
                    .pointer("/exception/description")
                    .and_then(Value::as_str)
                    .or_else(|| details.get("text").and_then(Value::as_str))?
                    .to_owned(),
            )
        }
        "Log.entryAdded" => {
            let entry = params.get("entry")?;
            let level = entry.get("level")?.as_str()?;
            if level != "warning" && level != "error" {
                return None;
            }
            let mut text = entry.get("text")?.as_str()?.to_owned();
            if let Some(url) = entry.get("url").and_then(Value::as_str) {
                text.push(' ');
                text.push_str(url);
            }
            (level, text)
        }
        _ => return None,
    };
    Some(ConsoleMessage {
        level: level.into(),
        text: clip_text(&text.replace(PAGE_URL, "page.html")),
    })
}

#[cfg(test)]
#[path = "browser_capture_tests.rs"]
mod tests;

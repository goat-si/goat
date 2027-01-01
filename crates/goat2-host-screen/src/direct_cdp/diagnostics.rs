//! Why a browser did not start: read from what it wrote to stderr and from what this host allows. Nothing here uses the
//! network, and no text holds browser output or a path of its files.

use super::process::{self, BrowserProcess, LaunchError, LaunchSpec};
use super::stability::WsInstanceGuard;
use goat2_host_kit::chromium::SandboxProblem;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tokio::time::Instant;

/// How much of the end of a browser's stderr is read. A crash prints its reason before a long stack.
const SAID: usize = 16 * 1024;

/// Adds a line to the end of what a browser said.
pub(super) fn remember(said: &mut String, line: &str) {
    said.push_str(line);
    said.push('\n');
    let cut = said.len().saturating_sub(SAID);
    let cut = (cut..).find(|at| said.is_char_boundary(*at)).unwrap_or(0);
    said.drain(..cut);
}

/// Why a browser ended before it was ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchProblem {
    Root,
    AppArmor,
    NoUserNamespaces,
    MissingLibraries,
}

impl LaunchProblem {
    pub(super) fn find(stderr: &str, root: bool, apparmor: bool) -> Option<Self> {
        if stderr.contains("error while loading shared libraries") {
            return Some(Self::MissingLibraries);
        }
        Some(match SandboxProblem::find(stderr, root)? {
            SandboxProblem::Root => Self::Root,
            SandboxProblem::Blocked if apparmor => Self::AppArmor,
            SandboxProblem::Blocked => Self::NoUserNamespaces,
        })
    }

    /// The word a tab request is refused with, and what a person can do about it.
    pub(crate) const fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Root => ("browser_refuses_root", SandboxProblem::Root.help()),
            Self::AppArmor => (
                "browser_blocked_by_apparmor",
                SandboxProblem::Blocked.help(),
            ),
            Self::NoUserNamespaces => (
                "browser_sandbox_unavailable",
                "This host gives Chrome no user namespaces for its sandbox, as in many containers. Ask the person to allow unprivileged user namespaces, or to set GOAT2_BROWSER_HELPER_SANDBOX=0 for GOAT and restart it, which turns Chrome's sandbox off.",
            ),
            Self::MissingLibraries => (
                "browser_needs_libraries",
                "The browser needs system libraries that this host does not have. Ask the person to run `goat2-host browser status` there, which names them and the packages to install.",
            ),
        }
    }

    /// The next step for a refusal with this reason.
    pub(crate) fn step(reason: &str) -> Option<&'static str> {
        use LaunchProblem::*;
        let mut all = [Root, AppArmor, NoUserNamespaces, MissingLibraries].into_iter();
        all.find(|problem| problem.words().0 == reason)
            .map(|problem| problem.words().1)
    }
}

/// Finds out why the browser that said this ended.
pub(super) async fn diagnose(
    said: &str,
    executable: &Path,
    deadline: Instant,
) -> Option<LaunchProblem> {
    #[cfg(unix)]
    // SAFETY: reads this process's user id.
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    let rule = std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    let problem = LaunchProblem::find(said, root, rule.is_ok_and(|on| on.trim() == "1"))?;
    if problem == LaunchProblem::MissingLibraries {
        let missing = missing_libraries(executable, deadline).await.join(", ");
        tracing::warn!(missing, "direct CDP: the browser lacks system libraries");
    }
    Some(problem)
}

/// The libraries that a program needs and this Linux host does not have. None where there is no ldd.
async fn missing_libraries(executable: &Path, deadline: Instant) -> Vec<String> {
    use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, tokio_output_in_tree};
    let mut command = tokio::process::Command::new("/usr/bin/ldd");
    command.no_console_window();
    command
        .arg(goat2_host_kit::chromium::absolute(executable))
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let limit = deadline.min(Instant::now() + std::time::Duration::from_secs(5));
    match tokio::time::timeout_at(limit, tokio_output_in_tree(&mut command)).await {
        Ok(Ok(output)) => not_found(&String::from_utf8_lossy(&output.stdout)),
        _ => Vec::new(),
    }
}

/// The library names that ldd did not find.
pub(super) fn not_found(ldd: &str) -> Vec<String> {
    let is_library = |name: &&str| {
        name.starts_with("lib")
            && name.contains(".so")
            && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    };
    let names: BTreeSet<_> = ldd
        .lines()
        .filter_map(|line| line.trim().strip_suffix("=> not found"))
        .map(str::trim)
        .filter(is_library)
        .collect();
    names.into_iter().map(str::to_owned).collect()
}

/// The start of each library's name that Chrome links, and its package on Debian and Ubuntu. A star marks the packages
/// that Debian 13 and Ubuntu 24.04 renamed for 64-bit time.
const PACKAGES: &str = "libX11. libx11-6,libXcomposite. libxcomposite1,libXdamage. libxdamage1,\
    libXext. libxext6,libXfixes. libxfixes3,libXrandr. libxrandr2,libasound. libasound2*,\
    libatk-1. libatk1.0-0*,libatk-bridge-2. libatk-bridge2.0-0*,libatspi. libatspi2.0-0*,\
    libcairo. libcairo2,libcups. libcups2*,libdbus-1. libdbus-1-3,libexpat. libexpat1,\
    libgbm. libgbm1,libgio-2. libglib2.0-0*,libglib-2. libglib2.0-0*,libgobject-2. libglib2.0-0*,\
    libnspr4. libnspr4,libnss libnss3,libpango-1. libpango-1.0-0,libsmime3. libnss3,\
    libudev. libudev1,libxcb. libxcb1,libxkbcommon. libxkbcommon0";

/// Names the missing libraries, and their packages where the host installs Debian packages.
pub(super) fn library_help(missing: &[String], dpkg: &Path) -> String {
    if missing.is_empty() {
        return "The browser needs a library that this host does not have, and ldd could not name it.".to_owned();
    }
    let mut help = format!(
        "The browser needs libraries that this host does not have: {}.",
        missing.join(", ")
    );
    let Ok(installed) = std::fs::read_dir(dpkg) else {
        return help;
    };
    // The names of the installed packages tell which of the two names this release uses.
    let t64 =
        (installed.flatten()).any(|entry| entry.file_name().to_string_lossy().contains("t64"));
    let packages: BTreeSet<String> = PACKAGES
        .split(',')
        .filter_map(|entry| entry.split_once(' '))
        .filter(|(library, _)| missing.iter().any(|name| name.starts_with(library)))
        .map(|(_, package)| package.replace('*', if t64 { "t64" } else { "" }))
        .collect();
    if !packages.is_empty() {
        help += &format!(
            " Install them with: sudo apt-get install {}",
            Vec::from_iter(packages).join(" ")
        );
    }
    help
}

/// Starts a browser once as an agent tab would and ends it. The error says what a person can do.
pub async fn start_check(executable: &Path) -> Result<(), String> {
    let spec = LaunchSpec {
        executable: executable.to_path_buf(),
        proxy_url: "socks5://127.0.0.1:1".to_owned(),
        by_pipe: process::wants_pipe(),
        sandbox: !process::sandbox_disabled(&|key| std::env::var_os(key)),
        language: None,
        profile_mode: process::ProfileMode::Ephemeral,
        virtual_screen: false,
        #[cfg(target_os = "linux")]
        xvfb_path: None,
    };
    let deadline = Instant::now() + process::STARTUP_TIMEOUT;
    match BrowserProcess::launch_guarded(&spec, deadline, WsInstanceGuard::new()).await {
        Ok((browser, ..)) => {
            browser.shutdown().await;
            Ok(())
        }
        Err(LaunchError::Exited(Some(LaunchProblem::MissingLibraries))) => {
            let missing = missing_libraries(executable, deadline).await;
            Err(library_help(&missing, Path::new("/var/lib/dpkg/info")))
        }
        Err(LaunchError::Exited(Some(problem))) => Err(problem.words().1.to_owned()),
        Err(error) => Err(format!("The browser did not start: {error}.")),
    }
}

/// The browser that agent tabs use on this host, if there is one.
pub fn browser_in_use(data_dir: &Path) -> Option<PathBuf> {
    let config = crate::screen::headless_browser::HeadlessBrowserConfig::for_host(data_dir)?;
    process::resolve_browser(
        config.executable_path.as_deref(),
        config.chrome_headless_shell_dir.as_deref(),
    )
}

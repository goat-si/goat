//! Opening a provider's sign-in page for the person: in Aside, or in this machine's browser. Only an address on the
//! provider's own hosts is opened (validate_auth_url, the check the provider.login tool makes).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use goat2_engine_api::spawn_guard::spawn_locked;
use goat2_host_ports::mcp::provider_lifecycle::{build_aside_repl_stdin, validate_auth_url};

use crate::cli::args::SignInHandoff;

/// How long Aside may take to show the page, as in the provider.login tool.
const ASIDE_TIMEOUT: Duration = Duration::from_secs(15);
/// An opener that still runs then is the browser itself, started by it.
const BROWSER_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens url, or says in one sentence why it did not.
pub(super) async fn open(
    handoff: SignInHandoff,
    driver: &str,
    url: &str,
    is_remote: bool,
) -> Result<(), String> {
    let page = validate_auth_url(driver, url, is_remote)
        .map_err(|why| format!("GOAT does not open this address by itself: {why}."))?;
    match handoff {
        SignInHandoff::Aside => {
            let program = find_aside().ok_or("Aside is not installed on this machine.")?;
            let script = build_aside_repl_stdin(&page.full_url).map_err(str::to_owned)?;
            aside(&program, &script).await
        }
        SignInHandoff::Browser => browser(&page.full_url).await,
    }
}

/// Aside's command, where the provider.login tool looks for it: ~/.local/bin, then PATH.
fn find_aside() -> Option<PathBuf> {
    let name = if cfg!(windows) { "aside.exe" } else { "aside" };
    let own = goat2_engine_api::home::home_dir().map(|home| home.join(".local").join("bin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    own.into_iter()
        .chain(goat2_engine_api::path_env::split_paths(&path))
        .map(|dir| dir.join(name))
        .find(|program| is_program(program))
}

fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// A program that never gets this host's runtime variables, and that Ctrl-C at the terminal does not reach.
fn detached(program: &Path, args: &[&str]) -> tokio::process::Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
    let mut command = Command::new(program);
    command.no_console_window();
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    tokio::process::Command::from(command)
}

/// The address goes to Aside on standard input, so it is in no process list.
async fn aside(program: &Path, script: &str) -> Result<(), String> {
    use tokio::io::AsyncWriteExt as _;
    let mut command = detached(program, &["repl", "--file", "-"]);
    command.stdin(Stdio::piped()).kill_on_drop(true);
    let mut child =
        spawn_locked(|| command.spawn()).map_err(|_| "Aside could not be started.".to_owned())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes()).await;
        let _ = stdin.shutdown().await;
    }
    match tokio::time::timeout(ASIDE_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err("Aside did not open the sign-in page.".to_owned()),
        Err(_) => Err("Aside did not answer in time.".to_owned()),
    }
}

/// This system's program that opens an address in the person's browser, with the arguments before the address.
#[cfg(target_os = "macos")]
fn opener() -> Result<(&'static str, &'static [&'static str]), String> {
    Ok(("open", &[]))
}

#[cfg(windows)]
fn opener() -> Result<(&'static str, &'static [&'static str]), String> {
    Ok(("rundll32", &["url.dll,FileProtocolHandler"]))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn opener() -> Result<(&'static str, &'static [&'static str]), String> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err("There is no desktop here to open a browser on.".to_owned());
    }
    Ok(("xdg-open", &[]))
}

async fn browser(url: &str) -> Result<(), String> {
    let (program, args) = opener()?;
    let mut command = detached(Path::new(program), &[args, &[url]].concat());
    command.stdin(Stdio::null());
    let failed = || "The browser could not be opened.".to_owned();
    let mut child = spawn_locked(|| command.spawn()).map_err(|_| failed())?;
    match tokio::time::timeout(BROWSER_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err(failed()),
        // The browser itself, started by its opener.
        Err(_) => Ok(()),
    }
}

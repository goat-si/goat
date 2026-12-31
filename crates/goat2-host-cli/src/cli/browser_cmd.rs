//! `goat2-host browser <status|install|update|remove>`: GOAT's own browser on this computer.
//!
//! Exit codes: 0 done, 1 it failed or the browser does not start, 2 wrong arguments.

use std::path::{Path, PathBuf};

use goat2_host_assets::html_render::browser_install;
use goat2_host_kit::chromium::{PINNED_VERSION, managed_chrome_enabled};
use goat2_host_screen::direct_cdp::diagnostics::{browser_in_use, start_check};

use super::{EXIT_ERROR, EXIT_OK};

pub const HOST_SUBCOMMAND: &str = "browser";
const USAGE: &str = "usage: goat2-host browser <status|install|update|remove> [--data-dir <dir>]";

fn parse(args: &[String]) -> Result<(&str, Option<PathBuf>), String> {
    let (mut action, mut data_dir) = (None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--data-dir" => {
                let dir = rest
                    .next()
                    .filter(|dir| !dir.is_empty() && !dir.starts_with("--"));
                data_dir = Some(PathBuf::from(dir.ok_or("--data-dir needs a value")?));
            }
            known @ ("status" | "install" | "update" | "remove") if action.is_none() => {
                action = Some(known);
            }
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    Ok((action.ok_or("say what to do")?, data_dir))
}

/// Runs the command in this process and prints its result.
pub fn run_in_host(args: &[String]) -> i32 {
    let (action, data_dir) = match parse(args) {
        Ok(request) => request,
        Err(e) => {
            eprintln!("goat2-host {HOST_SUBCOMMAND}: {e}\n{USAGE}");
            return 2;
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let result = runtime.map_err(|e| e.to_string()).and_then(|runtime| {
        let data_dir = crate::config::resolve_data_dir(data_dir)?;
        let result = runtime.block_on(async {
            let work = async {
                match action {
                    "status" => status(&data_dir).await,
                    "remove" => remove(&data_dir, false).await,
                    _ => install(&data_dir, action == "update").await,
                }
            };
            tokio::select! {
                result = work => return result,
                () = stopped() => {}
            }
            // The browser is gone with the work. A thread still deletes its profile folder.
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            Err("Stopped.".to_owned())
        });
        // This process ends now. Dropping the runtime would wait for an install that still unpacks.
        std::mem::forget(runtime);
        result
    });
    match result {
        Ok(text) => {
            println!("{text}");
            EXIT_OK
        }
        Err(text) => {
            eprintln!("{text}");
            EXIT_ERROR
        }
    }
}

/// Waits until somebody asks this command to stop.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn status(data_dir: &Path) -> Result<String, String> {
    let off =
        [" (turned off by GOAT2_MANAGED_CHROME=0)", ""][usize::from(managed_chrome_enabled())];
    let mut text = format!("GOAT installs: Chrome for Testing {PINNED_VERSION}{off}");
    for path in browser_install::installed(data_dir)? {
        text += &format!("\nInstalled: {}", path.display());
    }
    let Some(browser) = browser_in_use(data_dir) else {
        return Err(
            text + "\nAgent tabs have no browser on this computer. If GOAT2_BROWSER_HELPER or GOAT2_BROWSER_HELPER_EXECUTABLE is set, check it first. Otherwise run `goat2-host browser install`, or install Google Chrome or Chromium."
        );
    };
    text += &format!("\nAgent tabs use: {}", browser.display());
    match start_check(&browser).await {
        Ok(()) => Ok(text + "\nIt starts."),
        Err(problem) => Err(format!("{text}\n{problem}")),
    }
}

/// Installs the browser and starts it once. An earlier host's shell goes only when the new browser starts here.
async fn install(data_dir: &Path, update: bool) -> Result<String, String> {
    eprintln!("Chrome for Testing {PINNED_VERSION} is about 200 MB if it has to be downloaded.");
    let dir = data_dir.to_path_buf();
    let install = tokio::spawn(async move { browser_install::install_now(&dir, update).await });
    let browser = install.await.map_err(|e| e.to_string())??;
    let mut text = format!("Installed: {}", browser.display());
    if let Err(problem) = start_check(&browser).await {
        text += &format!("\nIt does not start on this computer yet. {problem}");
        if let Some(other) = browser_in_use(data_dir).filter(|other| *other != browser) {
            text += &format!(
                "\nUntil then agent tabs go on using {}. Run this command again afterwards.",
                other.display()
            );
        }
        return Err(text);
    }
    if update {
        let removed = remove(data_dir, true).await;
        removed.map_err(|kept| format!("{text}\n{kept}"))?;
    }
    Ok(text)
}

async fn remove(data_dir: &Path, only_shells: bool) -> Result<String, String> {
    let in_use = browser_install::remove(data_dir, only_shells).await?;
    if in_use.is_empty() {
        return Ok("GOAT has no browser of its own on this computer now.".to_owned());
    }
    let folders: Vec<_> = in_use
        .iter()
        .map(|folder| folder.to_string_lossy())
        .collect();
    Err(format!(
        "Not removed: {}. A browser may still run from there, so close GOAT's tabs and run this command again.",
        folders.join(", ")
    ))
}

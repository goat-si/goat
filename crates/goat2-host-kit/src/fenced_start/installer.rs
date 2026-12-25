//! What surrounds an installer, which runs without the fence and writes a program that GOAT trusts afterwards.
//!
//! Agents can write to most folders of `PATH`, and to the settings of npm, bun and curl in the home folder. Those name the
//! server that packages come from, and the shell that runs their scripts. So an installer looks for other programs only where
//! agents can put nothing, and reads none of these settings.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::active;
use goat2_engine_api::vault_fence::program::unchangeable_path;

/// How to start the shell that runs an installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// The folders in which agents can put nothing. For the shell itself.
    pub path: OsString,
    /// The first lines of its script. They set `PATH` again, with the folders of `programs` at the end.
    pub lines: String,
}

/// None without a fence that holds agents back. It reads files.
///
/// `programs` are what the installer needs from elsewhere, such as npm. One that agents could have changed is left out. `work` is
/// an empty folder of this install, as a word of the shell.
pub fn installer(programs: &[&Path], work: Option<&str>) -> Option<Installer> {
    let fence = active()?;
    let path = unchangeable_path()?;
    let mut folders = path.to_string_lossy().into_owned();
    for program in programs {
        // The first of its name on PATH, as it was found when the fence went on.
        let Ok(Some(start)) = fence.unfenced_start(program, &[]) else {
            continue;
        };
        let script = (start.args.first()).map_or(start.program.clone(), PathBuf::from);
        for file in [&start.program, &script] {
            if let Some(folder) = file.parent().and_then(Path::to_str) {
                folders = format!("{folders}:{folder}");
            }
        }
    }
    let mut lines = format!("PATH={}\nexport PATH\n", quoted(&folders));
    lines.push_str(
        "NPM_CONFIG_USERCONFIG=/dev/null\nNPM_CONFIG_GLOBALCONFIG=/dev/null\nNPM_CONFIG_SCRIPT_SHELL=/bin/sh\n\
         export NPM_CONFIG_USERCONFIG NPM_CONFIG_GLOBALCONFIG NPM_CONFIG_SCRIPT_SHELL\n",
    );
    if let Some(prefix) = npm_prefix(goat2_engine_api::home::home_dir().as_deref()) {
        lines.push_str(&format!(
            "NPM_CONFIG_PREFIX={}\nexport NPM_CONFIG_PREFIX\n",
            quoted(&prefix)
        ));
    }
    if let Some(work) = work {
        lines.push_str(&format!(
            "NPM_CONFIG_CACHE={work}/npm-cache\nBUN_INSTALL_CACHE_DIR={work}/bun-cache\nCURL_HOME={work}\n\
             export NPM_CONFIG_CACHE BUN_INSTALL_CACHE_DIR CURL_HOME\n: > {work}/.curlrc\n"
        ));
    }
    Some(Installer { path, lines })
}

/// One word of a POSIX shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Where the person's own settings of npm say that global packages go. Nothing else of them counts.
fn npm_prefix(home: Option<&Path>) -> Option<String> {
    let home = home?.to_str()?;
    let text = std::fs::read_to_string(Path::new(home).join(".npmrc")).ok()?;
    let mut settings = text.lines().filter_map(|line| line.split_once('='));
    let (_, value) = settings.rfind(|(key, _)| key.trim() == "prefix")?;
    let value = value.trim().trim_matches(['"', '\'']);
    let value = match value.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None => value.replace("${HOME}", home),
    };
    Path::new(&value).is_absolute().then_some(value)
}

#[cfg(all(test, unix))]
#[path = "installer_tests.rs"]
mod tests;

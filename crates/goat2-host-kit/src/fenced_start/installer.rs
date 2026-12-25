//! What surrounds an installer, which runs without the fence and writes a program that GOAT trusts afterwards.
//!
//! Agents can write to most folders of `PATH`, and to the settings of npm, bun and curl in the home folder. Those name the
//! server that packages come from, and the shell that runs their scripts. So an installer looks for other programs only where
//! agents can put nothing, and reads none of these settings.

use std::ffi::OsString;
use std::path::Path;

use goat2_engine_api::vault_fence::active;
use goat2_engine_api::vault_fence::program::unchangeable_path;

/// How to start the shell that runs an installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// The folders in which agents can put nothing. For the shell itself.
    pub path: OsString,
    /// The first lines of its script. They set `PATH` again, with `programs` before those folders.
    pub lines: String,
}

/// None without a fence that holds agents back. It reads files.
///
/// `programs` are what the installer needs from elsewhere, such as npm. Each of them, and the interpreter of a script, gets a
/// small script of its name in `work`. Its own folder is not on `PATH`, because agents can put other programs beside it. One that
/// agents could have changed is left out. `work` is an empty folder of this install, as a word of the shell. Without it there are
/// no programs.
pub fn installer(programs: &[&Path], work: Option<&str>) -> Option<Installer> {
    let fence = active()?;
    let path = unchangeable_path()?;
    let folders = quoted(&path.to_string_lossy());
    let mut lines = format!("PATH={folders}\nexport PATH\n");
    if let Some(work) = work {
        lines.push_str(&format!("mkdir -p {work}/bin || exit 1\n"));
        for program in programs {
            let Ok(Some(start)) = fence.unfenced_start(program, &[]) else {
                continue;
            };
            let mut words = vec![start.program.clone().into_os_string()];
            words.extend(start.args.iter().cloned());
            // A script has its interpreter in front.
            let interpreter = (words.len() > 1).then(|| (start.program.as_path(), &words[..1]));
            let all = [Some((*program, &words[..])), interpreter];
            for (name, words) in all.into_iter().flatten() {
                // Without it the install stops at a missing program.
                lines.push_str(&starter(work, name, words).unwrap_or_default());
            }
        }
        lines.push_str(&format!("PATH={work}/bin:{folders}\n"));
    }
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
        // npm puts node_modules/.bin of every folder above a package before PATH for its scripts, and agents can write there.
        let text = format!("PATH=\"${{0%/*}}\":{folders}\nexport PATH\nexec /bin/sh \"$@\"");
        lines.push_str(&script_file(work, "'goat-npm-shell'", &text));
        lines.push_str(&format!(
            "NPM_CONFIG_SCRIPT_SHELL={work}/bin/goat-npm-shell\n"
        ));
        lines.push_str(&format!(
            "NPM_CONFIG_CACHE={work}/npm-cache\nBUN_INSTALL_CACHE_DIR={work}/bun-cache\nCURL_HOME={work}\n\
             export NPM_CONFIG_CACHE BUN_INSTALL_CACHE_DIR CURL_HOME\n: > {work}/.curlrc\n"
        ));
    }
    Some(Installer { path, lines })
}

/// Lines that write a script with the file name of `name`, which starts `words`.
fn starter(work: &str, name: &Path, words: &[OsString]) -> Option<String> {
    let name = quoted(name.file_name()?.to_str()?);
    let words: Option<Vec<String>> = (words.iter())
        .map(|word| word.to_str().map(quoted))
        .collect();
    let text = format!("exec {} \"$@\"", words?.join(" "));
    Some(script_file(work, &name, &text))
}

/// The line that writes a script for the shell. `name` is one word already.
fn script_file(work: &str, name: &str, text: &str) -> String {
    let text = quoted(text);
    format!(
        "printf '%s\\n' '#!/bin/sh' {text} > {work}/bin/{name} && chmod 700 {work}/bin/{name} || exit 1\n"
    )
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

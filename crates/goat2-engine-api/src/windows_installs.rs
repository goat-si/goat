//! Official per-user Windows installs of the CLIs GOAT starts by a bare name.
//!
//! Each vendor installer below writes a native `.exe` to a fixed folder under the user's profile
//! and adds that folder to the user PATH (Devin Desktop adds only `devin-desktop`). A GUI host
//! started before the install keeps its old PATH, so a CLI the person had just installed read as
//! not installed. After a PATH miss GOAT looks at exactly these files: no folder is listed, no
//! script or shell is run, nothing is launched, and a root variable that is unset, empty or not
//! absolute is skipped. A path the person set is never replaced; a moved install (`GROK_BIN_DIR`,
//! `GROK_HOME`, `OMO_INSTALL_DIR`) is on PATH or set as the binary path. Sources, read 2026-12-08:
//!
//! - `agy`: `https://antigravity.google/cli/install.ps1`: `$TARGET_DIR = Join-Path
//!   $env:LOCALAPPDATA "agy\bin"`, `$binaryPath = Join-Path $TARGET_DIR "agy.exe"` (#4456).
//! - `codex`: OpenAI's standalone installer `https://chatgpt.com/codex/install.ps1` (the Codex
//!   README): `$defaultVisibleBinDir = Join-Path $env:LOCALAPPDATA "Programs\OpenAI\Codex\bin"`, a
//!   junction to the current release's `bin` holding `codex.exe` (`CODEX_INSTALL_DIR` moves it).
//! - `devin`: the Devin CLI installer `https://static.devin.ai/cli/install.ps1`
//!   (`cli.devin.ai/install.ps1`): `$EntryExe` = `%LOCALAPPDATA%\devin\cli\bin\devin.exe`, a copy
//!   of the versioned binary; then the CLI Devin Desktop carries in its Windsurf extension (#4456).
//! - `grok`: `https://x.ai/cli/install.ps1` and the unified build's
//!   `https://x.ai/cli/unified/install.ps1` (docs.grok.com/build/overview) both install
//!   `%USERPROFILE%\.grok\bin\grok.exe`.
//! - `omo`: `https://get.omo.dev/install.ps1` (omo.dev/docs/install): `$dir = Join-Path $HOME
//!   '.local\bin'`, `$exe = Join-Path $dir 'omo.exe'`; PowerShell's `$HOME` is `%USERPROFILE%`.
//!
//! Pure logic over injected lookups, so the tests run on every OS.

use std::path::{Path, PathBuf};

/// The bare name, the variable naming the folder the installer writes under, and the native
/// executable below it, in the order they are tried.
const INSTALLED_CLIS: &[(&str, &str, &[&str])] = &[
    ("agy", "LOCALAPPDATA", &["agy", "bin", "agy.exe"]),
    (
        "codex",
        "LOCALAPPDATA",
        &["Programs", "OpenAI", "Codex", "bin", "codex.exe"],
    ),
    (
        "devin",
        "LOCALAPPDATA",
        &["devin", "cli", "bin", "devin.exe"],
    ),
    (
        "devin",
        "LOCALAPPDATA",
        &[
            "Programs",
            "Devin",
            "resources",
            "app",
            "extensions",
            "windsurf",
            "devin",
            "bin",
            "devin.exe",
        ],
    ),
    ("grok", "USERPROFILE", &[".grok", "bin", "grok.exe"]),
    ("omo", "USERPROFILE", &[".local", "bin", "omo.exe"]),
];

/// The first official install of the bare name `command` (any case) for which `is_cli` holds.
/// `variable` reads the environment (case-insensitively on Windows); its value must be an
/// absolute path.
pub fn installed_cli(
    command: &str,
    variable: &dyn Fn(&str) -> Option<String>,
    is_cli: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    INSTALLED_CLIS
        .iter()
        .filter(|(name, _, _)| command.eq_ignore_ascii_case(name))
        .find_map(|(_, root, below)| {
            let root = PathBuf::from(variable(root)?);
            if !root.is_absolute() {
                return None;
            }
            let cli = below.iter().fold(root, |path, part| path.join(part));
            is_cli(&cli).then_some(cli)
        })
}

/// What a Windows launch of `program` starts instead of std's own search: [installed_cli] for a bare
/// name (no folder, drive or extension) that has no hit at all on `path` with any `pathext`
/// extension (Windows' default list when none is well formed). None leaves the launch as it was:
/// a PATH hit, the npm shim follower's or std's to start, a path, and every other name.
pub fn launch_fallback(
    program: &Path,
    path: Option<&str>,
    pathext: Option<&str>,
    variable: &dyn Fn(&str) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = program.to_str()?;
    if name.is_empty() || name.contains(['/', '\\', ':', '.']) {
        return None;
    }
    let extensions = path_extensions(pathext);
    let on_path = crate::path_env::split_windows(path.unwrap_or_default())
        .iter()
        .map(|entry| entry.trim())
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            extensions
                .iter()
                .any(|ext| is_file(&Path::new(entry).join(format!("{name}{ext}"))))
        });
    if on_path {
        return None;
    }
    installed_cli(name, variable, is_file)
}

/// PATHEXT's well-formed entries (a dot and 1-8 letters or digits); none is Windows' default.
fn path_extensions(pathext: Option<&str>) -> Vec<String> {
    let mut parsed: Vec<String> = Vec::new();
    for entry in pathext.unwrap_or_default().split(';') {
        let entry = entry.trim();
        let well_formed = entry.strip_prefix('.').is_some_and(|rest| {
            (1..=8).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        let ext = entry.to_ascii_lowercase();
        if well_formed && !parsed.contains(&ext) {
            parsed.push(ext);
        }
    }
    if parsed.is_empty() {
        [".com", ".exe", ".bat", ".cmd"].map(String::from).to_vec()
    } else {
        parsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Machine {
        dir: tempfile::TempDir,
    }

    impl Machine {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
            }
        }
        fn profile(&self) -> PathBuf {
            self.dir.path().join("User Profile")
        }
        fn local(&self) -> PathBuf {
            self.profile().join("AppData").join("Local")
        }
        fn bin(&self) -> PathBuf {
            self.dir.path().join("bin")
        }
        fn place(&self, path: &Path) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        fn variables(&self) -> BTreeMap<String, String> {
            BTreeMap::from([
                ("USERPROFILE".into(), self.profile().display().to_string()),
                ("LOCALAPPDATA".into(), self.local().display().to_string()),
            ])
        }
        fn find(&self, command: &str) -> Option<PathBuf> {
            let vars = self.variables();
            installed_cli(command, &|name| vars.get(name).cloned(), &|p| p.is_file())
        }
        fn launch(&self, program: &str, pathext: Option<&str>) -> Option<PathBuf> {
            let vars = self.variables();
            let path = self.bin().display().to_string();
            launch_fallback(
                Path::new(program),
                Some(&path),
                pathext,
                &|name| vars.get(name).cloned(),
                &|p| p.is_file(),
            )
        }
    }

    #[test]
    fn each_official_install_is_found_at_its_fixed_place_only() {
        let machine = Machine::new();
        let installs = [
            ("agy", machine.local().join("agy/bin/agy.exe")),
            (
                "codex",
                machine.local().join("Programs/OpenAI/Codex/bin/codex.exe"),
            ),
            ("devin", machine.local().join("devin/cli/bin/devin.exe")),
            ("grok", machine.profile().join(".grok/bin/grok.exe")),
            ("omo", machine.profile().join(".local/bin/omo.exe")),
        ];
        for (name, exe) in &installs {
            assert_eq!(machine.find(name), None, "{name} before its install");
            // A script beside the native place is never taken.
            machine.place(&exe.with_extension("cmd"));
            assert_eq!(machine.find(name), None, "{name} script only");
            machine.place(exe);
            assert_eq!(machine.find(name).as_ref(), Some(exe));
            assert_eq!(machine.find(&name.to_uppercase()).as_ref(), Some(exe));
        }
        // Only the listed names: another CLI in the same folders is not looked for.
        machine.place(&machine.profile().join(".local/bin/claude-other.exe"));
        assert_eq!(machine.find("claude-other"), None);
        assert_eq!(machine.find("pi"), None);
    }

    #[test]
    fn devin_prefers_its_cli_installer_over_the_desktop_copy() {
        let machine = Machine::new();
        let desktop = machine
            .local()
            .join("Programs/Devin/resources/app/extensions/windsurf/devin/bin/devin.exe");
        let cli = machine.local().join("devin/cli/bin/devin.exe");
        machine.place(&desktop);
        assert_eq!(machine.find("devin"), Some(desktop.clone()));
        machine.place(&cli);
        assert_eq!(machine.find("devin"), Some(cli));
    }

    #[test]
    fn an_unset_empty_or_relative_root_is_skipped() {
        let machine = Machine::new();
        machine.place(&machine.profile().join(".grok/bin/grok.exe"));
        let exe_anywhere = |_: &Path| true;
        for root in [None, Some(""), Some("User Profile"), Some(".")] {
            let variable = |_: &str| root.map(str::to_owned);
            assert_eq!(
                installed_cli("grok", &variable, &exe_anywhere),
                None,
                "{root:?}"
            );
        }
    }

    #[test]
    fn a_launch_takes_the_install_only_for_a_bare_name_path_misses() {
        let machine = Machine::new();
        let omo = machine.profile().join(".local/bin/omo.exe");
        std::fs::create_dir_all(machine.bin()).unwrap();
        assert_eq!(machine.launch("omo", None), None, "not installed");
        machine.place(&omo);
        assert_eq!(machine.launch("omo", None), Some(omo.clone()));
        assert_eq!(machine.launch("omo", Some(".COM;.EXE")), Some(omo.clone()));
        for program in [
            "omo.exe".to_owned(),
            "bin\\omo".to_owned(),
            "C:omo".to_owned(),
            omo.display().to_string(),
            String::new(),
        ] {
            assert_eq!(machine.launch(&program, None), None, "{program}");
        }
        // Any PATH hit stays std's or the npm shim follower's, a script included.
        machine.place(&machine.bin().join("omo.cmd"));
        assert_eq!(machine.launch("omo", None), None);
        // ...unless PATHEXT says Windows would not start it.
        assert_eq!(machine.launch("omo", Some(".EXE")), Some(omo));
    }
}

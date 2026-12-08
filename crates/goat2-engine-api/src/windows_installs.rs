//! Official per-user Windows installs of the CLIs GOAT starts by a bare name.
//!
//! Each vendor installer below writes a native `.exe` to a fixed folder under the user's profile
//! and adds that folder to the user PATH (Devin Desktop adds only `devin-desktop`). A GUI host
//! started before the install keeps its old PATH, so a CLI the person had just installed read as
//! not installed. Only when GOAT's own launch of the bare name would start nothing (no npm shim the
//! follower takes, no native `<name>.exe` where std looks) does GOAT look at exactly these files:
//! no folder is listed, no script or shell is run, nothing is launched, and a root variable that is
//! unset, empty or not absolute is skipped. A path the person set is never replaced; a moved install
//! (`CODEX_INSTALL_DIR`, `GROK_BIN_DIR`, `GROK_HOME`, `OMO_INSTALL_DIR`) is on PATH or set as the
//! binary path. Sources, read 2026-12-08:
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

/// Where std's Windows lookup looks for `<name>.exe` besides the child's PATH (Rust's
/// `resolve_exe`): this program's folder, the system folders and the host's own PATH.
pub fn host_std_folders() -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().and_then(Path::to_str).map(str::to_owned))
    {
        folders.push(dir);
    }
    if let Some(root) = std::env::var("SystemRoot").ok().filter(|r| !r.is_empty()) {
        folders.push(format!("{root}\\System32"));
        folders.push(format!("{root}\\System"));
        folders.push(root);
    }
    if let Ok(host_path) = std::env::var("PATH") {
        folders.extend(crate::path_env::split_windows(&host_path));
    }
    folders
}

/// Whether std's Windows launch of the bare `name` starts a native `<name>.exe`: a folder of the
/// child's `path` or of `std_folders` ([host_std_folders]) holds one. std appends `.exe` whatever
/// PATHEXT says, so PATHEXT is not read.
pub fn std_finds_native(
    name: &str,
    path: Option<&str>,
    std_folders: &[String],
    is_file: &dyn Fn(&Path) -> bool,
) -> bool {
    let native = format!("{name}.exe");
    crate::path_env::split_windows(path.unwrap_or_default())
        .iter()
        .chain(std_folders)
        .map(|folder| folder.trim())
        .filter(|folder| !folder.is_empty())
        .any(|folder| is_file(&Path::new(folder).join(&native)))
}

/// What a Windows launch of `program` starts when GOAT's own launch would start nothing: the
/// official install ([installed_cli]) of a bare name (no folder, drive or extension) for which std
/// finds no native `.exe` ([std_finds_native]). Callers ask the npm shim follower first, so a
/// shim it follows keeps the launch; a script it does not follow is never run, and only then does
/// the install stand in. None leaves the launch as it was.
pub fn launch_fallback(
    program: &Path,
    path: Option<&str>,
    std_folders: &[String],
    variable: &dyn Fn(&str) -> Option<String>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = program.to_str()?;
    if name.is_empty()
        || name.contains(['/', '\\', ':', '.'])
        || std_finds_native(name, path, std_folders, is_file)
    {
        return None;
    }
    installed_cli(name, variable, is_file)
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
        fn launch(&self, program: &str, std_folders: &[String]) -> Option<PathBuf> {
            let vars = self.variables();
            let path = self.bin().display().to_string();
            launch_fallback(
                Path::new(program),
                Some(&path),
                std_folders,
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
    fn a_launch_takes_the_install_only_when_std_finds_no_native_exe() {
        let machine = Machine::new();
        let omo = machine.profile().join(".local/bin/omo.exe");
        std::fs::create_dir_all(machine.bin()).unwrap();
        assert_eq!(machine.launch("omo", &[]), None, "not installed");
        machine.place(&omo);
        assert_eq!(machine.launch("omo", &[]), Some(omo.clone()));
        for program in [
            "omo.exe".to_owned(),
            "bin\\omo".to_owned(),
            "C:omo".to_owned(),
            omo.display().to_string(),
            String::new(),
        ] {
            assert_eq!(machine.launch(&program, &[]), None, "{program}");
        }
        // A script on PATH that the npm shim follower left alone is never run: std would fail on
        // it, so the install stands in (callers ask the follower first).
        machine.place(&machine.bin().join("omo.cmd"));
        assert_eq!(machine.launch("omo", &[]), Some(omo.clone()));
        // A native exe std would start wins, wherever std looks for it and whatever PATHEXT says.
        let elsewhere = machine.dir.path().join("system");
        machine.place(&elsewhere.join("omo.exe"));
        let std_folders = [elsewhere.display().to_string()];
        assert_eq!(
            machine.launch("omo", &std_folders),
            None,
            "std's own folders"
        );
        machine.place(&machine.bin().join("omo.exe"));
        assert_eq!(machine.launch("omo", &[]), None, "child PATH");
        assert!(std_finds_native(
            "omo",
            Some(&machine.bin().display().to_string()),
            &[],
            &|p| p.is_file()
        ));
    }
}

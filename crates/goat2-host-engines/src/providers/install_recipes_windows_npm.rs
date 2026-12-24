//! The part of the Windows npm script that installs, and recovers from what a stopped install left (see
//! [super::ps1_script]).

use super::ps_quote;

/// `Install-Into <prefix> <npm arguments>`: the install, and once more when it failed over what a stopped or
/// overlapping one left. npm moves the copy it replaces to `.<name>-<8 characters>`, always the same name for one
/// path, and cannot delete it while the CLI runs (install_recipes_posix.rs tells the rest). Windows keeps no time at
/// which a folder was moved, but moving one changes the folder it is in. So a leftover is one that was there before
/// this install, in a folder nothing changed for ten minutes: an npm running in a terminal keeps its copy. One that
/// cannot be deleted gets another name, which frees the one npm needs.
///
/// When the installed copy starts, no npm needs an old one to go back to, and all of them go before npm runs. Over one
/// whose program still runs, npm ends half way with EBUSY and leaves files of both versions (npm 11.17.0).
///
/// When the installed copy does not start and the old one is put back, the other goes aside under a leftover's name and
/// is deleted once the old one starts.
pub(super) fn install_into(binary: &str, package: &str, arguments: &str) -> String {
    let (scope, name) = package.rsplit_once('/').unwrap_or(("", package));
    let folder = ps_quote(&format!("node_modules\\{}", scope.replace('/', "\\")));
    let (pattern, name) = (
        ps_quote(&format!(
            "^\\.{}-[A-Za-z0-9]{{8}}$",
            name.replace('.', "\\.")
        )),
        ps_quote(name),
    );
    let (link, package) = (ps_quote(&format!("{binary}.cmd")), ps_quote(package));
    format!(
        "function Find-Leftovers([string]$root) {{\n  \
           Get-ChildItem -LiteralPath (Join-Path $root {folder}) -Directory -Force -ErrorAction SilentlyContinue | Where-Object {{ $_.Name -match {pattern} }}\n\
         }}\n\
         function Test-Unused([string]$root) {{\n  \
           $dir = Join-Path $root {folder}\n  \
           if ($AfterStop -eq 'stopped' -or -not (Test-Path -LiteralPath $dir)) {{ return $true }}\n  \
           return (Get-Item -LiteralPath $dir -Force).LastWriteTimeUtc -le [DateTime]::UtcNow.AddMinutes(-10)\n\
         }}\n\
         function Remove-Leftover($old) {{\n  \
           Remove-Item -LiteralPath $old.FullName -Recurse -Force -ErrorAction SilentlyContinue\n  \
           if (Test-Path -LiteralPath $old.FullName) {{\n    \
             Rename-Item -LiteralPath $old.FullName -NewName ('.' + {name} + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) -ErrorAction SilentlyContinue\n  \
           }}\n\
         }}\n\
         function Test-Works([string]$root) {{\n  \
           $ErrorActionPreference = 'Continue'\n  \
           $main = Join-Path (Join-Path $root {folder}) {name}\n  \
           $link = Join-Path $root {link}\n  \
           if (-not (Test-Path -LiteralPath (Join-Path $main 'package.json')) -or -not (Test-Path -LiteralPath $link)) {{ return $false }}\n  \
           $global:LASTEXITCODE = 1\n  \
           & $link --version 2>$null | Out-Null\n  \
           return $LASTEXITCODE -eq 0\n\
         }}\n\
         function Clear-Leftovers([string]$root, $leftovers, [string[]]$npmArguments) {{\n  \
           $main = Join-Path (Join-Path $root {folder}) {name}\n  \
           $cleared = $false\n  \
           foreach ($old in $leftovers) {{\n    \
             if (-not (Test-Path -LiteralPath $old.FullName)) {{ continue }}\n    \
             if (-not (Test-Works $root) -and (Test-Path -LiteralPath (Join-Path $old.FullName 'package.json'))) {{\n      \
               $aside = Join-Path (Split-Path -Parent $main) ('.' + {name} + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))\n      \
               if (Test-Path -LiteralPath $main) {{ Move-Item -LiteralPath $main -Destination $aside -ErrorAction SilentlyContinue }}\n      \
               if (Test-Path -LiteralPath $main) {{ return $false }}\n      \
               Move-Item -LiteralPath $old.FullName -Destination $main -ErrorAction SilentlyContinue\n      \
               & $npmCmd.Source rebuild -g @npmArguments --ignore-scripts {package} | Out-Null\n      \
               if ((Test-Path -LiteralPath $aside) -and (Test-Works $root)) {{ Remove-Leftover (Get-Item -LiteralPath $aside -Force) }}\n      \
               return $true\n    \
             }}\n    \
             Remove-Leftover $old\n    \
             if (-not (Test-Path -LiteralPath $old.FullName)) {{ $cleared = $true }}\n  \
           }}\n  \
           return $cleared\n\
         }}\n\
         function Install-Into([string]$root, [string[]]$npmArguments) {{\n  \
           $leftovers = @(Find-Leftovers $root)\n  \
           if ($leftovers.Count -gt 0 -and (Test-Works $root)) {{\n    \
             foreach ($old in $leftovers) {{ Remove-Leftover $old }}\n    \
             $leftovers = @()\n  \
           }}\n  \
           if (-not (Test-Unused $root)) {{ $leftovers = @() }}\n  \
           & $npmCmd.Source install -g @npmArguments {arguments}\n  \
           $code = $LASTEXITCODE\n  \
           if ($code -ne 0 -and (Clear-Leftovers $root $leftovers $npmArguments)) {{\n    \
             Write-Output 'Cleared what a stopped npm install left behind. Trying again.'\n    \
             & $npmCmd.Source install -g @npmArguments {arguments}\n    \
             $code = $LASTEXITCODE\n  \
           }}\n  \
           $global:LASTEXITCODE = $code\n\
         }}\n"
    )
}

#[cfg(all(test, windows))]
mod tests {
    use std::path::PathBuf;

    use super::super::{ps1_script, windows_recipe_for};

    /// The real script in Windows PowerShell with a fake npm that keeps npm's rule about its leftover, started with
    /// the module path of PowerShell 7 in its environment.
    #[test]
    fn the_script_installs_updates_and_clears_a_stopped_installs_leftover() {
        use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
        let dir = tempfile::tempdir().unwrap();
        let root = goat2_engine_api::verbatim::plain_path(dir.path()).into_owned();
        let scope = |prefix: &str| root.join(prefix).join("node_modules").join("@openai");
        let package = |folder: PathBuf, text: &str| {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("package.json"), text).unwrap();
        };
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let npm = r#"@echo off
setlocal
if "%~1"=="prefix" (echo ROOT\global& exit /b 0)
>>"ROOT\calls" echo %*
set "prefix=ROOT\global"
if "%~3"=="--prefix" set "prefix=%~4"
set "scope=%prefix%\node_modules\@openai"
if "%~1"=="rebuild" (>"%prefix%\codex.cmd" echo @exit /b 0& exit /b 0)
if exist "ROOT\offline" (echo npm error code ENOTFOUND 1>&2& exit /b 1)
if exist "%scope%\codex" if exist "%scope%\.codex-Ab12Cd34" (echo npm error code ENOTEMPTY 1>&2& exit /b 1)
if not exist "%scope%\codex" mkdir "%scope%\codex"
>"%scope%\codex\package.json" echo new
>"%prefix%\codex.cmd" echo @exit /b 0
exit /b 0
"#
        .replace("ROOT", &root.display().to_string())
        .replace('\n', "\r\n");
        std::fs::write(root.join("bin").join("npm.cmd"), npm).unwrap();
        let wrapper = root.join("wrapper.ps1");
        std::fs::write(&wrapper, ps1_script(windows_recipe_for("codex").unwrap())).unwrap();
        let install = |repair: &str, after_stop: &str| {
            let system = std::env::var("SystemRoot").unwrap();
            let mut cmd = std::process::Command::new("powershell.exe");
            cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive"])
                .args(["-ExecutionPolicy", "Bypass", "-File"])
                .arg(&wrapper)
                .arg("-WorkDir")
                .arg(&root)
                .args(["-RepairPrefix", repair, "-AfterStop", after_stop])
                .env("PSModulePath", r"C:\Program Files\PowerShell\7\Modules");
            super::super::super::support::prepare_env(&mut cmd);
            cmd.env("LOCALAPPDATA", root.join("local"))
                .env(
                    "PATH",
                    format!(r"{}\bin;{system}\System32;{system}", root.display()),
                )
                .no_console_window();
            let out = spawn_locked(|| cmd.output()).unwrap();
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            (out.status.code(), text(&out.stdout) + &text(&out.stderr))
        };
        let installed = |prefix: &str| {
            let file = scope(prefix).join("codex").join("package.json");
            std::fs::read_to_string(file).unwrap_or_default()
        };

        // An update of a copy npm put in a prefix with a space in its name.
        let mine = root.join("my npm").display().to_string();
        let (code, said) = install(&mine, "");
        assert_eq!(code, Some(0), "{said}");
        assert_eq!(installed("my npm").trim(), "new");

        // A first install finds no prefix folder and uses GOAT's own.
        let (code, said) = install("", "");
        assert_eq!(code, Some(0), "{said}");
        assert_eq!(installed("local\\goat2-npm").trim(), "new");

        // One that was moved there a moment ago may belong to an npm in a terminal: it stays.
        package(scope("global").join("codex"), "old");
        package(scope("global").join(".codex-Ab12Cd34"), "older");
        let (code, said) = install("", "");
        assert_eq!(code, Some(1), "{said}");
        assert!(scope("global").join(".codex-Ab12Cd34").exists());

        // After an install GOAT stopped it is a leftover: one more try once it is out of the way.
        package(scope("global").join(".codex-notes"), "mine");
        std::fs::remove_file(root.join("calls")).unwrap();
        let (code, said) = install("", "stopped");
        assert_eq!(code, Some(0), "{said}");
        assert_eq!(installed("global").trim(), "new");
        assert!(!scope("global").join(".codex-Ab12Cd34").exists());
        assert!(scope("global").join(".codex-notes").exists());
        let calls = std::fs::read_to_string(root.join("calls")).unwrap();
        // The copy here has no link, so the leftover was put back and linked between the two installs.
        let of = |verb: &str| calls.lines().filter(|call| call.starts_with(verb)).count();
        assert_eq!((of("install "), of("rebuild ")), (2, 1), "{calls}");
        assert!(calls.contains("@openai/codex@latest"), "{calls}");
        assert!(calls.contains("--include=optional"), "{calls}");

        // npm was killed half way, and the network is gone: the copy that works is put back and linked.
        package(scope("global").join("codex"), "half");
        package(scope("global").join(".codex-Ab12Cd34"), "good");
        let link = root.join("global").join("codex.cmd");
        std::fs::write(&link, "@exit /b 1\r\n").unwrap();
        std::fs::write(root.join("offline"), "").unwrap();
        let (code, said) = install("", "stopped");
        assert_eq!(code, Some(1), "{said}");
        assert_eq!(installed("global"), "good");
        assert!(std::fs::read_to_string(&link).unwrap().contains("/b 0"));

        // A copy that works is never replaced by a leftover.
        package(scope("global").join(".codex-Ab12Cd34"), "older");
        let (code, said) = install("", "stopped");
        assert_eq!(code, Some(1), "{said}");
        assert_eq!(installed("global"), "good");

        // Beside a copy that works even a new leftover is in nobody's use: npm finds it gone.
        package(scope("global").join(".codex-Ab12Cd34"), "older");
        std::fs::remove_file(root.join("offline")).unwrap();
        std::fs::remove_file(root.join("calls")).unwrap();
        let (code, said) = install("", "");
        assert_eq!(code, Some(0), "{said}");
        assert_eq!(installed("global").trim(), "new");
        let calls = std::fs::read_to_string(root.join("calls")).unwrap();
        assert_eq!(calls.lines().count(), 1, "{calls}");
    }
}

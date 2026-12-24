//! Windows 3-OS install recipes, PowerShell 5.1-safe fail-closed HTTPS redirect verification,
//! Windows npm `.cmd` shim provenance, and zero-restart launcher directory discovery.
//!
//! Pure logic compiles and is unit-tested on every host OS (macOS, Linux, Windows); native Windows
//! execution (PowerShell + Win32 Job Object) runs on `#[cfg(windows)]`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Exit code emitted by the Windows wrapper when a download redirect leaves HTTPS or an approved
/// vendor host (fail closed before writing or executing any file).
pub const EXIT_UNSAFE_REDIRECT: i32 = 92;

/// Maximum vendor installer script size downloaded on Windows (10 MiB).
const MAX_SCRIPT_BYTES: usize = 10 * 1024 * 1024;

/// How a Windows recipe installs its CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsMethod {
    /// `npm.cmd install -g <package>@latest` into the repair prefix, writable npm prefix, or
    /// `%LOCALAPPDATA%\goat2-npm` (never elevated).
    Npm {
        package: &'static str,
        extra_args: &'static [&'static str],
    },
    /// Official vendor PowerShell script downloaded via an explicit manual redirect loop
    /// (`AllowAutoRedirect = $false`) verifying HTTPS + approved vendor host on EVERY hop before
    /// writing to a private temp file and invoking `& $tmp`.
    VendorPowerShell {
        url: &'static str,
        allowed_hosts: &'static [&'static str],
    },
}

/// One driver's Windows install recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsRecipe {
    pub driver: &'static str,
    pub display_name: &'static str,
    pub binary: &'static str,
    pub aliases: &'static [&'static str],
    pub method: WindowsMethod,
    pub self_updating: bool,
}

/// All built-in drivers with native Windows installers. `fx` has no native Windows release and is
/// intentionally omitted (fails closed with `can_install = false` on Windows).
pub const WINDOWS_RECIPES: &[WindowsRecipe] = &[
    WindowsRecipe {
        driver: "codex",
        display_name: "Codex",
        binary: "codex",
        aliases: &[],
        method: WindowsMethod::Npm {
            package: "@openai/codex",
            extra_args: &[],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "claudeAgent",
        display_name: "Claude Code",
        binary: "claude",
        aliases: &[],
        method: WindowsMethod::VendorPowerShell {
            url: "https://claude.ai/install.ps1",
            allowed_hosts: &["claude.ai", "downloads.claude.ai", "storage.googleapis.com"],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "antigravity",
        display_name: "Antigravity",
        binary: "agy",
        aliases: &[],
        method: WindowsMethod::VendorPowerShell {
            url: "https://antigravity.google/cli/install.ps1",
            allowed_hosts: &[
                "antigravity.google",
                "dl.google.com",
                "storage.googleapis.com",
            ],
        },
        self_updating: true,
    },
    WindowsRecipe {
        driver: "cursor",
        display_name: "Cursor",
        binary: "agent",
        aliases: &["cursor-agent"],
        method: WindowsMethod::VendorPowerShell {
            url: "https://cursor.com/install?win32=true",
            allowed_hosts: &["cursor.com", "www.cursor.com", "downloads.cursor.com"],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "opencode",
        display_name: "OpenCode",
        binary: "opencode",
        aliases: &[],
        method: WindowsMethod::Npm {
            package: "opencode-ai",
            extra_args: &[],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "grok",
        display_name: "Grok",
        binary: "grok",
        aliases: &[],
        method: WindowsMethod::VendorPowerShell {
            url: "https://x.ai/cli/install.ps1",
            allowed_hosts: &["x.ai", "downloads.x.ai", "releases.x.ai"],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "pi",
        display_name: "Pi",
        binary: "pi",
        aliases: &[],
        method: WindowsMethod::Npm {
            package: "@earendil-works/pi-coding-agent",
            extra_args: &[],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "omo",
        display_name: "OmO",
        binary: "omo",
        aliases: &[],
        method: WindowsMethod::Npm {
            package: "omo-ai",
            extra_args: &[],
        },
        self_updating: false,
    },
    WindowsRecipe {
        driver: "muse",
        display_name: "Muse Code",
        binary: "muse",
        aliases: &[],
        method: WindowsMethod::VendorPowerShell {
            url: "https://dev.meta.ai/install.ps1",
            allowed_hosts: &["dev.meta.ai", "api.meta.ai", "meta.ai"],
        },
        self_updating: false,
    },
];

/// Look up the Windows recipe for `driver` (pure lookup, usable on any OS for validation/tests).
pub fn windows_recipe_for(driver: &str) -> Option<&'static WindowsRecipe> {
    WINDOWS_RECIPES.iter().find(|r| r.driver == driver)
}

/// Single-quote a static literal for PowerShell.
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Static PowerShell 5.1+ install script for `recipe`. Never interpolates user or peer input.
/// Parameters: `-WorkDir <private_dir> -RepairPrefix <optional_npm_prefix> -AfterStop <"stopped" or empty>`
/// (as [super::script]'s three).
/// Exit codes: `0` success, `90` missing prerequisite (`GOAT2_MISSING\t<tool>`), `92` unsafe
/// redirect or oversized download (`GOAT2_UNSAFE_REDIRECT`).
pub fn ps1_script(recipe: &WindowsRecipe) -> String {
    let mut out = String::from(
        "param([string]$WorkDir, [string]$RepairPrefix, [string]$AfterStop)\n\
         $ErrorActionPreference = 'Stop'\n\
         function Fail-Missing([string]$tool) { Write-Output (\"GOAT2_MISSING`t\" + $tool); exit 90 }\n",
    );
    match &recipe.method {
        WindowsMethod::Npm {
            package,
            extra_args,
        } => {
            let pkg = ps_quote(&format!("{package}@latest"));
            let extra: String = super::posix::npm_flags(package)
                .iter()
                .map(String::as_str)
                .chain(extra_args.iter().copied())
                .map(|a| format!(" {}", ps_quote(a)))
                .collect();
            out.push_str(
                "$npmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue\n\
                 if (-not $npmCmd) { $npmCmd = Get-Command npm -ErrorAction SilentlyContinue }\n\
                 if (-not $npmCmd) { Fail-Missing 'npm' }\n",
            );
            out.push_str(&ps1_install_into(package, &format!("{pkg}{extra}")));
            out.push_str(&format!(
                "if ($RepairPrefix -and $RepairPrefix.Trim().Length -gt 0) {{\n  \
                   Install-Into $RepairPrefix @('--prefix', $RepairPrefix)\n  \
                   exit $LASTEXITCODE\n\
                 }}\n\
                 $ErrorActionPreference = 'Continue'\n\
                 $prefix = (& $npmCmd.Source prefix -g 2>$null | Select-Object -First 1)\n\
                 $ErrorActionPreference = 'Stop'\n\
                 $useDefault = $false\n\
                 if ($prefix -and (Test-Path -LiteralPath $prefix)) {{\n  \
                   try {{\n    \
                     $probe = Join-Path $prefix ('.goat2-write-probe-' + [Guid]::NewGuid().ToString('N'))\n    \
                     [IO.File]::WriteAllText($probe, '')\n    \
                     Remove-Item -LiteralPath $probe -Force -ErrorAction SilentlyContinue\n    \
                     $useDefault = $true\n  \
                   }} catch {{ $useDefault = $false }}\n\
                 }}\n\
                 if ($useDefault) {{\n  \
                   Install-Into $prefix @()\n\
                 }} else {{\n  \
                   $fallback = Join-Path $env:LOCALAPPDATA 'goat2-npm'\n  \
                   New-Item -ItemType Directory -Force -Path $fallback | Out-Null\n  \
                   Install-Into $fallback @('--prefix', $fallback)\n\
                 }}\n\
                 exit $LASTEXITCODE\n"
            ));
        }
        WindowsMethod::VendorPowerShell { url, allowed_hosts } => {
            let hosts_array = allowed_hosts
                .iter()
                .map(|h| ps_quote(&h.to_ascii_lowercase()))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor 3072\n\
                 try {{ [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor 12288 }} catch {{}}\n\
                 $allowedHosts = @({hosts_array})\n\
                 $current = [Uri]{url}\n\
                 $maxHops = 5\n\
                 $maxBytes = {MAX_SCRIPT_BYTES}\n\
                 $tmp = Join-Path $WorkDir 'installer.ps1'\n\
                 $downloaded = $false\n\
                 for ($hop = 0; $hop -le $maxHops; $hop++) {{\n  \
                   if ($current.Scheme -ne 'https' -or -not ($allowedHosts -contains $current.Host.ToLowerInvariant())) {{\n    \
                     Write-Output 'GOAT2_UNSAFE_REDIRECT'\n    \
                     exit {EXIT_UNSAFE_REDIRECT}\n  \
                   }}\n  \
                   $req = [System.Net.HttpWebRequest]::Create($current)\n  \
                   $req.AllowAutoRedirect = $false\n  \
                   $req.Timeout = 120000\n  \
                   $req.ReadWriteTimeout = 120000\n  \
                   $resp = $null\n  \
                   try {{\n    \
                     $resp = [System.Net.HttpWebResponse]$req.GetResponse()\n  \
                   }} catch [System.Net.WebException] {{\n    \
                     if ($_.Exception.Response) {{ $resp = [System.Net.HttpWebResponse]$_.Exception.Response }} else {{ throw }}\n  \
                   }}\n  \
                   try {{\n    \
                     $code = [int]$resp.StatusCode\n    \
                     if ($code -in @(301, 302, 303, 307, 308)) {{\n      \
                       $loc = $resp.Headers['Location']\n      \
                       if (-not $loc) {{ Write-Output 'GOAT2_UNSAFE_REDIRECT'; exit {EXIT_UNSAFE_REDIRECT} }}\n      \
                       $current = [Uri]::new($current, $loc)\n      \
                       continue\n    \
                     }}\n    \
                     if ($code -ne 200) {{ exit 1 }}\n    \
                     $stream = $resp.GetResponseStream()\n    \
                     $ms = New-Object System.IO.MemoryStream\n    \
                     $buf = New-Object byte[] 16384\n    \
                     $total = 0\n    \
                     while (($n = $stream.Read($buf, 0, $buf.Length)) -gt 0) {{\n      \
                       $total += $n\n      \
                       if ($total -gt $maxBytes) {{ Write-Output 'GOAT2_UNSAFE_REDIRECT'; exit {EXIT_UNSAFE_REDIRECT} }}\n      \
                       $ms.Write($buf, 0, $n)\n    \
                     }}\n    \
                     if ($total -le 0) {{ exit 1 }}\n    \
                     [IO.File]::WriteAllBytes($tmp, $ms.ToArray())\n    \
                     $downloaded = $true\n    \
                     break\n  \
                   }} finally {{\n    \
                     if ($resp) {{ $resp.Dispose() }}\n  \
                   }}\n\
                 }}\n\
                 if (-not $downloaded) {{ Write-Output 'GOAT2_UNSAFE_REDIRECT'; exit {EXIT_UNSAFE_REDIRECT} }}\n\
                 & $tmp\n\
                 exit $LASTEXITCODE\n",
                url = ps_quote(url)
            ));
        }
    }
    out
}

/// `Install-Into <prefix> <npm arguments>`: the install, and once more when it failed over what a stopped or
/// overlapping one left. npm moves the copy it replaces to `.<name>-<8 characters>`, always the same name for one
/// path, and cannot delete it while the CLI runs (install_recipes_posix.rs tells the rest). Windows keeps no time at
/// which a folder was moved, but moving one changes the folder it is in. So a leftover is one that was there before
/// this install, in a folder nothing changed for ten minutes: an npm running in a terminal keeps its copy. One that
/// cannot be deleted gets another name, which frees the one npm needs.
fn ps1_install_into(package: &str, arguments: &str) -> String {
    let (scope, name) = package.rsplit_once('/').unwrap_or(("", package));
    let folder = ps_quote(&format!("node_modules\\{}", scope.replace('/', "\\")));
    let (pattern, name) = (
        ps_quote(&format!(
            "^\\.{}-[A-Za-z0-9]{{8}}$",
            name.replace('.', "\\.")
        )),
        ps_quote(name),
    );
    format!(
        "function Find-Leftovers([string]$root) {{\n  \
           $dir = Join-Path $root {folder}\n  \
           if (-not (Test-Path -LiteralPath $dir)) {{ return }}\n  \
           if ($AfterStop -ne 'stopped' -and (Get-Item -LiteralPath $dir -Force).LastWriteTimeUtc -gt [DateTime]::UtcNow.AddMinutes(-10)) {{ return }}\n  \
           Get-ChildItem -LiteralPath $dir -Directory -Force -ErrorAction SilentlyContinue | Where-Object {{ $_.Name -match {pattern} }}\n\
         }}\n\
         function Clear-Leftovers([string]$root, $leftovers) {{\n  \
           $main = Join-Path (Join-Path $root {folder}) {name}\n  \
           $cleared = $false\n  \
           foreach ($old in $leftovers) {{\n    \
             if (-not (Test-Path -LiteralPath $old.FullName)) {{ continue }}\n    \
             $works = Test-Path -LiteralPath (Join-Path $main 'package.json')\n    \
             if (-not $works -and (Test-Path -LiteralPath (Join-Path $old.FullName 'package.json'))) {{\n      \
               Remove-Item -LiteralPath $main -Recurse -Force -ErrorAction SilentlyContinue\n      \
               Move-Item -LiteralPath $old.FullName -Destination $main -ErrorAction SilentlyContinue\n    \
             }} else {{\n      \
               Remove-Item -LiteralPath $old.FullName -Recurse -Force -ErrorAction SilentlyContinue\n      \
               if (Test-Path -LiteralPath $old.FullName) {{\n        \
                 Rename-Item -LiteralPath $old.FullName -NewName ('.' + {name} + '-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)) -ErrorAction SilentlyContinue\n      \
               }}\n    \
             }}\n    \
             if (-not (Test-Path -LiteralPath $old.FullName)) {{ $cleared = $true }}\n  \
           }}\n  \
           return $cleared\n\
         }}\n\
         function Install-Into([string]$root, [string[]]$npmArguments) {{\n  \
           $leftovers = @(Find-Leftovers $root)\n  \
           & $npmCmd.Source install -g @npmArguments {arguments}\n  \
           if ($LASTEXITCODE -ne 0) {{\n    \
             if (Clear-Leftovers $root $leftovers) {{\n      \
               Write-Output 'Cleared what a stopped npm install left behind. Trying again.'\n      \
               & $npmCmd.Source install -g @npmArguments {arguments}\n    \
             }}\n  \
           }}\n\
         }}\n"
    )
}

/// Static PowerShell 5.1+ uninstall script for an npm-managed Windows recipe.
pub fn ps1_remove_script(recipe: &WindowsRecipe) -> Option<String> {
    let WindowsMethod::Npm { package, .. } = &recipe.method else {
        return None;
    };
    Some(format!(
        "param([string]$Prefix)\n\
         $ErrorActionPreference = 'Stop'\n\
         $npmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue\n\
         if (-not $npmCmd) {{ $npmCmd = Get-Command npm -ErrorAction SilentlyContinue }}\n\
         if (-not $npmCmd) {{ Write-Output \"GOAT2_MISSING`tnpm\"; exit 90 }}\n\
         & $npmCmd.Source uninstall -g --prefix $Prefix {}\n\
         exit $LASTEXITCODE\n",
        ps_quote(package)
    ))
}

/// Proves whether `found` belongs to an npm global install of `package` on Windows:
/// 1. Direct path inside `<prefix>/node_modules/<package>/...` with `<prefix>/node_modules/<package>/package.json`, OR
/// 2. A `.cmd` shim at `<prefix>/<bin>.cmd` whose text references `%dp0%\node_modules\<package>\`
///    and `<prefix>/node_modules/<package>/package.json` exists as a regular file.
pub fn windows_npm_prefix_of(found: &Path, package: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = package.split('/').collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    let mut suffix = PathBuf::from("node_modules");
    suffix.extend(&parts);

    // Case 1: direct file inside `<prefix>/node_modules/<pkg>/...`
    // Case 1 names the prefix npm gets. Windows canonicalizes to `\\?\C:\...`, and npm ends every install into such a
    // prefix with "Maximum call stack size exceeded" (npm 10, 11 and 12, exit 1, #7237): only the plain form is one.
    if let Ok(real) = std::fs::canonicalize(found)
        && let Some(real) = plain_for_npm(&real)
        && let Some(root) = real.ancestors().find(|a| a.ends_with(&suffix))
        && let Some(prefix) = root.ancestors().nth(parts.len() + 1)
        && prefix.is_absolute()
        && root.join("package.json").is_file()
    {
        return Some(prefix.to_path_buf());
    }

    // Case 2: npm `.cmd` shim directly in `<prefix>/<bin>.cmd` pointing into `%dp0%\node_modules\<pkg>\`
    let is_cmd = found
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd"));
    if is_cmd
        && let Some(prefix) = found.parent()
        && prefix.is_absolute()
        && let Ok(text) = std::fs::read_to_string(found)
    {
        let normalized = text.replace('/', "\\").to_ascii_lowercase();
        let needle = format!(
            "%dp0%\\node_modules\\{}\\",
            parts.join("\\").to_ascii_lowercase()
        );
        let pkg_root = prefix.join(&suffix);
        if normalized.contains(&needle) && pkg_root.join("package.json").is_file() {
            return Some(prefix.to_path_buf());
        }
    }
    None
}

/// `path` in the spelling npm can work with: without a verbatim `\\?\` in front. None when it has no other
/// spelling (a very long path), which is then no prefix to install into.
fn plain_for_npm(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    if !text.starts_with(r"\\?\") {
        return Some(path.to_path_buf());
    }
    goat2_engine_api::verbatim::simplify_verbatim(text).map(PathBuf::from)
}

/// Windows folders searched after an install so a running host finds newly installed CLIs without
/// restarting (PATH + official vendor/npm user folders).
pub fn windows_search_dirs(
    path: Option<&OsStr>,
    user_profile: Option<&Path>,
    local_app_data: Option<&Path>,
    app_data: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .map(|p| goat2_engine_api::path_env::split_paths(p).collect())
        .unwrap_or_default();
    let mut push_unique = |dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(profile) = user_profile {
        push_unique(profile.join(".grok").join("bin"));
        push_unique(profile.join(".pi").join("agent").join("bin"));
    }
    if let Some(local) = local_app_data {
        push_unique(local.join("agy").join("bin"));
        push_unique(
            local
                .join("Programs")
                .join("OpenAI")
                .join("Codex")
                .join("bin"),
        );
        push_unique(local.join("cursor-agent"));
        push_unique(local.join("Programs").join("muse"));
    }
    let var = |name: &str| match name {
        "LOCALAPPDATA" => local_app_data.map(|dir| dir.as_os_str().to_owned()),
        "APPDATA" => app_data.map(|dir| dir.as_os_str().to_owned()),
        other => std::env::var_os(other),
    };
    for dir in goat2_engine_api::cli_dirs::windows_dirs(user_profile, &var) {
        push_unique(dir);
    }
    dirs
}

/// Find a Windows executable/launcher (`.exe`, `.cmd`, `.bat` precedence) in `dirs`.
pub fn windows_find_installed(
    driver: &str,
    binary: &str,
    aliases: &[&str],
    dirs: &[PathBuf],
) -> Option<PathBuf> {
    installed_files(binary, aliases, dirs)
        .find(|p| crate::providers::binary_identity::matches_driver_identity(driver, p))
}

pub(super) fn installed_files<'a>(
    binary: &'a str,
    aliases: &'a [&'a str],
    dirs: &'a [PathBuf],
) -> impl Iterator<Item = PathBuf> + 'a {
    const EXTS: &[&str] = &[".exe", ".cmd", ".bat"];
    std::iter::once(binary)
        .chain(aliases.iter().copied())
        .flat_map(move |name| {
            dirs.iter()
                .flat_map(move |dir| EXTS.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        })
        .filter(|p| p.is_file())
}

/// Start `recipe` with the current OS's official launcher (Unix `/bin/sh`, Windows `powershell.exe`
/// with a private `-File` wrapper and Win32 Job Object process-tree isolation).
pub fn start_for_host(
    installs: &std::sync::Arc<super::RecipeInstalls>,
    recipe: &'static super::Recipe,
    repair_prefix: Option<PathBuf>,
    updates: tokio::sync::mpsc::UnboundedSender<goat2_contracts::ProviderInstallState>,
) -> Result<goat2_contracts::ProviderInstallState, String> {
    #[cfg(windows)]
    {
        let win_recipe = windows_recipe_for(recipe.driver)
            .ok_or_else(|| format!("{} has no native Windows installer.", recipe.display_name))?;
        let ps1 = ps1_script(win_recipe);
        installs.start(
            recipe,
            PathBuf::from("powershell.exe"),
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                ps1,
            ],
            repair_prefix,
            updates,
            super::INSTALL_TIMEOUT,
        )
    }
    #[cfg(not(windows))]
    {
        installs.start(
            recipe,
            PathBuf::from("/bin/sh"),
            vec!["-c".into(), super::script(recipe)],
            repair_prefix,
            updates,
            super::INSTALL_TIMEOUT,
        )
    }
}

/// Remove `recipe`'s managed npm package with the current OS's launcher.
pub async fn remove_for_host(
    installs: &super::RecipeInstalls,
    recipe: &'static super::Recipe,
    prefix: &Path,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let win_recipe = windows_recipe_for(recipe.driver)
            .ok_or_else(|| format!("GOAT cannot remove {} on Windows.", recipe.display_name))?;
        let Some(ps1) = ps1_remove_script(win_recipe) else {
            return Err(format!(
                "GOAT cannot remove {}'s CLI. Remove it the way it was installed.",
                recipe.display_name
            ));
        };
        let work = std::env::temp_dir().join(format!("goat2-remove-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&work)
            .map_err(|_| format!("Could not start removing {}.", recipe.display_name))?;
        let wrapper = work.join("remove.ps1");
        if std::fs::write(&wrapper, ps1).is_err() {
            let _ = std::fs::remove_dir_all(&work);
            return Err(format!("Could not start removing {}.", recipe.display_name));
        }
        let args = windows_remove_args(&wrapper, prefix);
        let res = installs
            .remove_npm(
                recipe,
                Path::new("powershell.exe"),
                &args,
                prefix,
                super::REMOVE_TIMEOUT,
            )
            .await;
        let _ = std::fs::remove_dir_all(&work);
        res
    }
    #[cfg(not(windows))]
    {
        let Some(remove) = super::remove_script(recipe) else {
            return Err(format!(
                "GOAT cannot remove {}'s CLI. Remove it the way it was installed.",
                recipe.display_name
            ));
        };
        installs
            .remove_npm(
                recipe,
                Path::new("/bin/sh"),
                &["-c".into(), remove],
                prefix,
                super::REMOVE_TIMEOUT,
            )
            .await
    }
}

/// What a person reads when removing a CLI fails, from its exit and its (private) output.
pub fn describe_remove_failure(recipe: &super::Recipe, exit: Option<i32>, output: &str) -> String {
    let name = recipe.display_name;
    match exit {
        None => format!("Removing {name} did not finish within 5 minutes."),
        Some(90) => format!(
            "{name} was installed with npm, and npm is not on this machine's PATH any more. Remove it by hand."
        ),
        Some(code) if output.to_ascii_lowercase().contains("eacces") => format!(
            "npm could not change {name}'s install folder for this user (exit code {code}). Fix that folder's permissions, then Remove again."
        ),
        Some(code) => format!("npm could not remove {name} (exit code {code})."),
    }
}

/// What a person reads when an install fails, from its exit and its (private) output.
pub fn describe_failure(recipe: &super::Recipe, exit: Option<i32>, output: &str) -> String {
    let name = recipe.display_name;
    if exit.is_none() {
        return format!("Installing {name} did not finish within 10 minutes.");
    }
    if exit == Some(EXIT_UNSAFE_REDIRECT) {
        return format!("{name}'s installer refused an unsafe or unapproved download redirect.");
    }
    if exit == Some(90) {
        let missing = output
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("GOAT2_MISSING\t"))
            .unwrap_or("");
        return match missing {
            "npm" => format!(
                "{name} installs with npm, and Node.js with npm is not installed on this machine. Install Node.js 18 or newer, then Install again."
            ),
            "curl" => format!(
                "{name}'s installer downloads with curl, which is not installed on this machine. Install curl, then Install again."
            ),
            "bash" => format!(
                "{name}'s installer needs bash, which is not installed on this machine. Install bash, then Install again."
            ),
            _ => format!("Installing {name} needs a tool this machine does not have."),
        };
    }
    let lower = output.to_ascii_lowercase();
    if blocked_by_policy(&lower) {
        return format!(
            "This PC's policy does not let PowerShell run {name}'s installer. Install it in a terminal the way your organization allows, then check again."
        );
    }
    if exit == Some(127) || lower.contains("env: node:") {
        return format!(
            "{name} installs with npm, and npm could not start Node.js on this machine. Install Node.js 18 or newer, then Install again."
        );
    }
    if lower.contains("eacces") || lower.contains("permission denied") {
        return format!(
            "{name}'s installer could not write its install folder for this user. Fix that folder's permissions, then Install again."
        );
    }
    if [
        "enotfound",
        "econnrefused",
        "etimedout",
        "eai_again",
        "could not resolve host",
        "failed to connect",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return format!("{name}'s installer could not reach the network from this machine.");
    }
    if [
        "ebusy",
        "etxtbsy",
        "text file busy",
        "enotempty",
        "code eperm",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return format!(
            "{name}'s installer could not replace files that are in use. Stop the threads and terminals that run {name}, then Install again."
        );
    }
    format!(
        "{name}'s installer exited with code {}.",
        exit.unwrap_or_default()
    )
}

/// Whether PowerShell refused to run a script file (a machine or account policy; GOAT's own `-ExecutionPolicy
/// Bypass` gives way to it). The error's id is not translated, its sentence is.
fn blocked_by_policy(lower: &str) -> bool {
    lower
        .split("fullyqualifiederrorid")
        .skip(1)
        .filter_map(|rest| {
            rest.trim_start_matches([' ', ':'])
                .split_whitespace()
                .next()
        })
        .any(|id| id == "unauthorizedaccess")
}

/// Build the PowerShell argv for Windows npm removal (`-Prefix <prefix>` by name; never Unix's
/// `goat2-remove` positional sentinel).
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "Called on Windows and verified cross-platform in unit tests"
    )
)]
pub(super) fn windows_remove_args(wrapper: &Path, prefix: &Path) -> Vec<String> {
    vec![
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-File".into(),
        wrapper.display().to_string(),
        "-Prefix".into(),
        prefix.display().to_string(),
    ]
}

#[cfg(windows)]
pub(super) fn windows_prepare_suspended(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    command.creation_flags(goat2_engine_api::spawn_guard::CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

#[cfg(windows)]
pub(super) async fn windows_own_and_resume(
    child: &mut tokio::process::Child,
    name: &str,
) -> Result<std::os::windows::io::OwnedHandle, String> {
    match goat2_engine_api::windows_job::own(child)
        .and_then(|job| goat2_engine_api::windows_job::resume_suspended(child).map(|()| job))
    {
        Ok(job) => Ok(job),
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(format!("Could not start removing {name}."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_recipes_cover_all_natively_supported_drivers_and_exclude_fx() {
        for driver in [
            "codex",
            "claudeAgent",
            "antigravity",
            "cursor",
            "opencode",
            "grok",
            "pi",
            "omo",
            "muse",
        ] {
            let r = windows_recipe_for(driver).expect(driver);
            let text = ps1_script(r);
            assert!(!text.contains("| iex"), "{driver}: never pipe to iex");
            assert!(!text.contains("Invoke-Expression"), "{driver}: never iex");
            match &r.method {
                WindowsMethod::Npm { package, .. } => {
                    assert!(text.contains(&format!("'{package}@latest'")), "{driver}");
                    assert!(text.contains("Get-Command npm.cmd"), "{driver}");
                    assert!(text.contains("Fail-Missing 'npm'"), "{driver}");
                    assert!(text.contains("'--include=optional'"), "{driver}");
                    assert!(text.contains("Install-Into $RepairPrefix"), "{driver}");
                    assert!(ps1_remove_script(r).is_some(), "{driver}");
                }
                WindowsMethod::VendorPowerShell { url, allowed_hosts } => {
                    assert!(url.starts_with("https://"), "{driver}");
                    assert!(!allowed_hosts.is_empty(), "{driver}");
                    // PowerShell 5.1-safe TLS 1.2+ (no bare [SecurityProtocolType]::Tls13 crash)
                    assert!(text.contains("-bor 3072"), "{driver}");
                    assert!(text.contains("AllowAutoRedirect = $false"), "{driver}");
                    assert!(text.contains("GOAT2_UNSAFE_REDIRECT"), "{driver}");
                    assert!(text.contains("$current.Scheme -ne 'https'"), "{driver}");
                    assert!(text.contains("$allowedHosts -contains"), "{driver}");
                    assert!(ps1_remove_script(r).is_none(), "{driver}");
                }
            }
        }
        assert!(windows_recipe_for("fx").is_none());
        assert!(windows_recipe_for("acpRegistry").is_none());
        assert!(windows_recipe_for("antigravity").unwrap().self_updating);
    }

    #[test]
    fn windows_npm_prefix_proves_direct_and_cmd_shim_ownership_and_rejects_foreign_shims() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("npm-global");
        let pkg_root = prefix.join("node_modules").join("@openai").join("codex");
        std::fs::create_dir_all(pkg_root.join("bin")).unwrap();
        std::fs::write(pkg_root.join("package.json"), r#"{"name":"@openai/codex"}"#).unwrap();
        let direct = pkg_root.join("bin").join("codex.js");
        std::fs::write(&direct, "// js").unwrap();

        let canonical_prefix = std::fs::canonicalize(&prefix).unwrap();
        let plain = goat2_engine_api::verbatim::plain_path(&canonical_prefix).into_owned();
        assert!(!plain.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(windows_npm_prefix_of(&direct, "@openai/codex"), Some(plain));

        let shim = prefix.join("codex.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\n\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
        )
        .unwrap();
        assert_eq!(
            windows_npm_prefix_of(&shim, "@openai/codex"),
            Some(prefix.clone())
        );

        // Foreign .cmd shim pointing elsewhere must NOT be claimed as owned.
        let foreign = prefix.join("other.cmd");
        std::fs::write(&foreign, "@ECHO off\r\nC:\\Tools\\other.exe %*\r\n").unwrap();
        assert_eq!(windows_npm_prefix_of(&foreign, "@openai/codex"), None);
    }

    /// #7237: npm cannot install into a verbatim prefix at all, whatever its version.
    #[test]
    fn npm_never_gets_a_verbatim_prefix() {
        for (path, expected) in [
            (
                r"\\?\C:\Users\dev\AppData\Roaming\npm",
                Some(r"C:\Users\dev\AppData\Roaming\npm"),
            ),
            (r"\\?\UNC\srv\share\npm", Some(r"\\srv\share\npm")),
            (r"C:\nvm4w\nodejs", Some(r"C:\nvm4w\nodejs")),
            (r"\\?\Volume{1}\npm", None),
        ] {
            assert_eq!(
                plain_for_npm(Path::new(path)),
                expected.map(PathBuf::from),
                "{path}"
            );
        }
    }

    /// The real script in Windows PowerShell with a fake npm that keeps npm's rule about its leftover, started with
    /// the module path of PowerShell 7 in its environment.
    #[cfg(windows)]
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
if "%~1"=="prefix" (echo npm warn Unknown user config 1>&2& echo ROOT\global& exit /b 0)
>>"ROOT\calls" echo %*
set "prefix=ROOT\global"
if "%~3"=="--prefix" set "prefix=%~4"
set "scope=%prefix%\node_modules\@openai"
if exist "%scope%\codex" if exist "%scope%\.codex-Ab12Cd34" (echo npm error code ENOTEMPTY 1>&2& exit /b 1)
if not exist "%scope%\codex" mkdir "%scope%\codex"
>"%scope%\codex\package.json" echo new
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
            super::super::support::prepare_env(&mut cmd);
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
        assert_eq!(calls.lines().count(), 2, "{calls}");
        assert!(calls.contains("@openai/codex@latest"), "{calls}");
        assert!(calls.contains("--include=optional"), "{calls}");
    }

    #[test]
    fn windows_search_dirs_and_find_installed_prefer_exe_over_cmd() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("user");
        let local = dir.path().join("local");
        let roaming = dir.path().join("roaming");
        let claude_dir = profile.join(".local").join("bin");
        std::fs::create_dir_all(&claude_dir).unwrap();
        let cmd_path = claude_dir.join("claude.cmd");
        std::fs::write(&cmd_path, "@echo off\r\n").unwrap();

        let dirs = windows_search_dirs(None, Some(&profile), Some(&local), Some(&roaming));
        assert_eq!(
            windows_find_installed("claudeAgent", "claude", &[], &dirs),
            Some(cmd_path)
        );
        let exe_path = claude_dir.join("claude.exe");
        std::fs::write(&exe_path, b"MZ").unwrap();
        assert_eq!(
            windows_find_installed("claudeAgent", "claude", &[], &dirs),
            Some(exe_path)
        );
    }

    #[test]
    fn windows_remove_args_binds_named_prefix_without_unix_sentinel() {
        let wrapper = Path::new(r"C:\Temp\goat2-remove-1\remove.ps1");
        let prefix = Path::new(r"C:\Users\dev\.goat2\npm-prefix");
        let args = windows_remove_args(wrapper, prefix);
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-File" && w[1].ends_with("remove.ps1"))
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "-Prefix" && w[1] == prefix.display().to_string())
        );
        assert!(!args.iter().any(|a| a == "goat2-remove"));
    }
}

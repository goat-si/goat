//! Build runtime update and version commands.

use super::*;

// ---------------------------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------------------------

/// What an update runs: a script for `sh -c` (here or over SSH) and a short label for errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCommand {
    pub label: String,
    pub script: String,
}

fn path_line(first: Option<&str>, login_path: &str) -> String {
    let path = match first {
        Some(dir) => format!("{dir}:{login_path}"),
        None => login_path.to_owned(),
    };
    format!("PATH={}; export PATH\n", sh_quote(&path))
}

fn bin_dir(kind: &InstallKind) -> Option<String> {
    match kind {
        InstallKind::NpmGlobal { prefix, .. }
        | InstallKind::NpmMigrate { prefix, .. }
        | InstallKind::OpenCodexPackage {
            npm_prefix: Some(prefix),
            ..
        } => Some(format!("{prefix}/bin")),
        InstallKind::BunGlobal { root, .. } => Some(format!("{root}/bin")),
        InstallKind::VitePlusGlobal { vp, .. } => Path::new(vp)
            .parent()
            .map(|p| p.to_string_lossy().into_owned()),
        InstallKind::Homebrew { brew, .. } => Path::new(brew)
            .parent()
            .map(|p| p.to_string_lossy().into_owned()),
        _ => None,
    }
}

/// Whether `token` has the shape OpenCodex's `--expect-plan` accepts (orchestrated-arguments.mjs:
/// `[A-Za-z0-9_-]{16,128}`).
#[must_use]
pub fn is_plan_token(token: &str) -> bool {
    (16..=128).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// OpenCodex's read-only plan for updating `install` to `version` (`ocx update --plan --json`),
/// under the same PATH its update uses.
#[must_use]
pub fn plan_command(install: &RuntimeInstall, login_path: &str, version: &str) -> String {
    format!(
        "{}exec {} update --plan --json --version {} </dev/null 2>/dev/null\n",
        path_line(bin_dir(&install.kind).as_deref(), login_path),
        sh_quote(&install.command),
        sh_quote(version)
    )
}

/// The command updating `install` to `version` through its own channel, under `login_path`;
/// an OpenCodex package needs `plan_token` from [plan_command]. Err with the reason for an
/// install GOAT does not update.
pub fn update_command(
    install: &RuntimeInstall,
    login_path: &str,
    version: &str,
    plan_token: Option<&str>,
) -> Result<UpdateCommand, String> {
    if let Some(why) = install.refusal() {
        return Err(why);
    }
    let command = sh_quote(&install.command);
    let name = program_of(&install.runtime).unwrap_or(&install.runtime);
    let path = path_line(bin_dir(&install.kind).as_deref(), login_path);
    match &install.kind {
        InstallKind::NpmGlobal {
            prefix,
            package,
            npm,
        } => {
            let spec = format!("{package}@{version}");
            Ok(UpdateCommand {
                label: npm_label(
                    &format!("npm install -g --prefix {prefix} {spec}"),
                    prefix,
                    npm,
                ),
                script: format!(
                    "{path}exec {} install -g --prefix {} --include=optional {} {}\n",
                    sh_quote(npm),
                    sh_quote(prefix),
                    sh_quote(&format!("--allow-scripts={package}")),
                    sh_quote(&spec),
                ),
            })
        }
        InstallKind::NpmMigrate {
            prefix,
            npm,
            from,
            to,
        } => Ok(UpdateCommand {
            label: npm_label(
                &format!(
                    "npm uninstall -g {from} && npm install -g --prefix {prefix} {to}@{version}"
                ),
                prefix,
                npm,
            ),
            script: migrate_script(&path, npm, prefix, from, to, version, &install.version_text),
        }),
        InstallKind::BunGlobal {
            root,
            bun,
            package,
            relink,
        } => Ok(UpdateCommand {
            label: format!("bun add -g {package}@latest (BUN_INSTALL={root})"),
            script: bun_script(&path, root, bun, package, relink.as_ref()),
        }),
        InstallKind::VitePlusGlobal { vp, package } => {
            let spec = if install.runtime == OPENCODEX {
                format!("{package}@{version}")
            } else {
                format!("{package}@latest")
            };
            Ok(UpdateCommand {
                label: format!("vp install -g {spec}"),
                script: format!(
                    "{path}exec {} install -g {} </dev/null\n",
                    sh_quote(vp),
                    sh_quote(&spec)
                ),
            })
        }
        InstallKind::Homebrew { brew, name, cask } => {
            if !is_valid_homebrew_name(name) {
                return Err(format!("invalid Homebrew package name: {name}"));
            }
            let env = "HOMEBREW_NO_AUTO_UPDATE=0; HOMEBREW_NO_ENV_HINTS=1; HOMEBREW_NO_INSTALL_CLEANUP=1; NONINTERACTIVE=1; export HOMEBREW_NO_AUTO_UPDATE HOMEBREW_NO_ENV_HINTS HOMEBREW_NO_INSTALL_CLEANUP NONINTERACTIVE\n";
            if *cask {
                Ok(UpdateCommand {
                    label: format!("brew upgrade --cask {name}"),
                    script: format!(
                        "{path}{env}exec {} upgrade --cask {} </dev/null\n",
                        sh_quote(brew),
                        sh_quote(name)
                    ),
                })
            } else {
                Ok(UpdateCommand {
                    label: format!("brew upgrade {name}"),
                    script: format!(
                        "{path}{env}exec {} upgrade {} </dev/null\n",
                        sh_quote(brew),
                        sh_quote(name)
                    ),
                })
            }
        }
        InstallKind::OpenCodexDesktopHeadless => Ok(UpdateCommand {
            label: "ocx update --desktop --json (OpenCodex Desktop)".to_owned(),
            script: desktop_headless_command(install, login_path, false),
        }),
        InstallKind::SelfUpdating { args, codex_home } => Ok(UpdateCommand {
            label: format!("{name} {}", args.join(" ")),
            script: format!(
                "{path}{}exec {command} {}\n",
                codex_home
                    .as_ref()
                    .map(|home| format!("CODEX_HOME={}; export CODEX_HOME\n", sh_quote(home)))
                    .unwrap_or_default(),
                args.iter()
                    .map(|a| sh_quote(a))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        }),
        // OpenCodex's pinned update, one command through the package's own `ocx` launcher (the npm
        // prefix's bin first on PATH for an npm install); OpenCodex stops, installs, verifies,
        // restarts and rolls back itself ([OCX_PINNED_SINCE]).
        // Bound to the plan OpenCodex just made (`--expect-plan`): it refuses (plan-changed) if the
        // install or its runtime changed since.
        InstallKind::OpenCodexPackage { installer, .. } => {
            let Some(token) = plan_token.filter(|t| is_plan_token(t)) else {
                return Err("an OpenCodex update needs the token of its plan".to_owned());
            };
            Ok(UpdateCommand {
                label: format!("ocx update --yes --json --version {version} ({installer} install)"),
                script: format!(
                    "{path}exec {command} update --yes --json --version {} --expect-plan {}\n",
                    sh_quote(version),
                    sh_quote(token)
                ),
            })
        }
        kind => Err(kind
            .refusal()
            .unwrap_or("GOAT does not update this install.")
            .to_owned()),
    }
}

/// What GOAT says about a program with [NoVersion::Held]. Shell scripts print it between single quotes.
pub const MACOS_ASKS: &str = "macOS asks before it opens this program. Start it once on that Mac and press Open. Without an Open button, allow it in System Settings under Privacy & Security.";

/// Reads `install`'s version again, under the same PATH its update used. An update can bring a file that macOS asks about first.
#[must_use]
pub fn version_command(install: &RuntimeInstall, login_path: &str) -> String {
    let command = sh_quote(&install.command);
    format!(
        "{}{WITHIN_SH}goat_held {command} && {{ echo '{MACOS_ASKS}' >&2; exit 1; }}\n\
exec {command} --version </dev/null\n",
        path_line(bin_dir(&install.kind).as_deref(), login_path),
    )
}

fn npm_label(action: &str, prefix: &str, npm: &str) -> String {
    if npm == format!("{prefix}/bin/npm") {
        format!("{action} (the npm in {prefix})")
    } else {
        format!("{action} (the npm on the login PATH, {npm})")
    }
}

/// #4751: uninstall the renamed package, install its successor in the same prefix, and put the old
/// one back (at the version it had) when the install fails. npm has no transaction across two
/// packages, so every outcome is said on stderr and the exit code is the failing step's.
fn migrate_script(
    path: &str,
    npm: &str,
    prefix: &str,
    from: &str,
    to: &str,
    version: &str,
    old_version_text: &str,
) -> String {
    let old = version_triple(old_version_text)
        .map(|[a, b, c]| format!("{from}@{a}.{b}.{c}"))
        .unwrap_or_else(|| from.to_owned());
    let spec = format!("{to}@{version}");
    format!(
        "{path}npm={npm}; pre={prefix}\n\
if \"$npm\" uninstall -g --prefix \"$pre\" {from_q}; then :; else\n\
  st=$?\n\
  echo \"GOAT: npm uninstall -g {from} failed (exit $st); nothing new was installed, and {from} may be partly removed. Check again.\" >&2\n\
  exit \"$st\"\n\
fi\n\
\"$npm\" install -g --prefix \"$pre\" --include=optional {allow} {spec_q} && exit 0\n\
st=$?\n\
echo \"GOAT: installing {spec} failed (exit $st); putting {old} back.\" >&2\n\
if \"$npm\" install -g --prefix \"$pre\" --include=optional {old_q} >&2; then\n\
  echo \"GOAT: {old} is installed again.\" >&2\n\
else\n\
  echo \"GOAT: reinstalling {old} failed too; neither package is installed in $pre now.\" >&2\n\
fi\n\
exit \"$st\"\n",
        npm = sh_quote(npm),
        prefix = sh_quote(prefix),
        from_q = sh_quote(from),
        allow = sh_quote(&format!("--allow-scripts={to}")),
        spec_q = sh_quote(&spec),
        old_q = sh_quote(&old),
    )
}

/// #4747: `bun add -g <package>@latest` (GOAT 1 maintenanceResolver.ts:462-474 keeps `@latest`:
/// bun refuses an exact pin inside its minimumReleaseAge). A legacy link bun cannot replace (EEXIST)
/// is moved aside first, only while it still points where the check saw it, and put back when bun
/// fails or does not link the command again.
fn bun_script(
    path: &str,
    root: &str,
    bun: &str,
    package: &str,
    relink: Option<&(String, String)>,
) -> String {
    let head = format!("{path}BUN_INSTALL={}; export BUN_INSTALL\n", sh_quote(root));
    let add = format!(
        "{} add -g {}",
        sh_quote(bun),
        sh_quote(&format!("{package}@latest"))
    );
    let Some((link, target)) = relink else {
        return format!("{head}exec {add} </dev/null\n");
    };
    format!(
        "{head}link={link}; want={target}\n\
if [ ! -L \"$link\" ] || [ \"$(readlink \"$link\")\" != \"$want\" ]; then\n\
  echo \"GOAT: $link changed since the check; check again.\" >&2\n\
  exit 1\n\
fi\n\
aside=\"$link.goat-aside.$$\"\n\
mv \"$link\" \"$aside\" || exit 1\n\
trap 'if [ ! -e \"$link\" ] && [ ! -L \"$link\" ]; then mv \"$aside\" \"$link\"; fi; exit 143' HUP INT TERM\n\
{add} </dev/null\n\
st=$?\n\
trap - HUP INT TERM\n\
if [ -e \"$link\" ] || [ -L \"$link\" ]; then\n\
  if [ \"$st\" -eq 0 ]; then rm -f \"$aside\"; exit 0; fi\n\
  echo \"GOAT: bun add failed (exit $st) after linking $link; the old link is kept at $aside.\" >&2\n\
  exit \"$st\"\n\
fi\n\
mv \"$aside\" \"$link\"\n\
if [ \"$st\" -eq 0 ]; then\n\
  echo \"GOAT: bun add finished but did not link $link; the old link was put back.\" >&2\n\
  exit 1\n\
fi\n\
exit \"$st\"\n",
        link = sh_quote(link),
        target = sh_quote(target),
    )
}

/// The loopback proxy address a failed command could not connect to (`connect ECONNREFUSED
/// 127.0.0.1:10200`): any 127.0.0.0/8 address, `localhost`, `::1` or `[::1]` (#4748).
#[must_use]
pub fn loopback_refused(output: &str) -> Option<String> {
    output.match_indices("ECONNREFUSED").find_map(|(at, word)| {
        let token = output[at + word.len()..]
            .split_whitespace()
            .next()?
            .trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '\'' | '"'))
            .trim_end_matches('.');
        let host = if let Some(rest) = token.strip_prefix('[') {
            rest.split(']').next()?
        } else if token.matches(':').count() > 1 {
            token.rsplit_once(':').map_or(token, |(host, _)| host)
        } else {
            token.split(':').next()?
        };
        let host = host.to_ascii_lowercase();
        let loopback = host == "localhost"
            || host == "::1"
            || host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback());
        loopback.then(|| token.to_owned())
    })
}

/// Claude Code reads `env.HTTPS_PROXY` from `~/.claude/settings.json` itself, so a dead loopback
/// proxy there fails `claude update` whatever GOAT's environment says (#4748). This retry runs the
/// same native update once with a fresh, empty `CLAUDE_CONFIG_DIR` (removed afterwards) and no
/// proxy variables; the person's `~/.claude` is never read or written. None for any other install.
#[must_use]
pub fn claude_direct_retry(install: &RuntimeInstall, login_path: &str) -> Option<UpdateCommand> {
    if install.runtime != "claude" || !matches!(install.kind, InstallKind::SelfUpdating { .. }) {
        return None;
    }
    Some(UpdateCommand {
        label: "claude update (again, without the proxy in its settings)".to_owned(),
        script: format!(
            "{}cfg=$(mktemp -d \"${{TMPDIR:-/tmp}}/goat-claude-update.XXXXXX\") || exit 1\n\
trap 'rm -rf \"$cfg\"' EXIT\n\
CLAUDE_CONFIG_DIR=$cfg; export CLAUDE_CONFIG_DIR\n\
unset HTTPS_PROXY HTTP_PROXY ALL_PROXY https_proxy http_proxy all_proxy\n\
{} update </dev/null\n",
            path_line(None, login_path),
            sh_quote(&install.command)
        ),
    })
}

/// What a Claude update that failed through a refused loopback proxy says, with the direct
/// retry's own failure (#4748).
#[must_use]
pub fn claude_proxy_failure(address: &str, retry_failure: &str) -> String {
    format!(
        "Claude Code could not reach its download server: the proxy at {address} refused the connection. Claude Code also reads HTTPS_PROXY from the env block of ~/.claude/settings.json, so check that proxy there (GOAT does not change that file). A retry without the proxy failed too: {retry_failure}"
    )
}

/// The one result object `ocx update --desktop [--check] --json` prints (OpenCodex 2.100.4+,
/// src/desktop-update/headless.ts `ocx.desktop.headless-update/1`). Exit codes: 0 done or up to date;
/// 1 nothing installed; 2 installed but the old runtime still serves; 3 uncertain; 64 usage (also
/// what an OpenCodex without a headless Desktop updater on this OS answers).
pub const DESKTOP_HEADLESS_SCHEMA: &str = "ocx.desktop.headless-update/1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopHeadless {
    pub outcome: String,
    pub installed_version: String,
    pub target_version: Option<String>,
    /// `platform`: `windows`, `macos` or `linux`, when it said.
    pub platform: Option<String>,
    /// `runtime.version`: the version the running proxy serves, when one answered.
    pub serving_version: Option<String>,
    pub message: String,
}

/// Reads the last `ocx.desktop.headless-update/1` object on stdout.
#[must_use]
pub fn parse_desktop_headless(stdout: &str) -> Option<DesktopHeadless> {
    let value = stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .find(|v| {
            v.get("schema").and_then(serde_json::Value::as_str) == Some(DESKTOP_HEADLESS_SCHEMA)
        })?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Some(DesktopHeadless {
        outcome: text("outcome")?,
        installed_version: text("installedVersion").unwrap_or_default(),
        target_version: text("targetVersion"),
        platform: text("platform"),
        serving_version: value
            .pointer("/runtime/version")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        message: text("message").unwrap_or_default(),
    })
}

/// `<ocx> update --desktop [--check] --json` under the login PATH, for an OpenCodex Desktop
/// install's own `ocx`.
#[must_use]
pub fn desktop_headless_command(install: &RuntimeInstall, login_path: &str, check: bool) -> String {
    format!(
        "{}exec {} update --desktop{} --json </dev/null\n",
        path_line(None, login_path),
        sh_quote(&install.command),
        if check { " --check" } else { "" }
    )
}

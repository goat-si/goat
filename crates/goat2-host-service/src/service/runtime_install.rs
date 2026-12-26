//! Which install a runtime binary belongs to, and that install's own update channel.
//!
//! The fleet updater used to run `npm install -g <pkg>`, `agy update` or `ocx update --yes --json`
//! by bare name: over a non-login SSH shell `agy` was not on PATH, an npm command could land on a
//! standalone Codex, and OpenCodex refused its npm and Desktop installs on stdout, which read as
//! an empty error. Here one probe script reports facts about every candidate binary (the path the
//! provider probe recorded, the PATH lookup under the host's recorded login-shell PATH, OpenCodex
//! Desktop's shim and app, the login npm's global OpenCodex) and [classify] decides the install
//! kind from the resolved real path, as GOAT 1 does (packages/provider-core/src/server/
//! maintenanceResolver.ts:380-560, maintenanceCommandPaths.ts:91-108 and the native updaters in
//! apps/server/src/provider/Drivers/CodexDriver.ts:96-108, ClaudeMaintenance.ts:28-41,
//! packages/provider-opencode/src/server/driver.ts:131-140 @ 916b5ccc1b2). An install whose kind
//! cannot be proven is refused with the reason, never guessed.
//!
//! The serving host records its login-shell PATH and the binaries its provider probes resolved in
//! `<data dir>/runtime-locations` ([write_record]); the probe and every update run with that PATH and
//! absolute paths, locally and over SSH, so the SSH shell's own PATH is never used for an update.

use std::path::Path;

use super::fleet_latest::{RuntimePlatform, parse_remote_platform};

/// File in the host's data dir holding its login-shell PATH and provider binaries.
pub const RECORD_FILE: &str = "runtime-locations";
const RECORD_HEADER: &str = "goat2-runtime-locations 1";

/// Runtime name -> the program a PATH lookup finds.
pub const RUNTIME_PROGRAMS: &[(&str, &str)] = &[
    ("codex", "codex"),
    ("claude", "claude"),
    ("agy", "agy"),
    // Cursor's standalone CLI (`agent`, older installs only `cursor-agent`, install_recipes.rs), never
    // the Cursor IDE launcher `cursor` (#4749).
    ("cursor", "agent"),
    ("opencode", "opencode"),
    ("pi", "pi"),
    // xAI's Grok CLI and OmO (GOAT 1 ProviderHostSyncRecipes.ts:66-140, install_recipes.rs).
    ("grok", "grok"),
    ("omo", "omo"),
    (OPENCODEX, "ocx"),
];

/// Every program name a runtime's CLI answers to, in lookup order: [RUNTIME_PROGRAMS]'s program
/// first. Cursor's installer links `agent` and `cursor-agent` to the same binary; older installs
/// have only `cursor-agent` (GOAT 1 provider-cursor, install_recipes.rs `aliases`).
#[must_use]
pub(crate) fn program_aliases(runtime: &str) -> &'static [&'static str] {
    if runtime == "cursor" {
        return &["agent", "cursor-agent"];
    }
    RUNTIME_PROGRAMS
        .iter()
        .find(|(r, _)| *r == runtime)
        .map_or(&[], |(_, program)| std::slice::from_ref(program))
}

pub const OPENCODEX: &str = "opencodex";
/// The OpenCodex Desktop app when a machine also has an OpenCodex CLI package install.
pub const OPENCODEX_DESKTOP: &str = "opencodex-desktop";
const OPENCODEX_PACKAGE: &str = "@bitkyc08/opencodex";
const DESKTOP_SHIM_MARKER: &str = "# OpenCodex Desktop ocx shim v1";

/// The provider driver whose probed binary is this runtime's.
#[must_use]
pub fn runtime_for_driver(driver: &str) -> Option<&'static str> {
    match driver {
        "codex" => Some("codex"),
        "claudeAgent" => Some("claude"),
        "antigravity" => Some("agy"),
        "cursor" => Some("cursor"),
        "opencode" => Some("opencode"),
        "pi" => Some("pi"),
        "grok" => Some("grok"),
        "omo" => Some("omo"),
        _ => None,
    }
}

pub(crate) fn program_of(runtime: &str) -> Option<&'static str> {
    RUNTIME_PROGRAMS
        .iter()
        .find(|(r, _)| *r == runtime)
        .map(|(_, p)| *p)
}

pub(crate) fn npm_package(runtime: &str) -> Option<&'static str> {
    match runtime {
        "codex" => Some("@openai/codex"),
        "claude" => Some("@anthropic-ai/claude-code"),
        "opencode" => Some("opencode-ai"),
        // GOAT 1 provider-pi profile.ts; GOAT 2's Pi extension imports it from the person's install.
        "pi" => Some("@earendil-works/pi-coding-agent"),
        // The npm packages GOAT's own install recipes use (install_recipes.rs).
        "grok" => Some("@xai-official/grok"),
        "omo" => Some("omo-ai"),
        OPENCODEX => Some(OPENCODEX_PACKAGE),
        _ => None,
    }
}

/// Pi's earlier npm package: deprecated on npm in favour of `@earendil-works/pi-coding-agent` and no
/// longer released. Both install a `pi` command, so npm will not put the new one over it.
pub(crate) const DEPRECATED_PI_PACKAGE: &str = "@mariozechner/pi-coding-agent";

// ---------------------------------------------------------------------------------------------
// The record a serving host keeps
// ---------------------------------------------------------------------------------------------

#[path = "runtime_install_record.rs"]
mod record;
pub use record::{
    RuntimeLocations, is_absolute_record_path, parse_record, render_record, write_record,
};

#[path = "runtime_install_probe.rs"]
mod probe;
pub use probe::{fenced_probe_script, probe_script, sh_quote};

/// Where a candidate binary was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The binary the host's provider probe resolved.
    Provider,
    /// The first match on the recorded login-shell PATH.
    Path,
    /// A later working executable on the login PATH.
    Next,
    /// OpenCodex Desktop's terminal command (`~/.opencodex-desktop/bin/ocx`).
    Desktop,
    /// OpenCodex in the global packages of the npm on the login PATH.
    Npm,
    /// OpenCodex Remote Link's lightweight agent (`ocx-child`), planted by the linking Home.
    LinkChild,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmFacts {
    pub prefix: String,
    pub npm_present: bool,
    /// What `<prefix>/bin/npm prefix -g` printed (real path), empty when it did not answer.
    pub reported_prefix: String,
    /// Windows: the node.exe and npm-cli.js whose `prefix -g` was asked (GOAT starts no
    /// `npm.cmd`); None on POSIX, where `<prefix>/bin/npm` is the npm.
    pub node: Option<String>,
    pub npm_cli: Option<String>,
    /// POSIX: the npm first on the login PATH (absolute), for a prefix without its own
    /// `bin/npm` (#4746: `npm install -g --prefix ~/.local` with the system npm).
    pub path_npm: Option<String>,
    /// POSIX: whether this user may write `<prefix>/lib/node_modules` and `<prefix>/bin`.
    pub writable: bool,
}

/// A binary in a Bun global bin folder (`<root>/bin`, `<root>` = `$BUN_INSTALL` or `~/.bun`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BunFacts {
    /// `<root>` as the command names it (what `BUN_INSTALL` is set to for the update).
    pub root: String,
    /// `<root>` resolved, to compare with the binary's real path.
    pub root_real: String,
    /// The bun that updates it: `<root>/bin/bun`, else bun on the login PATH; empty when none.
    pub bun: String,
    /// The command's symlink target as written (`readlink`), empty when it is no symlink.
    pub link: String,
    /// The `name` in the package.json of the package the real path sits in.
    pub package_name: String,
}

/// A binary managed by Vite+ (`~/.vite-plus` or `~/.local/share/vite-plus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VitePlusFacts {
    /// Absolute path to the `vp` executable, empty when none was found.
    pub vp: String,
    /// The `name` in the package.json when the real path sits in `lib/node_modules`, else empty.
    pub package_name: String,
}

/// One binary the probe found, with what is known about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub runtime: String,
    pub source: Source,
    pub command: String,
    pub real: String,
    /// First line of `--version`, when the probe ran it.
    pub version_text: String,
    pub npm: Option<NpmFacts>,
    /// The bundled CLI an OpenCodex Desktop shim runs.
    pub desktop_cli: Option<String>,
    /// Set when the command sits in a Bun global bin folder.
    pub bun: Option<BunFacts>,
    /// Set when the command sits in a Vite+ home or XDG data folder.
    pub vite_plus: Option<VitePlusFacts>,
    /// Absolute path to `brew` when the real path sits in Homebrew's Cellar or Caskroom.
    pub brew: Option<String>,
    /// True when `<cmd> --version` exited 0 with empty stdout and stderr (e.g. wrapper swallowed SIGKILL).
    pub empty_version_exit_zero: bool,
    /// What an `ocx-child` answered to `status --json`; set only for an `ocx-child`.
    pub link_child: Option<LinkChildStatus>,
    /// Whether this user may write the binary and its owning directory in place (`None` when not
    /// probed).
    pub writable: Option<bool>,
    /// Found by the Windows probe (runtime_install_windows), classified by its rules.
    pub windows: bool,
}

/// What OpenCodex Remote Link's `ocx-child status --json` says (OpenCodex native/ocx-child/src/
/// cli.rs `cmd_status`); None where it did not answer or the field was missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkChildStatus {
    /// `runtimeRole`: `client` while attached to a Home's link, `standalone` when not.
    pub attached: Option<bool>,
    /// `proxy.running`: its relay answers its own `/healthz` as this attachment's.
    pub running: Option<bool>,
    /// `listen.port`: the loopback port Codex is pointed at.
    pub port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub path: String,
    pub version: Option<String>,
}

/// Everything one run of [probe_script] reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeFacts {
    /// The host's record; None when the machine has none (its GOAT never recorded one).
    pub record: Option<RuntimeLocations>,
    pub candidates: Vec<Candidate>,
    pub apps: Vec<DesktopApp>,
    pub platform: Option<RuntimePlatform>,
    /// Further copies of each program on the login PATH after its first match:
    /// (runtime, command, real path).
    pub also: Vec<(String, String, String)>,
}

#[path = "runtime_install_parse.rs"]
mod parse;
pub(crate) use parse::link_child_kind;
#[cfg(test)]
use parse::unquote_sh;
pub use parse::{is_link_child, parse_link_child_status, parse_probe, strip_ansi};

// ---------------------------------------------------------------------------------------------
// Install kinds
// ---------------------------------------------------------------------------------------------

/// How an install is updated, or why GOAT will not update it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// A global npm package: updated by `npm` (the prefix's own `<prefix>/bin/npm`, else the npm on
    /// the login PATH when the prefix is writable) with an explicit `--prefix <prefix>`, so a user
    /// `~/.npmrc` `prefix=` never sends the install somewhere else (#4746).
    NpmGlobal {
        prefix: String,
        package: &'static str,
        npm: String,
    },
    /// A global npm package published under a new name: `from` is uninstalled and `to` installed
    /// in the same prefix with the same npm (#4751, `@mariozechner/pi-coding-agent` ->
    /// `@earendil-works/pi-coding-agent`).
    NpmMigrate {
        prefix: String,
        npm: String,
        from: &'static str,
        to: &'static str,
    },
    /// A Bun global package (`bun add -g`): updated by `bun` with `BUN_INSTALL=<root>` (#4747).
    /// `relink` is (command, its link target) for the legacy `<root>/bin/<tool>` ->
    /// `../../node_modules/<package>/...` link, which bun cannot replace (EEXIST): it is moved aside
    /// for the update and put back when bun fails.
    BunGlobal {
        root: String,
        bun: String,
        package: &'static str,
        relink: Option<(String, String)>,
    },
    /// A Vite+ (`vp`) global package: updated by `<vp> install -g <package>@latest` (or exact
    /// `<package>@<version>` for OpenCodex).
    VitePlusGlobal { vp: String, package: &'static str },
    /// A Homebrew formula (`Cellar/<name>/...`) or cask (`Caskroom/<name>/...`): updated by
    /// `<brew> upgrade [--cask] <name>` with non-interactive environment.
    Homebrew {
        brew: String,
        name: String,
        cask: bool,
    },
    /// A global npm package on Windows: updated by running `node` with `npm_cli` (the npm whose
    /// `prefix -g` is `prefix`), no shell (runtime_install_windows).
    WindowsNpm {
        prefix: String,
        package: &'static str,
        node: String,
        npm_cli: String,
    },
    /// The CLI updates itself in place, like GOAT 1's native updaters.
    /// A standalone Codex updates the install its `CODEX_HOME` names, so `codex_home` is the home
    /// owning this executable (GOAT 1 CodexDriver.ts:78-107), never an account home the host set.
    SelfUpdating {
        args: &'static [&'static str],
        codex_home: Option<String>,
    },
    /// An OpenCodex package install; OpenCodex's own `ocx update` updates it.
    OpenCodexPackage {
        installer: &'static str,
        npm_prefix: Option<String>,
    },
    /// The OpenCodex Desktop app owns this install; only its own updater updates it.
    OpenCodexDesktop,
    /// An OpenCodex Desktop install whose own `ocx` answered `update --desktop --check --json`:
    /// GOAT runs its headless updater (`ocx update --desktop --json`, OpenCodex 2.100.4+ on a
    /// Windows MSI install) instead of leaving it to the app.
    OpenCodexDesktopHeadless,
    /// OpenCodex Remote Link's lightweight agent (`ocx-child`): the Home that linked this machine
    /// planted it and replaces it, so GOAT only shows it.
    OpenCodexLinkChild(LinkChildStatus),
    /// Another product owns this executable name.
    OtherProgram(String),
    /// GOAT does not update this install; the reason says who does.
    Refused(String),
}

impl InstallKind {
    /// A CLI that updates itself with `args`.
    #[must_use]
    pub fn native(args: &'static [&'static str]) -> Self {
        Self::SelfUpdating {
            args,
            codex_home: None,
        }
    }

    /// Why GOAT does not update this install, None when it does.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        match self {
            Self::Refused(reason) | Self::OtherProgram(reason) => Some(reason),
            Self::OpenCodexDesktop => Some(DESKTOP_MANAGED),
            Self::OpenCodexLinkChild(_) => Some(LINK_CHILD_MANAGED),
            _ => None,
        }
    }
}

pub const DESKTOP_MANAGED: &str =
    "Managed by OpenCodex Desktop: update it with Check for Updates\u{2026} in the app.";
/// Why GOAT leaves OpenCodex Remote Link's `ocx-child` alone: the Home that linked the machine plants
/// it (and plants a new one when it links again), and its `--version` is the link protocol it speaks
/// (OpenCodex native/ocx-child `OCX_PROTOCOL_COMPAT_VERSION`), not an OpenCodex release.
pub const LINK_CHILD_MANAGED: &str = "Managed by OpenCodex Remote Link: this is its lightweight agent (ocx-child), planted by the OpenCodex Home that linked this machine, which replaces it when it links again. Its version is the link protocol it speaks, not an OpenCodex release, so GOAT does not update it.";

/// [LINK_CHILD_MANAGED] with what `ocx-child status --json` reported.
#[must_use]
pub fn link_child_refusal(status: &LinkChildStatus) -> String {
    let state = match (status.attached, status.running, status.port) {
        (Some(true), Some(true), Some(port)) => {
            format!(" It is attached to a Home's link and its proxy runs on port {port}.")
        }
        (Some(true), Some(true), None) => {
            " It is attached to a Home's link and its proxy runs.".to_owned()
        }
        (Some(true), Some(false), _) => {
            " It is attached to a Home's link, but its proxy is not running.".to_owned()
        }
        (Some(true), None, _) => " It is attached to a Home's link.".to_owned(),
        (Some(false), ..) => " It is not attached to a Home's link.".to_owned(),
        (None, ..) => String::new(),
    };
    format!("{LINK_CHILD_MANAGED}{state}")
}
/// OpenCodex's pinned update (contract `update.orchestrated/1`, `ocx update --yes --json --version
/// <v>`) exists since 2.97.0 for npm, pnpm and bun installs, run through the package's own `ocx`
/// launcher (OpenCodex bin/ocx.mjs applyNodeOrchestratedUpdate for npm/pnpm, the Bun entry for bun).
pub const OCX_PINNED_SINCE: [u64; 3] = [2, 97, 0];

/// Why an OpenCodex older than [OCX_PINNED_SINCE] is not updated: it takes no exact version.
#[must_use]
pub fn ocx_too_old(version_text: &str) -> String {
    let version = if version_text.trim().is_empty() {
        "of unknown version"
    } else {
        version_text.trim()
    };
    format!(
        "OpenCodex here ({version}) cannot update itself to an exact version; that needs OpenCodex 2.97.0 or newer. Update OpenCodex manually once on that machine (ocx update), then GOAT can update it."
    )
}

/// The first `x.y.z` in a version text (`opencodex 2.100.12` -> [2, 100, 12]), ignoring ANSI
/// escape sequences.
#[must_use]
pub fn version_triple(text: &str) -> Option<[u64; 3]> {
    let clean = strip_ansi(text);
    clean
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find_map(|word| {
            let mut parts = word.split('.');
            let mut out = [0u64; 3];
            for slot in &mut out {
                *slot = parts.next()?.parse().ok()?;
            }
            Some(out)
        })
}

pub const GOAT1_MANAGED: &str = "Managed by GOAT 1: this OpenCodex is the release GOAT 1 installed under ~/.local/share/goat/opencodex, and GOAT 1 updates it.";

#[path = "runtime_install_classify.rs"]
mod classify;
pub(crate) use classify::is_valid_homebrew_name;
pub use classify::{classify, is_cursor_ide_launcher, is_grok_cli, npm_global_prefix};
use classify::{is_desktop_path, is_non_cursor_path};

/// One install the fleet updater shows as one row, updatable or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeInstall {
    /// Row runtime: the runtime, or [OPENCODEX_DESKTOP] for OpenCodex's second row.
    pub row: String,
    pub runtime: String,
    pub command: String,
    /// The command's resolved real path (empty for an app bundle row).
    pub real: String,
    pub version_text: String,
    /// True when `<command> --version` exited 0 with empty stdout and stderr.
    pub empty_version_exit_zero: bool,
    pub kind: InstallKind,
    /// Other copies of the same program on the login PATH, after this one (commands).
    pub shadowed: Vec<String>,
    /// Whether this is the first copy on the login PATH (false: the provider's own binary, which
    /// another copy precedes on PATH).
    pub first_on_path: bool,
}

impl RuntimeInstall {
    /// Why GOAT does not update this install, None when it does: its kind's refusal, or for an
    /// OpenCodex package an installed version without the pinned update ([OCX_PINNED_SINCE]).
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        if let InstallKind::OpenCodexLinkChild(status) = &self.kind {
            return Some(link_child_refusal(status));
        }
        if let Some(why) = self.kind.refusal() {
            return Some(why.to_owned());
        }
        match &self.kind {
            InstallKind::OpenCodexPackage { .. }
                if version_triple(&self.version_text).is_none_or(|v| v < OCX_PINNED_SINCE) =>
            {
                Some(ocx_too_old(&self.version_text))
            }
            _ => None,
        }
    }

    /// What makes this the same install between a check and an update: where its command is,
    /// what it resolves to, and how it updates.
    #[must_use]
    pub fn identity(&self) -> String {
        format!("{}\0{}\0{:?}", self.command, self.real, self.kind)
    }
}

fn install_of(row: &str, cand: &Candidate) -> RuntimeInstall {
    RuntimeInstall {
        row: row.to_owned(),
        runtime: cand.runtime.clone(),
        command: cand.command.clone(),
        real: cand.real.clone(),
        version_text: cand.version_text.clone(),
        empty_version_exit_zero: cand.empty_version_exit_zero,
        kind: classify(&cand.runtime, cand),
        shadowed: Vec::new(),
        first_on_path: true,
    }
}

fn app_install(row: &str, app: &DesktopApp) -> RuntimeInstall {
    RuntimeInstall {
        row: row.to_owned(),
        runtime: OPENCODEX.to_owned(),
        command: app.path.clone(),
        real: String::new(),
        version_text: app.version.clone().unwrap_or_default(),
        empty_version_exit_zero: false,
        kind: InstallKind::OpenCodexDesktop,
        shadowed: Vec::new(),
        first_on_path: true,
    }
}

/// The rows of one machine: per runtime the binary GOAT's provider runs (else the login PATH's
/// first match), and for OpenCodex its CLI package install and its Desktop app as separate rows
/// ([OPENCODEX] is the CLI when there is one, [OPENCODEX_DESKTOP] the app beside it).
#[must_use]
pub fn installs(facts: &ProbeFacts) -> Vec<RuntimeInstall> {
    let mut out = Vec::new();
    let is_skipped_cursor =
        |c: &Candidate| c.runtime == "cursor" && (is_cursor_ide_launcher(c) || is_grok_cli(c));
    for (runtime, _) in RUNTIME_PROGRAMS {
        let of = |source: Source| {
            facts
                .candidates
                .iter()
                .find(|c| c.runtime == *runtime && c.source == source && !is_skipped_cursor(c))
        };
        if *runtime != OPENCODEX {
            if let Some(chosen) = of(Source::Provider)
                .or_else(|| of(Source::Path))
                .or_else(|| of(Source::Next))
            {
                let cand = working_candidate(chosen, facts, runtime);
                let mut install = install_of(runtime, cand);
                with_other_copies(&mut install, facts, of(Source::Path));
                out.push(install);
            }
            continue;
        }
        let path = of(Source::Path);
        let desktop = path
            .filter(|c| is_desktop_path(c))
            .or_else(|| of(Source::Desktop));
        let cli = path
            .filter(|c| !is_desktop_path(c))
            .or_else(|| of(Source::Npm).filter(|c| !is_desktop_path(c)))
            .map(|chosen| working_candidate(chosen, facts, runtime));
        match (cli, desktop) {
            (Some(cli), Some(desktop)) => {
                let mut install = install_of(OPENCODEX, cli);
                with_other_copies(&mut install, facts, path);
                out.push(install);
                if desktop.real.is_empty() || desktop.real != cli.real {
                    out.push(install_of(OPENCODEX_DESKTOP, desktop));
                }
            }
            (Some(cli), None) => {
                let mut install = install_of(OPENCODEX, cli);
                with_other_copies(&mut install, facts, path);
                out.push(install);
                if let Some(app) = facts.apps.first() {
                    out.push(app_install(OPENCODEX_DESKTOP, app));
                }
            }
            (None, Some(desktop)) => out.push(install_of(OPENCODEX, desktop)),
            (None, None) => {
                if let Some(app) = facts.apps.first() {
                    out.push(app_install(OPENCODEX, app));
                } else if let Some(child) = of(Source::LinkChild) {
                    // OpenCodex Remote Link's agent, only where no OpenCodex install is: the
                    // cached copy beside a full install is not what runs (cc-01/03/04/05).
                    out.push(install_of(OPENCODEX, child));
                }
            }
        }
    }
    out
}

fn working_candidate<'a>(
    chosen: &'a Candidate,
    facts: &'a ProbeFacts,
    runtime: &str,
) -> &'a Candidate {
    let is_skipped_cursor =
        |c: &Candidate| runtime == "cursor" && (is_cursor_ide_launcher(c) || is_grok_cli(c));
    // When another product owns the first alias (e.g. Grok's `agent` shadowing `cursor-agent`),
    // prefer a genuine copy found on PATH or via a later alias (`Source::Next`).
    if matches!(classify(runtime, chosen), InstallKind::OtherProgram(_))
        && let Some(real_copy) = facts.candidates.iter().find(|c| {
            c.runtime == runtime
                && matches!(c.source, Source::Path | Source::Next)
                && !is_skipped_cursor(c)
                && !matches!(classify(runtime, c), InstallKind::OtherProgram(_))
        })
    {
        return real_copy;
    }
    if !chosen.version_text.is_empty() {
        return chosen;
    }
    facts
        .candidates
        .iter()
        .find(|c| {
            c.runtime == runtime
                && c.source == Source::Path
                && !is_skipped_cursor(c)
                && !c.version_text.is_empty()
                && !matches!(classify(runtime, c), InstallKind::OtherProgram(_))
        })
        .or_else(|| {
            facts.candidates.iter().find(|c| {
                c.runtime == runtime
                    && c.source == Source::Next
                    && !is_skipped_cursor(c)
                    && !c.version_text.is_empty()
                    && !matches!(classify(runtime, c), InstallKind::OtherProgram(_))
            })
        })
        .unwrap_or(chosen)
}

/// True when two Windows paths are sibling npm shims in the exact same directory for the same
/// command stem (e.g. `AppData\Roaming\npm\ocx` and `AppData\Roaming\npm\ocx.cmd` or `.ps1`),
/// which belong to one npm global package install rather than shadowing each other.
pub(crate) fn same_windows_npm_shim_pair(a: &str, b: &str) -> bool {
    if !super::runtime_install_windows::is_windows_absolute(a)
        || !super::runtime_install_windows::is_windows_absolute(b)
    {
        return false;
    }
    let split = |p: &str| -> Option<(String, String, String)> {
        let norm = super::runtime_install_windows::normalized(p);
        let (dir, file) = norm.rsplit_once('/')?;
        let (stem, ext) = match file.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, e),
            _ => (file, ""),
        };
        Some((dir.to_owned(), stem.to_owned(), ext.to_owned()))
    };
    let (Some((dir_a, stem_a, ext_a)), Some((dir_b, stem_b, ext_b))) = (split(a), split(b)) else {
        return false;
    };
    let shim_ext = |e: &str| matches!(e, "" | "cmd" | "ps1");
    dir_a == dir_b
        && stem_a == stem_b
        && shim_ext(&ext_a)
        && shim_ext(&ext_b)
        && (ext_a == "cmd" || ext_b == "cmd")
}

/// Records the other copies of `install`'s program on the login PATH (the PATH's first match when
/// the install is the provider's own binary, then every later match), each once and never the
/// install itself. A refused install first on PATH says so: updating a copy further down would
/// not change what runs (cc-09, 2026-12-05: an npm Codex below ~/.local/bin/codex).
fn with_other_copies(install: &mut RuntimeInstall, facts: &ProbeFacts, first: Option<&Candidate>) {
    let same = |command: &str, real: &str| {
        command == install.command
            || (!real.is_empty() && real == install.real)
            || same_windows_npm_shim_pair(command, &install.command)
    };
    let mut others: Vec<(String, String)> = Vec::new();
    install.first_on_path = first.is_none_or(|c| same(&c.command, &c.real));
    let copies = first
        .map(|c| (c.command.as_str(), c.real.as_str()))
        .into_iter()
        .chain(
            facts
                .also
                .iter()
                .filter(|(runtime, _, _)| *runtime == install.runtime)
                .map(|(_, command, real)| (command.as_str(), real.as_str())),
        );
    for (command, real) in copies {
        if install.runtime == "cursor" && is_non_cursor_path(command, real) {
            continue;
        }
        // One entry per file: /usr/bin/codex and /bin/codex (a /bin symlink) are the same copy.
        let known = others
            .iter()
            .any(|(c, r)| c == command || (!real.is_empty() && r == real));
        if !same(command, real) && !known {
            others.push((command.to_owned(), real.to_owned()));
        }
    }
    let others: Vec<String> = others.into_iter().map(|(command, _)| command).collect();
    if let InstallKind::Refused(why) = &install.kind
        && !others.is_empty()
    {
        install.kind = InstallKind::Refused(if install.first_on_path {
            format!(
                "{why} It is first on PATH, so updating another copy ({}) would not change what runs.",
                others.join(", ")
            )
        } else {
            format!(
                "{why} It is the copy GOAT's provider runs; other copies on the login PATH ({}) would not change that.",
                others.join(", ")
            )
        });
    }
    install.shadowed = others;
}

#[path = "runtime_install_update.rs"]
mod update;
pub use update::*;

#[cfg(test)]
#[path = "runtime_install_tests.rs"]
pub(crate) mod tests;

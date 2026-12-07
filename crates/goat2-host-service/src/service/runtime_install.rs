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
    ("cursor", "cursor"),
    ("opencode", "opencode"),
    ("pi", "pi"),
    (OPENCODEX, "ocx"),
];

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

/// What the serving host knows about finding runtimes: its login-shell PATH and the absolute
/// binaries its provider probes resolved, by runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeLocations {
    pub login_path: String,
    pub binaries: Vec<(String, String)>,
}

fn plain_field(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

/// An absolute path as a record keeps it: POSIX, or Windows (a Windows host records its
/// provider binaries as `C:\...`).
fn absolute_field(value: &str) -> bool {
    value.starts_with('/') || super::runtime_install_windows::is_windows_absolute(value)
}

/// The record's text; refuses a value a line format cannot hold.
pub fn render_record(record: &RuntimeLocations) -> Result<String, String> {
    if !plain_field(&record.login_path) {
        return Err("login PATH is empty or has control characters".into());
    }
    let mut out = format!("{RECORD_HEADER}\nPATH\t{}\n", record.login_path);
    for (runtime, path) in &record.binaries {
        if program_of(runtime).is_none() || !plain_field(path) || !absolute_field(path) {
            continue;
        }
        out.push_str(&format!("BIN\t{runtime}\t{path}\n"));
    }
    Ok(out)
}

/// Reads [render_record]'s text (lines a probe echoes back with a `REC\t` prefix are accepted too).
#[must_use]
pub fn parse_record(text: &str) -> Option<RuntimeLocations> {
    let mut record = RuntimeLocations::default();
    for line in text.lines() {
        let line = line.strip_prefix("REC\t").unwrap_or(line);
        let mut fields = line.split('\t');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("PATH"), Some(path), None) if plain_field(path) => {
                record.login_path = path.to_owned();
            }
            (Some("BIN"), Some(runtime), Some(path))
                if program_of(runtime).is_some() && plain_field(path) && absolute_field(path) =>
            {
                record.binaries.push((runtime.to_owned(), path.to_owned()));
            }
            _ => {}
        }
    }
    (!record.login_path.is_empty()).then_some(record)
}

/// Writes the record into `data_dir` (0600, replaced atomically) when its content changed.
pub fn write_record(data_dir: &Path, record: &RuntimeLocations) -> std::io::Result<()> {
    let text = render_record(record).map_err(std::io::Error::other)?;
    let path = data_dir.join(RECORD_FILE);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = data_dir.join(format!(".{RECORD_FILE}.{}.{nanos}.tmp", std::process::id()));
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        // O_CREAT|O_EXCL: never an existing file, never through a symlink; the mode applies.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, &path)
}

// ---------------------------------------------------------------------------------------------
// The probe
// ---------------------------------------------------------------------------------------------

/// POSIX single quotes around `value`.
#[must_use]
pub fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The probe script. `record` names the record file (this machine); `None` finds it through
/// `goat2-host status` on the machine the script runs on. Without a record, this host's own
/// (`local`) PATH already is its login-shell PATH and is kept; a remote machine's gets the user
/// bin dirs so its rows still show versions, but nothing there is offered for update.
/// `app_dirs` are the folders searched for `OpenCodex.app`; `None` means `/Applications` and
/// `~/Applications` (fixture tests pass their own so a machine's real app never joins them).
#[must_use]
pub fn probe_script(
    record: Option<&Path>,
    local: bool,
    app_dirs: Option<&[std::path::PathBuf]>,
) -> String {
    let apps = match app_dirs {
        Some(dirs) => dirs
            .iter()
            .map(|dir| sh_quote(&dir.join("OpenCodex.app").to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" "),
        None => "/Applications/OpenCodex.app \"$HOME/Applications/OpenCodex.app\"".to_owned(),
    };
    let fallback_path = if local {
        ""
    } else {
        "  PATH=\"$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin:$PATH\"\n"
    };
    let record_line = match record {
        Some(path) => format!("rec_file={}\n", sh_quote(&path.to_string_lossy())),
        None => "rec_file=\n\
gh=$(command -v goat2-host 2>/dev/null || true)\n\
[ -n \"$gh\" ] || gh=\"$HOME/.local/bin/goat2-host\"\n\
dd=$(\"$gh\" status </dev/null 2>/dev/null | sed -n 's/.*\"dataDir\":\"\\([^\"\\\\]*\\)\".*/\\1/p' | head -n 1)\n\
[ -n \"$dd\" ] && rec_file=\"$dd/runtime-locations\"\n"
            .to_owned(),
    };
    let programs: String = RUNTIME_PROGRAMS
        .iter()
        .map(|(runtime, program)| format!("{runtime}:{program} "))
        .collect();
    format!(
        "LC_ALL=C; export LC_ALL\n\
tab=$(printf '\\t')\n\
{record_line}\
login_path=\n\
if [ -n \"$rec_file\" ] && [ -f \"$rec_file\" ] && [ \"$(head -n 1 \"$rec_file\")\" = '{RECORD_HEADER}' ]; then\n\
  login_path=$(awk -F'\\t' '$1==\"PATH\"{{print $2; exit}}' \"$rec_file\")\n\
fi\n\
if [ -n \"$login_path\" ]; then\n\
  awk -F'\\t' 'NR>1 && ($1==\"PATH\" || $1==\"BIN\"){{print \"REC\\t\" $0}}' \"$rec_file\"\n\
  PATH=$login_path\n\
else\n\
  printf 'REC_MISSING\\n'\n\
{fallback_path}\
fi\n\
export PATH\n\
resolve() {{\n\
  r=$(realpath \"$1\" 2>/dev/null) && [ -n \"$r\" ] && {{ printf '%s' \"$r\"; return 0; }}\n\
  r=$(readlink -f \"$1\" 2>/dev/null) && [ -n \"$r\" ] && {{ printf '%s' \"$r\"; return 0; }}\n\
  return 1\n\
}}\n\
emit() {{\n\
  rt=$1; src=$2; cmd=$3; prog=$4\n\
  case \"$cmd\" in /*) ;; *) return 0 ;; esac\n\
  [ -f \"$cmd\" ] || return 0\n\
  real=$(resolve \"$cmd\") || real=\n\
  v=\n\
  base=${{cmd##*/}}\n\
  if [ \"$base\" = \"$prog\" ] && [ -x \"$cmd\" ]; then\n\
    v=$(\"$cmd\" --version </dev/null 2>&1 | head -n 1 | tr '\\t\\r\\n' '   ')\n\
  fi\n\
  printf 'CAND\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$rt\" \"$src\" \"$cmd\" \"$real\" \"$v\"\n\
  case \"$real\" in\n\
    */lib/node_modules/*)\n\
      pre=${{real%%/lib/node_modules/*}}\n\
      npm_ok=0; rep=\n\
      if [ -x \"$pre/bin/npm\" ]; then\n\
        npm_ok=1\n\
        rep=$(PATH=\"$pre/bin:$PATH\" \"$pre/bin/npm\" prefix -g </dev/null 2>/dev/null | head -n 1)\n\
        rep_real=$(resolve \"$rep\") && rep=$rep_real\n\
      fi\n\
      printf 'NPM\\t%s\\t%s\\t%s\\t%s\\n' \"$cmd\" \"$pre\" \"$npm_ok\" \"$rep\" ;;\n\
  esac\n\
  if [ -n \"$real\" ] && head -c 4096 \"$real\" 2>/dev/null | head -n 2 | grep -qx '{DESKTOP_SHIM_MARKER}'; then\n\
    cli=$(head -c 16384 \"$real\" | sed -n 's/^_ocx_cli=//p' | head -n 1)\n\
    printf 'SHIM\\t%s\\t%s\\n' \"$cmd\" \"$cli\"\n\
  fi\n\
}}\n\
if [ -n \"$login_path\" ]; then\n\
  awk -F'\\t' 'NR>1 && $1==\"BIN\"{{print $2 \"\\t\" $3}}' \"$rec_file\" | while IFS=\"$tab\" read -r rt p; do\n\
    prog=\n\
    for pair in {programs}; do [ \"${{pair%%:*}}\" = \"$rt\" ] && prog=${{pair#*:}}; done\n\
    emit \"$rt\" provider \"$p\" \"$prog\"\n\
  done\n\
fi\n\
for pair in {programs}; do\n\
  rt=${{pair%%:*}}; prog=${{pair#*:}}\n\
  p=$(command -v \"$prog\" 2>/dev/null || true)\n\
  emit \"$rt\" path \"$p\" \"$prog\"\n\
  if [ -n \"$p\" ]; then\n\
    set -f; old_ifs=$IFS; IFS=:\n\
    for d in $PATH; do\n\
      c=\"$d/$prog\"\n\
      if [ -n \"$d\" ] && [ \"$c\" != \"$p\" ] && [ -f \"$c\" ] && [ -x \"$c\" ]; then\n\
        cr=$(resolve \"$c\") || cr=\n\
        printf 'ALSO\\t%s\\t%s\\t%s\\n' \"$rt\" \"$c\" \"$cr\"\n\
      fi\n\
    done\n\
    IFS=$old_ifs; set +f\n\
  fi\n\
done\n\
emit {OPENCODEX} desktop \"$HOME/.opencodex-desktop/bin/ocx\" ocx\n\
for app in {apps}; do\n\
  if [ -d \"$app\" ]; then\n\
    av=$(/usr/bin/defaults read \"$app/Contents/Info\" CFBundleShortVersionString 2>/dev/null | head -n 1)\n\
    printf 'APP\\t{OPENCODEX}\\t%s\\t%s\\n' \"$app\" \"$av\"\n\
  fi\n\
done\n\
npm_cmd=$(command -v npm 2>/dev/null || true)\n\
if [ -n \"$npm_cmd\" ]; then\n\
  nreal=$(resolve \"$npm_cmd\") || nreal=\n\
  npre=\n\
  case \"$nreal\" in\n\
    */lib/node_modules/npm/bin/npm-cli.js) npre=${{nreal%/lib/node_modules/npm/bin/npm-cli.js}} ;;\n\
    */bin/npm) npre=${{nreal%/bin/npm}} ;;\n\
  esac\n\
  if [ -n \"$npre\" ] && [ -f \"$npre/lib/node_modules/{OPENCODEX_PACKAGE}/package.json\" ]; then\n\
    emit {OPENCODEX} npm \"$npre/bin/ocx\" ocx\n\
  fi\n\
fi\n\
{platform}\n",
        platform = super::fleet_latest::REMOTE_PLATFORM_PROBE,
    )
}

/// Where a candidate binary was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The binary the host's provider probe resolved.
    Provider,
    /// The first match on the recorded login-shell PATH.
    Path,
    /// OpenCodex Desktop's terminal command (`~/.opencodex-desktop/bin/ocx`).
    Desktop,
    /// OpenCodex in the global packages of the npm on the login PATH.
    Npm,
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
    /// Found by the Windows probe (runtime_install_windows), classified by its rules.
    pub windows: bool,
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

/// Reads [probe_script]'s output.
#[must_use]
pub fn parse_probe(stdout: &str) -> ProbeFacts {
    let mut facts = ProbeFacts {
        record: parse_record(stdout),
        platform: parse_remote_platform(stdout),
        ..ProbeFacts::default()
    };
    if stdout.lines().any(|l| l == "REC_MISSING") {
        facts.record = None;
    }
    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["CAND", runtime, source, command, real, version] => {
                let source = match *source {
                    "provider" => Source::Provider,
                    "path" => Source::Path,
                    "desktop" => Source::Desktop,
                    "npm" => Source::Npm,
                    _ => continue,
                };
                if program_of(runtime).is_none() || !command.starts_with('/') {
                    continue;
                }
                facts.candidates.push(Candidate {
                    runtime: (*runtime).to_owned(),
                    source,
                    command: (*command).to_owned(),
                    real: (*real).to_owned(),
                    version_text: version.trim().to_owned(),
                    npm: None,
                    desktop_cli: None,
                    windows: false,
                });
            }
            ["NPM", command, prefix, npm_ok, reported] => {
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.npm.get_or_insert(NpmFacts {
                        prefix: (*prefix).to_owned(),
                        npm_present: *npm_ok == "1",
                        reported_prefix: (*reported).trim().to_owned(),
                        node: None,
                        npm_cli: None,
                    });
                }
            }
            ["SHIM", command, cli] => {
                let cli = unquote_sh(cli).unwrap_or_default();
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.desktop_cli.get_or_insert(cli.clone());
                }
            }
            ["APP", runtime, path, version] if *runtime == OPENCODEX => {
                facts.apps.push(DesktopApp {
                    path: (*path).to_owned(),
                    version: (!version.trim().is_empty()).then(|| version.trim().to_owned()),
                });
            }
            ["ALSO", runtime, command, real]
                if program_of(runtime).is_some() && command.starts_with('/') =>
            {
                facts.also.push((
                    (*runtime).to_owned(),
                    (*command).to_owned(),
                    (*real).to_owned(),
                ));
            }
            _ => {}
        }
    }
    facts
}

/// Reads one POSIX single-quoted word (`'a'"'"'b'` too); None for anything else.
fn unquote_sh(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        if let Some(body) = rest.strip_prefix('\'') {
            let end = body.find('\'')?;
            out.push_str(&body[..end]);
            rest = &body[end + 1..];
        } else if let Some(body) = rest.strip_prefix("\"'\"") {
            out.push('\'');
            rest = body;
        } else if let Some(body) = rest.strip_prefix("\\'") {
            out.push('\'');
            rest = body;
        } else {
            return None;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Install kinds
// ---------------------------------------------------------------------------------------------

/// How an install is updated, or why GOAT will not update it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// A global npm package: updated by the npm at `<prefix>/bin/npm`, with that prefix's node.
    NpmGlobal {
        prefix: String,
        package: &'static str,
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
            Self::Refused(reason) => Some(reason),
            Self::OpenCodexDesktop => Some(DESKTOP_MANAGED),
            _ => None,
        }
    }
}

pub const DESKTOP_MANAGED: &str =
    "Managed by OpenCodex Desktop: update it with Check for Updates\u{2026} in the app.";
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

/// The first `x.y.z` in a version text (`opencodex 2.100.12` -> [2, 100, 12]).
#[must_use]
pub fn version_triple(text: &str) -> Option<[u64; 3]> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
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

fn app_bundle(real: &str) -> Option<&str> {
    if !real.contains(".app/Contents/") {
        return None;
    }
    real.split('/').find(|s| s.ends_with(".app"))
}

/// The prefix that owns a global npm package (GOAT 1 `npmGlobalPrefixFromCommandPath`,
/// maintenanceCommandPaths.ts:91-108): the real path sits in `<prefix>/lib/node_modules/<package>/`
/// with no `node_modules` before it.
#[must_use]
pub fn npm_global_prefix(real: &str, package: &str) -> Option<String> {
    let segment = format!("/lib/node_modules/{package}/");
    let index = real.rfind(&segment)?;
    let prefix = &real[..index];
    if prefix.is_empty() || prefix.contains("/node_modules/") {
        return None;
    }
    // mise keeps tools in npm-looking layouts; only its Node runtime's globals belong to npm.
    if let Some(pos) = prefix.find("/mise/installs/") {
        let tool = prefix[pos + "/mise/installs/".len()..]
            .split('/')
            .next()
            .unwrap_or("");
        if tool != "node" {
            return None;
        }
    }
    Some(prefix.to_owned())
}

fn managed_elsewhere(name: &str, command: &str, real: &str) -> Option<String> {
    if real.starts_with("/nix/store/") {
        return Some(format!(
            "{name} at {command} lives in the Nix store; update it through Nix."
        ));
    }
    if real.contains("/mise/installs/") || real.contains("/mise/shims/") {
        return Some(format!(
            "{name} at {command} is managed by mise; update it with mise."
        ));
    }
    if real.ends_with("/volta-shim") || real.contains("/.volta/") {
        return Some(format!(
            "{name} at {command} is managed by Volta; update it with volta install."
        ));
    }
    if real.contains("/Cellar/") || real.contains("/Caskroom/") {
        return Some(format!(
            "{name} at {command} is managed by Homebrew; update it with brew upgrade."
        ));
    }
    if real.contains("/.bun/install/global/") {
        return Some(format!(
            "{name} at {command} was installed with bun; update it with bun."
        ));
    }
    if real.contains("/pnpm/global/") || real.contains("/.pnpm/") {
        return Some(format!(
            "{name} at {command} was installed with pnpm; update it with pnpm."
        ));
    }
    if let Some(app) = app_bundle(real) {
        return Some(format!(
            "{name} at {command} is bundled inside {app}; update that app."
        ));
    }
    None
}

fn npm_kind(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let prefix = npm_global_prefix(&cand.real, package)?;
    let refused = |why: String| Some(InstallKind::Refused(why));
    let Some(npm) = cand.npm.as_ref().filter(|n| n.prefix == prefix) else {
        return refused(format!(
            "{name} is an npm package under {prefix}, but GOAT could not check that prefix's npm."
        ));
    };
    if !npm.npm_present {
        return refused(format!(
            "{name} is an npm package under {prefix}, but {prefix}/bin/npm is missing, so GOAT cannot update it with the npm that installed it."
        ));
    }
    if npm.reported_prefix != prefix {
        let reported = if npm.reported_prefix.is_empty() {
            "nothing"
        } else {
            npm.reported_prefix.as_str()
        };
        return refused(format!(
            "{name} is an npm package under {prefix}, but {prefix}/bin/npm reports its global prefix as {reported}; GOAT will not guess which npm owns it."
        ));
    }
    Some(InstallKind::NpmGlobal { prefix, package })
}

/// The install kind of one candidate binary, decided from its resolved real path.
#[must_use]
pub fn classify(runtime: &str, cand: &Candidate) -> InstallKind {
    if cand.windows {
        return super::runtime_install_windows::classify(runtime, cand);
    }
    let name = program_of(runtime).unwrap_or(runtime);
    if !cand.real.starts_with('/') {
        return InstallKind::Refused(format!(
            "GOAT could not resolve where {} really lives, so it cannot tell how {name} was installed.",
            cand.command
        ));
    }
    if runtime == OPENCODEX {
        return classify_opencodex(cand);
    }
    let real = cand.real.as_str();
    if runtime == "agy" && real.contains("/tools/antigravity-acp/") {
        return InstallKind::Refused(
            "agy is not installed as a CLI here: Antigravity runs GOAT's own managed ACP runtime. Install the standalone agy CLI to update it directly.".into(),
        );
    }
    if runtime == "pi" && npm_global_prefix(real, DEPRECATED_PI_PACKAGE).is_some() {
        return InstallKind::Refused(format!(
            "pi at {} comes from {DEPRECATED_PI_PACKAGE}, which is deprecated and gets no updates. Remove it (npm uninstall -g {DEPRECATED_PI_PACKAGE}), then install Pi again from Settings > Providers.",
            cand.command
        ));
    }
    if let Some(package) = npm_package(runtime)
        && let Some(kind) = npm_kind(name, cand, package)
    {
        return kind;
    }
    if let Some(reason) = managed_elsewhere(name, &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    if real.contains("/node_modules/") {
        return InstallKind::Refused(format!(
            "{name} at {} belongs to a node_modules folder GOAT cannot prove is a global npm install.",
            cand.command
        ));
    }
    let base = real.rsplit('/').next().unwrap_or("");
    match runtime {
        // codexStandaloneHome (CodexDriver.ts:96-108): the standalone installer's releases.
        "codex" if real.contains("/packages/standalone/") => InstallKind::SelfUpdating {
            args: &["update"],
            codex_home: real
                .find("/packages/standalone/")
                .map(|end| real[..end].to_owned())
                .filter(|home| !home.is_empty()),
        },
        // ClaudeMaintenance.ts:34-40: the native launcher links into .../claude/versions.
        "claude"
            if real.contains("/.local/share/claude/") || real.contains("/claude/versions/") =>
        {
            InstallKind::native(&["update"])
        }
        // provider-opencode driver.ts:133-140: the curl installer's own binary.
        "opencode" if real.contains("/.opencode/bin/") => {
            InstallKind::native(&["upgrade", "--method", "curl"])
        }
        // Google's installer puts agy in ~/.local/bin and replaces it on `agy update`.
        "agy" if base == "agy" && real.contains("/.local/bin/") => InstallKind::native(&["update"]),
        "agy" if base != "agy" => InstallKind::Refused(format!(
            "agy is not installed as a CLI here: Antigravity runs {}.",
            cand.command
        )),
        _ => InstallKind::Refused(format!(
            "GOAT cannot tell how {name} at {} was installed, so it will not update it.",
            cand.command
        )),
    }
}

fn is_desktop_path(cand: &Candidate) -> bool {
    cand.desktop_cli.is_some()
        || cand.source == Source::Desktop
        || cand.real.contains("/.opencodex-desktop/")
        || app_bundle(&cand.real).is_some_and(|app| app.eq_ignore_ascii_case("OpenCodex.app"))
}

fn classify_opencodex(cand: &Candidate) -> InstallKind {
    if is_desktop_path(cand) {
        return InstallKind::OpenCodexDesktop;
    }
    let real = cand.real.as_str();
    if let Some(kind) = npm_kind("OpenCodex", cand, OPENCODEX_PACKAGE) {
        return match kind {
            InstallKind::NpmGlobal { prefix, .. } => InstallKind::OpenCodexPackage {
                installer: "npm",
                npm_prefix: Some(prefix),
            },
            refused => refused,
        };
    }
    let package = format!("/node_modules/{OPENCODEX_PACKAGE}/");
    if real.contains("/mise/") {
        return InstallKind::Refused(
            "OpenCodex is managed by mise here; update it with mise.".into(),
        );
    }
    if real.contains("/.bun/install/global/") && real.contains(&package) {
        return InstallKind::OpenCodexPackage {
            installer: "bun",
            npm_prefix: None,
        };
    }
    if (real.contains("/pnpm/global/") || real.contains("/.pnpm/")) && real.contains(&package) {
        return InstallKind::OpenCodexPackage {
            installer: "pnpm",
            npm_prefix: None,
        };
    }
    if let Some(reason) = managed_elsewhere("OpenCodex", &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    // GOAT 1 installs its pinned OpenCodex release under ~/.local/share/goat/opencodex and updates
    // it itself (apps/server/src/opencodex/OpenCodexInstallation.ts:220-221 @ 916b5ccc1b2).
    if real.contains("/.local/share/goat/opencodex/") {
        return InstallKind::Refused(GOAT1_MANAGED.into());
    }
    if !real.contains("/node_modules/") && real.ends_with("/bin/ocx.mjs") {
        return InstallKind::Refused(
            "OpenCodex runs from a source checkout here; update it with git pull and bun install."
                .into(),
        );
    }
    InstallKind::Refused(format!(
        "GOAT cannot tell how OpenCodex at {} was installed (not an npm, bun or pnpm package, not OpenCodex Desktop), so it will not update it.",
        cand.command
    ))
}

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
    for (runtime, _) in RUNTIME_PROGRAMS {
        let of = |source: Source| {
            facts
                .candidates
                .iter()
                .find(|c| c.runtime == *runtime && c.source == source)
        };
        if *runtime != OPENCODEX {
            if let Some(cand) = of(Source::Provider).or_else(|| of(Source::Path)) {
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
            .or_else(|| of(Source::Npm).filter(|c| !is_desktop_path(c)));
        match (cli, desktop) {
            (Some(cli), Some(desktop)) => {
                out.push(install_of(OPENCODEX, cli));
                if desktop.real.is_empty() || desktop.real != cli.real {
                    out.push(install_of(OPENCODEX_DESKTOP, desktop));
                }
            }
            (Some(cli), None) => {
                out.push(install_of(OPENCODEX, cli));
                if let Some(app) = facts.apps.first() {
                    out.push(app_install(OPENCODEX_DESKTOP, app));
                }
            }
            (None, Some(desktop)) => out.push(install_of(OPENCODEX, desktop)),
            (None, None) => {
                if let Some(app) = facts.apps.first() {
                    out.push(app_install(OPENCODEX, app));
                }
            }
        }
    }
    out
}

/// Records the other copies of `install`'s program on the login PATH (the PATH's first match when
/// the install is the provider's own binary, then every later match), each once and never the
/// install itself. A refused install first on PATH says so: updating a copy further down would
/// not change what runs (cc-09, 2026-12-05: an npm Codex below ~/.local/bin/codex).
fn with_other_copies(install: &mut RuntimeInstall, facts: &ProbeFacts, first: Option<&Candidate>) {
    let same = |command: &str, real: &str| {
        command == install.command || (!real.is_empty() && real == install.real)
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
        | InstallKind::OpenCodexPackage {
            npm_prefix: Some(prefix),
            ..
        } => Some(format!("{prefix}/bin")),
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
        InstallKind::NpmGlobal { prefix, package } => {
            let spec = format!("{package}@{version}");
            Ok(UpdateCommand {
                label: format!("npm install -g {spec} (the npm in {prefix})"),
                script: format!(
                    "{path}exec {} install -g --prefix {} {} {}\n",
                    sh_quote(&format!("{prefix}/bin/npm")),
                    sh_quote(prefix),
                    sh_quote(&format!("--allow-scripts={package}")),
                    sh_quote(&spec),
                ),
            })
        }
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

/// Reads `install`'s version again, under the same PATH its update used.
#[must_use]
pub fn version_command(install: &RuntimeInstall, login_path: &str) -> String {
    format!(
        "{}exec {} --version </dev/null 2>&1\n",
        path_line(bin_dir(&install.kind).as_deref(), login_path),
        sh_quote(&install.command)
    )
}

#[cfg(test)]
#[path = "runtime_install_tests.rs"]
pub(crate) mod tests;

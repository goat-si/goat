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
#[must_use]
pub fn is_absolute_record_path(value: &str) -> bool {
    value.starts_with('/') || super::runtime_install_windows::is_windows_absolute(value)
}

/// The record's text; refuses a value a line format cannot hold.
pub fn render_record(record: &RuntimeLocations) -> Result<String, String> {
    if !plain_field(&record.login_path) {
        return Err("login PATH is empty or has control characters".into());
    }
    let mut out = format!("{RECORD_HEADER}\nPATH\t{}\n", record.login_path);
    for (runtime, path) in &record.binaries {
        if program_of(runtime).is_none() || !plain_field(path) || !is_absolute_record_path(path) {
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
                if program_of(runtime).is_some()
                    && plain_field(path)
                    && is_absolute_record_path(path) =>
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
    // A reader holding the record without delete sharing (a scanner, an indexer, a backup tool)
    // makes Windows refuse the rename for a moment; the lock is waited out, and a rename that still
    // fails takes its temporary along (docs/design/windows-landmine-audit.md
    // atomic-rename-loses-to-scanner).
    crate::lock_retry::retry_io(|| std::fs::rename(&tmp, &path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

// ---------------------------------------------------------------------------------------------
// The probe
// ---------------------------------------------------------------------------------------------

/// POSIX single quotes around `value`.
#[must_use]
pub fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// awk reading a `#!/bin/sh` wrapper cmd-shim writes (pnpm `add -g` puts one per program in
/// `PNPM_HOME`, @zkochan/cmd-shim `generateShShim`). The wrapper counts only in cmd-shim's own shape:
/// `basedir` set only by cmd-shim's lines (`dirname "$0"`, or `$link` then `${basedir%/*}`), and
/// every `exec <prog> [args] "<target>" [progArgs] "$@"` naming the same `"$basedir/<rel>"`,
/// `"$basedir_win/<rel>"` or absolute target. Prints that target; nothing for any other script, an
/// `exec` without such a target or anywhere but at the start of a line, another `basedir=`,
/// `eval`/`source`/`.`, or branches that disagree. Comments are skipped. (`\047` is a single quote.)
const CMD_SHIM_AWK: &str = r#"'NR==1 && $0 !~ /^#!\/bin\/sh/ {exit}
/^[ \t]*#/ {next}
/basedir=/ && $0 !~ /^[ \t]*basedir=/ && index($0, "basedir=`cygpath -w \"$basedir\"`;;") == 0 {bad=1}
/(^|[^A-Za-z0-9_.\/-])exec([ \t;]|$)/ && $0 !~ /^[ \t]*exec[ \t]/ {bad=1}
/(^|[ \t;&|(])(eval|source|\.)([ \t]|$)/ {bad=1}
/^[ \t]*basedir=/ {if ($0 == "basedir=$(dirname \"$(echo \"$0\" | sed -e \047s,\\\\,/,g\047)\")" || $0 == "basedir=$(echo \"$link\" | command -p sed -e \047s,\\\\,/,g\047)") b=1; else if ($0 != "basedir=\"${basedir%/*}\"") bad=1}
/^[ \t]*exec[ \t]/ {l=$0; sub(/^[ \t]*exec[ \t]+/, "", l); n=split(l, q, "\""); s=2; if (substr(l, 1, 1) == "\"") s=4; t=""; for (i=s; i<=n; i+=2) if (q[i] != "$@") {t=q[i]; break}; if (t !~ /^(\$basedir\/|\$basedir_win\/|\/)/ || q[n-1] != "$@") {bad=1; next}; sub(/^\$basedir_win\//, "$basedir/", t); if (seen == "") seen=t; else if (seen != t) bad=1}
END {if (b && seen != "" && !bad) print seen}'"#;

/// The probe script. `record` names the record file (this machine); `None` finds it through
/// `goat2-host status` on the machine the script runs on (on PATH, else in `~/.local/bin` or
/// Homebrew's `/opt/homebrew/bin` and `/usr/local/bin`). Without a record, this host's own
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
if [ -z \"$gh\" ]; then for c in \"$HOME/.local/bin/goat2-host\" /opt/homebrew/bin/goat2-host /usr/local/bin/goat2-host; do [ -x \"$c\" ] && { gh=$c; break; }; done; fi\n\
dd=\n\
[ -n \"$gh\" ] && dd=$(\"$gh\" status </dev/null 2>/dev/null | sed -n 's/.*\"dataDir\":\"\\([^\"\\\\]*\\)\".*/\\1/p' | head -n 1)\n\
[ -n \"$dd\" ] && rec_file=\"$dd/runtime-locations\"\n"
            .to_owned(),
    };
    let programs: String = RUNTIME_PROGRAMS
        .iter()
        .map(|(runtime, _)| format!("{runtime}:{} ", program_aliases(runtime).join(",")))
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
  if [ -n \"$real\" ] && [ -f \"$real\" ] && [ \"$(head -c 2 \"$real\" 2>/dev/null)\" = '#!' ]; then\n\
    pt=$(head -c 16384 \"$real\" 2>/dev/null | awk {CMD_SHIM_AWK})\n\
    case \"$pt\" in\n\
      '$basedir/'*) pt=\"${{real%/*}}/${{pt#\\$basedir/}}\" ;;\n\
      /*) ;;\n\
      *) pt= ;;\n\
    esac\n\
    if [ -n \"$pt\" ] && pr=$(resolve \"$pt\") && [ -f \"$pr\" ]; then\n\
      case \"$pr\" in */node_modules/*) real=$pr ;; esac\n\
    fi\n\
  fi\n\
  v=\n\
  base=${{cmd##*/}}\n\
  case \",$prog,\" in\n\
    *\",$base,\"*) if [ -x \"$cmd\" ] && vo=$(\"$cmd\" --version </dev/null 2>/dev/null); then v=$(printf '%s\\n' \"$vo\" | head -n 5 | tr '\\t\\r\\n' '   '); fi ;;\n\
  esac\n\
  printf 'CAND\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$rt\" \"$src\" \"$cmd\" \"$real\" \"$v\"\n\
  case \"$real\" in\n\
    */lib/node_modules/*)\n\
      pre=${{real%%/lib/node_modules/*}}\n\
      npm_ok=0; rep=; w=0\n\
      if [ -x \"$pre/bin/npm\" ]; then\n\
        npm_ok=1\n\
        rep=$(PATH=\"$pre/bin:$PATH\" \"$pre/bin/npm\" prefix -g </dev/null 2>/dev/null | head -n 1)\n\
        rep_real=$(resolve \"$rep\") && rep=$rep_real\n\
      fi\n\
      path_npm=$(command -v npm 2>/dev/null || true)\n\
      case \"$path_npm\" in /*) [ -x \"$path_npm\" ] || path_npm= ;; *) path_npm= ;; esac\n\
      [ -d \"$pre/lib/node_modules\" ] && [ -w \"$pre/lib/node_modules\" ] && [ -w \"$pre/bin\" ] && w=1\n\
      printf 'NPM\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$cmd\" \"$pre\" \"$npm_ok\" \"$rep\" \"$path_npm\" \"$w\" ;;\n\
  esac\n\
  bdir=${{cmd%/*}}; broot=${{bdir%/*}}; isbun=0\n\
  if [ \"${{bdir##*/}}\" = bin ]; then\n\
    case \"$broot\" in */.bun) isbun=1 ;; esac\n\
    if [ -n \"${{BUN_INSTALL:-}}\" ] && [ \"$broot\" = \"${{BUN_INSTALL%/}}\" ]; then isbun=1; fi\n\
  fi\n\
  if [ \"$isbun\" = 1 ] && [ -n \"$real\" ]; then\n\
    bun=\n\
    if [ -x \"$broot/bin/bun\" ]; then bun=\"$broot/bin/bun\"; else bun=$(command -v bun 2>/dev/null || true); fi\n\
    broot_real=$(resolve \"$broot\") || broot_real=\n\
    lnk=\n\
    [ -L \"$cmd\" ] && lnk=$(readlink \"$cmd\" 2>/dev/null)\n\
    pj=\n\
    case \"$real\" in\n\
      */node_modules/*)\n\
        nm=${{real%/node_modules/*}}/node_modules; rest=${{real##*/node_modules/}}\n\
        seg1=${{rest%%/*}}; r2=${{rest#*/}}; seg2=${{r2%%/*}}\n\
        case \"$seg1\" in @*) pdir=\"$nm/$seg1/$seg2\" ;; *) pdir=\"$nm/$seg1\" ;; esac\n\
        pj=$(tr ',' '\\n' < \"$pdir/package.json\" 2>/dev/null | sed -n 's/^[[:space:]{{]*\"name\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' | head -n 1) ;;\n\
    esac\n\
    printf 'BUN\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$cmd\" \"$broot\" \"$broot_real\" \"$bun\" \"$lnk\" \"$pj\"\n\
  fi\n\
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
  rt=${{pair%%:*}}; progs=${{pair#*:}}; p=; prog=\n\
  for a in $(printf '%s' \"$progs\" | tr ',' ' '); do\n\
    p=$(command -v \"$a\" 2>/dev/null || true)\n\
    case \"$p\" in /*) prog=$a; break ;; esac\n\
    p=\n\
  done\n\
  emit \"$rt\" path \"$p\" \"$progs\"\n\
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
lc_seen=\n\
lc_skip=\n\
case \"$(command -v ocx 2>/dev/null || true)\" in /*) lc_skip=1 ;; esac\n\
[ -f \"$HOME/.opencodex-desktop/bin/ocx\" ] && lc_skip=1\n\
for app in {apps}; do [ -d \"$app\" ] && lc_skip=1; done\n\
[ -n \"$lc_skip\" ] || for lc in \"$HOME/.local/bin/ocx-child\" \"$HOME/.cache/opencodex/bin/ocx-child\" \"$(command -v ocx-child 2>/dev/null || true)\"; do\n\
  case \"$lc\" in /*) ;; *) continue ;; esac\n\
  [ -f \"$lc\" ] && [ -x \"$lc\" ] || continue\n\
  case \"$lc_seen\" in *\"|$lc|\"*) continue ;; esac\n\
  lc_seen=\"$lc_seen|$lc|\"\n\
  emit {OPENCODEX} child \"$lc\" ocx-child\n\
  lc_out=$(mktemp 2>/dev/null) || continue\n\
  \"$lc\" status --json </dev/null >\"$lc_out\" 2>/dev/null &\n\
  lc_pid=$!\n\
  ( sleep 5; kill \"$lc_pid\" 2>/dev/null; sleep 1; kill -9 \"$lc_pid\" 2>/dev/null ) >/dev/null 2>&1 &\n\
  lc_dog=$!\n\
  wait \"$lc_pid\" 2>/dev/null\n\
  kill \"$lc_dog\" 2>/dev/null\n\
  st=$(head -c 8192 \"$lc_out\" | tr '\\t\\r\\n' '   ')\n\
  rm -f \"$lc_out\"\n\
  printf 'CHILD\\t%s\\t%s\\n' \"$lc\" \"$st\"\n\
done\n\
for app in {apps}; do\n\
  if [ -d \"$app\" ]; then\n\
    av=$(/usr/bin/defaults read \"$app/Contents/Info\" CFBundleShortVersionString 2>/dev/null | head -n 1)\n\
    printf 'APP\\t{OPENCODEX}\\t%s\\t%s\\n' \"$app\" \"$av\"\n\
  fi\n\
done\n\
npm_cmd=$(command -v npm 2>/dev/null || true)\n\
if [ -n \"$npm_cmd\" ]; then\n\
  npre=$(\"$npm_cmd\" prefix -g </dev/null 2>/dev/null | head -n 1)\n\
  case \"$npre\" in /*) ;; *) npre= ;; esac\n\
  if [ -z \"$npre\" ]; then\n\
    nreal=$(resolve \"$npm_cmd\") || nreal=\n\
    case \"$nreal\" in\n\
      */lib/node_modules/npm/bin/npm-cli.js) npre=${{nreal%/lib/node_modules/npm/bin/npm-cli.js}} ;;\n\
      */bin/npm) npre=${{nreal%/bin/npm}} ;;\n\
    esac\n\
  fi\n\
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
    /// What an `ocx-child` answered to `status --json`; set only for an `ocx-child`.
    pub link_child: Option<LinkChildStatus>,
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
                    "child" => Source::LinkChild,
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
                    bun: None,
                    link_child: None,
                    windows: false,
                });
            }
            ["NPM", command, prefix, npm_ok, reported, rest @ ..] if rest.len() <= 2 => {
                let path_npm = rest
                    .first()
                    .map(|p| p.trim())
                    .filter(|p| p.starts_with('/'))
                    .map(str::to_owned);
                let writable = rest.get(1).is_some_and(|w| w.trim() == "1");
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
                        path_npm: path_npm.clone(),
                        writable,
                    });
                }
            }
            ["BUN", command, root, root_real, bun, link, package_name] => {
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.bun.get_or_insert(BunFacts {
                        root: (*root).to_owned(),
                        root_real: (*root_real).trim().to_owned(),
                        bun: (*bun).trim().to_owned(),
                        link: (*link).to_owned(),
                        package_name: (*package_name).trim().to_owned(),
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
            ["CHILD", command, status] => {
                let status = parse_link_child_status(status);
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.link_child.get_or_insert(status);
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

/// Reads `ocx-child status --json` (OpenCodex native/ocx-child/src/cli.rs `cmd_status`); an answer
/// that is no JSON object leaves every field unknown.
#[must_use]
pub fn parse_link_child_status(stdout: &str) -> LinkChildStatus {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return LinkChildStatus::default();
    };
    LinkChildStatus {
        attached: match value.get("runtimeRole").and_then(serde_json::Value::as_str) {
            Some("client") => Some(true),
            Some("standalone") => Some(false),
            _ => None,
        },
        running: value
            .pointer("/proxy/running")
            .and_then(serde_json::Value::as_bool),
        port: value
            .pointer("/listen/port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|port| u16::try_from(port).ok()),
    }
}

/// Whether `cand` is OpenCodex Remote Link's lightweight agent: found where the Home plants it, or
/// a file named `ocx-child` (`ocx-child.exe` on Windows).
#[must_use]
pub fn is_link_child(cand: &Candidate) -> bool {
    let base = cand
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    cand.source == Source::LinkChild || base == "ocx-child" || base == "ocx-child.exe"
}

/// The kind of an OpenCodex candidate that is the Remote Link agent, None for any other.
pub(crate) fn link_child_kind(cand: &Candidate) -> Option<InstallKind> {
    is_link_child(cand)
        .then(|| InstallKind::OpenCodexLinkChild(cand.link_child.unwrap_or_default()))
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

/// A manager that owns the install even where its layout looks like a global npm prefix (Homebrew
/// formulae under `Cellar/<f>/<v>/libexec/lib/node_modules`, Nix's `buildNpmPackage`, Volta's
/// package images, an app's bundled `lib/node_modules`), so it is checked before the npm kinds.
/// mise's and asdf's own Node keep their npm globals (`npm install -g` into that Node).
fn foreign_manager(name: &str, command: &str, real: &str) -> Option<String> {
    if real.starts_with("/nix/store/") {
        return Some(format!(
            "{name} at {command} lives in the Nix store; update it through Nix."
        ));
    }
    if real.contains("/mise/shims/")
        || (real.contains("/mise/installs/") && !real.contains("/mise/installs/node/"))
    {
        return Some(format!(
            "{name} at {command} is managed by mise; update it with mise."
        ));
    }
    if real.contains("/.asdf/shims/")
        || (real.contains("/.asdf/installs/") && !real.contains("/.asdf/installs/nodejs/"))
    {
        return Some(format!(
            "{name} at {command} is managed by asdf; update it with asdf."
        ));
    }
    if real.contains("/.nodenv/shims/") {
        return Some(format!(
            "{name} at {command} is a nodenv shim; GOAT cannot tell which Node's install it runs."
        ));
    }
    if real.contains("/.vite-plus/") {
        return Some(format!(
            "{name} at {command} is managed by Vite+; update it with vp."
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
    if real.contains("/yarn/global/") {
        return Some(format!(
            "{name} at {command} was installed with yarn global; update it with yarn global upgrade."
        ));
    }
    if real.contains("/.cargo/bin/") {
        return Some(format!(
            "{name} at {command} was installed with cargo; update it with cargo install."
        ));
    }
    if real.contains("/uv/tools/") {
        return Some(format!(
            "{name} at {command} was installed with uv tool; update it with uv tool upgrade."
        ));
    }
    if real.contains("/pipx/venvs/") {
        return Some(format!(
            "{name} at {command} was installed with pipx; update it with pipx upgrade."
        ));
    }
    if let Some(app) = app_bundle(real) {
        return Some(format!(
            "{name} at {command} is bundled inside {app}; update that app."
        ));
    }
    None
}

/// [foreign_manager], then the bun and pnpm layouts GOAT updates only for OpenCodex (or through
/// [bun_kind]), checked after those kinds.
fn managed_elsewhere(name: &str, command: &str, real: &str) -> Option<String> {
    if let Some(reason) = foreign_manager(name, command, real) {
        return Some(reason);
    }
    if real.contains("/.bun/install/global/") {
        return Some(format!(
            "{name} at {command} was installed with bun; update it with bun."
        ));
    }
    // pnpm's global store, or a `PNPM_HOME` wrapper the probe could not follow.
    if real.contains("/pnpm/global/")
        || real.contains("/.pnpm/")
        || real.contains("/Library/pnpm/")
        || real.contains("/.local/share/pnpm/")
    {
        return Some(format!(
            "{name} at {command} was installed with pnpm; update it with pnpm."
        ));
    }
    None
}

/// The npm that installs into `prefix` with an explicit `--prefix`: the prefix's own
/// `<prefix>/bin/npm` (whatever `npm prefix -g` reports, since a user `~/.npmrc` `prefix=` is
/// overridden by `--prefix`), else, with `path_npm_ok`, the npm on the login PATH when this user
/// may write the prefix (#4746). Err is the refusal.
fn npm_for_prefix(
    name: &str,
    cand: &Candidate,
    prefix: &str,
    path_npm_ok: bool,
) -> Result<String, String> {
    let Some(npm) = cand.npm.as_ref().filter(|n| n.prefix == prefix) else {
        return Err(format!(
            "{name} is an npm package under {prefix}, but GOAT could not check that prefix's npm."
        ));
    };
    // OpenCodex (strict, no PATH npm) runs `npm` itself without GOAT's `--prefix`, so its prefix's
    // npm must also report that prefix.
    if npm.npm_present && !path_npm_ok && npm.reported_prefix != prefix {
        let reported = if npm.reported_prefix.is_empty() {
            "nothing"
        } else {
            npm.reported_prefix.as_str()
        };
        return Err(format!(
            "{name} is an npm package under {prefix}, but {prefix}/bin/npm reports its global prefix as {reported}; GOAT will not guess which npm owns it."
        ));
    }
    if npm.npm_present {
        return Ok(format!("{prefix}/bin/npm"));
    }
    let missing =
        format!("{name} is an npm package under {prefix}, but {prefix}/bin/npm is missing");
    match npm.path_npm.as_deref() {
        Some(path_npm) if path_npm_ok && npm.writable => Ok(path_npm.to_owned()),
        Some(path_npm) if path_npm_ok => Err(format!(
            "{missing} and this user cannot write {prefix}, so the npm on the login PATH ({path_npm}) cannot install there."
        )),
        _ if path_npm_ok => Err(format!(
            "{missing} and no npm is on the login PATH, so GOAT has no npm to update it with."
        )),
        _ => Err(format!(
            "{missing}, so GOAT cannot update it with the npm that installed it."
        )),
    }
}

fn npm_kind(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let prefix = npm_global_prefix(&cand.real, package)?;
    Some(match npm_for_prefix(name, cand, &prefix, true) {
        Ok(npm) => InstallKind::NpmGlobal {
            prefix,
            package,
            npm,
        },
        Err(why) => InstallKind::Refused(why),
    })
}

/// A Bun global install of `package` (#4747): the real path inside
/// `<root>/install/global/node_modules/<package>/`, or the legacy link
/// `<root>/bin/<tool>` -> `../../node_modules/<package>/...` (or that folder written absolute),
/// whose package.json names `package`. None when the command is no Bun-owned copy of `package`.
fn bun_kind(name: &str, cand: &Candidate, package: &'static str) -> Option<InstallKind> {
    let bun = cand.bun.as_ref()?;
    let root_real = bun.root_real.trim_end_matches('/');
    if root_real.is_empty() {
        return None;
    }
    let in_global = cand.real.starts_with(&format!(
        "{root_real}/install/global/node_modules/{package}/"
    ));
    let legacy_dir = root_real
        .rsplit_once('/')
        .map(|(parent, _)| format!("{parent}/node_modules/{package}/"));
    let legacy = !in_global
        && legacy_dir.as_deref().is_some_and(|dir| {
            cand.real.starts_with(dir)
                && (bun
                    .link
                    .starts_with(&format!("../../node_modules/{package}/"))
                    || bun.link.starts_with(dir))
        });
    if !in_global && !legacy {
        return None;
    }
    let refused = |why: String| Some(InstallKind::Refused(why));
    if bun.package_name != package {
        return refused(format!(
            "{name} at {} sits in a Bun folder whose package.json does not name {package}, so GOAT will not update it.",
            cand.command
        ));
    }
    if bun.bun.is_empty() {
        return refused(format!(
            "{name} at {} was installed with bun, but GOAT found no bun in {}/bin or on the login PATH.",
            cand.command, bun.root
        ));
    }
    Some(InstallKind::BunGlobal {
        root: bun.root.clone(),
        bun: bun.bun.clone(),
        package,
        relink: legacy.then(|| (cand.command.clone(), bun.link.clone())),
    })
}

/// The Cursor IDE's `cursor` launcher (a shell script or `cursor.cmd` in the IDE's
/// `resources/app/bin`, or `~/.local/bin/cursor` left without an IDE) is not the standalone Cursor
/// Agent CLI GOAT's Cursor provider runs, so it never becomes a runtime row (#4749).
#[must_use]
pub fn is_cursor_ide_launcher(cand: &Candidate) -> bool {
    let base = cand
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = base.split('.').next().unwrap_or("");
    let real = cand.real.replace('\\', "/").to_ascii_lowercase();
    stem == "cursor"
        || real.contains("/resources/app/bin/")
        || cand
            .version_text
            .contains("No Cursor IDE installation found")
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
    if let Some(reason) = foreign_manager(name, &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    if runtime == "pi"
        && let Some(prefix) = npm_global_prefix(real, DEPRECATED_PI_PACKAGE)
    {
        // #4751: moved to the maintained package in the same prefix, with the same npm.
        return match npm_for_prefix(name, cand, &prefix, true) {
            Ok(npm) => InstallKind::NpmMigrate {
                prefix,
                npm,
                from: DEPRECATED_PI_PACKAGE,
                to: npm_package("pi").unwrap_or(DEPRECATED_PI_PACKAGE),
            },
            Err(why) => InstallKind::Refused(format!(
                "pi at {} comes from {DEPRECATED_PI_PACKAGE}, which is deprecated and gets no updates, and GOAT cannot move it: {why}",
                cand.command
            )),
        };
    }
    if let Some(package) = npm_package(runtime)
        && let Some(kind) = npm_kind(name, cand, package).or_else(|| bun_kind(name, cand, package))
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
        // Cursor's installer (https://cursor.com/install) unpacks into
        // ~/.local/share/cursor-agent/versions/<v>/ and links agent and cursor-agent to it;
        // `agent update` installs the latest release the same way (#4749).
        "cursor" if real.contains("/cursor-agent/versions/") => InstallKind::native(&["update"]),
        // xAI's installer links grok and agent to its download in ~/.grok.
        "cursor" if real.contains("/.grok/") => InstallKind::Refused(format!(
            "agent at {} is Grok's CLI (xAI's installer links grok and agent to it), not Cursor Agent.",
            cand.command
        )),
        "grok" if real.contains("/.grok/") => InstallKind::Refused(format!(
            "grok at {} was installed with xAI's installer (x.ai/cli/install.sh); run that installer again to update it.",
            cand.command
        )),
        "omo" if base == "omo" && real.contains("/.local/bin/") => InstallKind::Refused(format!(
            "omo at {} was installed with omo's installer (get.omo.dev); run that installer again to update it.",
            cand.command
        )),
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
    if let Some(kind) = link_child_kind(cand) {
        return kind;
    }
    if is_desktop_path(cand) {
        return InstallKind::OpenCodexDesktop;
    }
    let real = cand.real.as_str();
    if let Some(reason) = foreign_manager("OpenCodex", &cand.command, real) {
        return InstallKind::Refused(reason);
    }
    // OpenCodex's own `ocx update` runs the npm of its prefix, so that npm must be there.
    if let Some(prefix) = npm_global_prefix(real, OPENCODEX_PACKAGE) {
        return match npm_for_prefix("OpenCodex", cand, &prefix, false) {
            Ok(_) => InstallKind::OpenCodexPackage {
                installer: "npm",
                npm_prefix: Some(prefix),
            },
            Err(why) => InstallKind::Refused(why),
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
            facts.candidates.iter().find(|c| {
                c.runtime == *runtime
                    && c.source == source
                    && !(c.runtime == "cursor" && is_cursor_ide_launcher(c))
            })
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
        | InstallKind::NpmMigrate { prefix, .. }
        | InstallKind::OpenCodexPackage {
            npm_prefix: Some(prefix),
            ..
        } => Some(format!("{prefix}/bin")),
        InstallKind::BunGlobal { root, .. } => Some(format!("{root}/bin")),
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
                    "{path}exec {} install -g --prefix {} {} {}\n",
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

/// Reads `install`'s version again, under the same PATH its update used.
#[must_use]
pub fn version_command(install: &RuntimeInstall, login_path: &str) -> String {
    format!(
        "{}exec {} --version </dev/null\n",
        path_line(bin_dir(&install.kind).as_deref(), login_path),
        sh_quote(&install.command)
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
\"$npm\" install -g --prefix \"$pre\" {allow} {spec_q} && exit 0\n\
st=$?\n\
echo \"GOAT: installing {spec} failed (exit $st); putting {old} back.\" >&2\n\
if \"$npm\" install -g --prefix \"$pre\" {old_q} >&2; then\n\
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

#[cfg(test)]
#[path = "runtime_install_tests.rs"]
pub(crate) mod tests;

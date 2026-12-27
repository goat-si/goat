//! Build the POSIX runtime discovery probe.

use super::*;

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

fn app_folders(app_dirs: Option<&[std::path::PathBuf]>) -> String {
    match app_dirs {
        Some(dirs) => dirs
            .iter()
            .map(|dir| sh_quote(&dir.join("OpenCodex.app").to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" "),
        None => "/Applications/OpenCodex.app \"$HOME/Applications/OpenCodex.app\"".to_owned(),
    }
}

/// Finds the record on the machine that the script runs on.
const FIND_RECORD: &str = "rec_file=\n\
gh=$(command -v goat2-host 2>/dev/null || true)\n\
if [ -z \"$gh\" ]; then for c in \"$HOME/.local/bin/goat2-host\" /opt/homebrew/bin/goat2-host /usr/local/bin/goat2-host; do [ -x \"$c\" ] && { gh=$c; break; }; done; fi\n\
dd=\n\
[ -n \"$gh\" ] && dd=$(\"$gh\" status </dev/null 2>/dev/null | sed -n 's/.*\"dataDir\":\"\\([^\"\\\\]*\\)\".*/\\1/p' | head -n 1)\n\
[ -n \"$dd\" ] && rec_file=\"$dd/runtime-locations\"\n";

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
    let apps = app_folders(app_dirs);
    let record_line = match record {
        Some(path) => format!("rec_file={}\n", sh_quote(&path.to_string_lossy())),
        None => FIND_RECORD.to_owned(),
    };
    script_with(&record_line, local, &apps)
}

/// [probe_script] for this machine while the Vault fence is on. The script runs behind it, where nobody sees the data folder, so
/// it brings the text of the record along. What it prints can come from a program of an agent.
#[must_use]
pub fn fenced_probe_script(record: &str, app_dirs: Option<&[std::path::PathBuf]>) -> String {
    let record_line = format!(
        "rec_file=$(mktemp) || exit 1\n\
trap 'rm -f \"$rec_file\" ${{verr:+\"$verr\"}}' EXIT\n\
printf '%s' {} > \"$rec_file\" || exit 1\n",
        sh_quote(record)
    );
    script_with(&record_line, true, &app_folders(app_dirs))
}

fn script_with(record_line: &str, local: bool, apps: &str) -> String {
    let fallback_path = if local {
        ""
    } else {
        "  PATH=\"$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin:$PATH\"\n"
    };
    let programs: String = RUNTIME_PROGRAMS
        .iter()
        .map(|(runtime, _)| format!("{runtime}:{} ", program_aliases(runtime).join(",")))
        .collect();
    format!(
        "LC_ALL=C; export LC_ALL\n\
tab=$(printf '\\t')\n\
verr=$(mktemp 2>/dev/null) || verr=\n\
trap '[ -z \"$verr\" ] || rm -f \"$verr\"' EXIT\n\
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
  v=; vempty=0\n\
  base=${{cmd##*/}}\n\
  case \",$prog,\" in\n\
    *\",$base,\"*) if [ -x \"$cmd\" ] && vo=$(\"$cmd\" --version </dev/null 2>\"${{verr:-/dev/null}}\"); then\n\
      [ -n \"$vo\" ] || [ -z \"$verr\" ] || vo=$(head -c 4096 \"$verr\" | grep -E '[0-9]+[.][0-9]+[.][0-9]+' | head -n 1)\n\
      if [ -z \"$vo\" ]; then vempty=1; else v=$(printf '%s\\n' \"$vo\" | head -n 5 | tr '\\t\\r\\n' '   '); fi; fi ;;\n\
  esac\n\
  printf 'CAND\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$rt\" \"$src\" \"$cmd\" \"$real\" \"$v\"\n\
  [ \"$vempty\" = 1 ] && printf 'VEMPTY\\t%s\\n' \"$cmd\"\n\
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
  if [ \"$isbun\" = 0 ] && [ -n \"$real\" ]; then\n\
    case \"$real\" in\n\
      */.bun/install/global/node_modules/*) broot=${{real%%/install/global/node_modules/*}}; isbun=1 ;;\n\
    esac\n\
    if [ \"$isbun\" = 0 ] && [ -n \"${{BUN_INSTALL:-}}\" ]; then\n\
      case \"$real\" in\n\
        \"${{BUN_INSTALL%/}}/install/global/node_modules/\"*) broot=${{BUN_INSTALL%/}}; isbun=1 ;;\n\
      esac\n\
    fi\n\
  fi\n\
  if [ \"$isbun\" = 1 ] && [ -n \"$real\" ]; then\n\
    bun=\n\
    if [ -x \"$broot/bin/bun\" ]; then bun=\"$broot/bin/bun\"; else bun=$(command -v bun 2>/dev/null || true); fi\n\
    broot_real=$(resolve \"$broot\") || broot_real=\n\
    lnk=\n\
    [ -L \"$cmd\" ] && lnk=$(readlink \"$cmd\" 2>/dev/null)\n\
    pj=\n\
    case \"$real\" in\n\
      */install/global/node_modules/*)\n\
        nm=${{real%%/install/global/node_modules/*}}/install/global/node_modules; rest=${{real#*/install/global/node_modules/}}\n\
        seg1=${{rest%%/*}}; r2=${{rest#*/}}; seg2=${{r2%%/*}}\n\
        case \"$seg1\" in @*) pdir=\"$nm/$seg1/$seg2\" ;; *) pdir=\"$nm/$seg1\" ;; esac\n\
        pj=$(tr ',' '\\n' < \"$pdir/package.json\" 2>/dev/null | sed -n 's/^[[:space:]{{]*\"name\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' | head -n 1) ;;\n\
      */node_modules/*)\n\
        nm=${{real%/node_modules/*}}/node_modules; rest=${{real##*/node_modules/}}\n\
        seg1=${{rest%%/*}}; r2=${{rest#*/}}; seg2=${{r2%%/*}}\n\
        case \"$seg1\" in @*) pdir=\"$nm/$seg1/$seg2\" ;; *) pdir=\"$nm/$seg1\" ;; esac\n\
        pj=$(tr ',' '\\n' < \"$pdir/package.json\" 2>/dev/null | sed -n 's/^[[:space:]{{]*\"name\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' | head -n 1) ;;\n\
    esac\n\
    printf 'BUN\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$cmd\" \"$broot\" \"$broot_real\" \"$bun\" \"$lnk\" \"$pj\"\n\
  fi\n\
  isvp=0; vproot=\n\
  case \"$real\" in\n\
    */.vite-plus/*) vproot=\"${{real%%/.vite-plus/*}}/.vite-plus\"; isvp=1 ;;\n\
    */.local/share/vite-plus/*) vproot=\"${{real%%/.local/share/vite-plus/*}}/.local/share/vite-plus\"; isvp=1 ;;\n\
  esac\n\
  if [ \"$isvp\" = 0 ]; then\n\
    case \"$cmd\" in\n\
      */.vite-plus/*) vproot=\"${{cmd%%/.vite-plus/*}}/.vite-plus\"; isvp=1 ;;\n\
      */.local/share/vite-plus/*) vproot=\"${{cmd%%/.local/share/vite-plus/*}}/.local/share/vite-plus\"; isvp=1 ;;\n\
    esac\n\
  fi\n\
  if [ \"$isvp\" = 1 ]; then\n\
    vp_bin=\n\
    for vc in \"$vproot/bin/vp\" \"${{cmd%/*}}/vp\" \"$HOME/.vite-plus/bin/vp\" \"$HOME/.local/share/vite-plus/bin/vp\" \"$(command -v vp 2>/dev/null || true)\"; do\n\
      case \"$vc\" in /*) [ -x \"$vc\" ] && {{ vp_bin=$vc; break; }} ;; esac\n\
    done\n\
    vp_pj=\n\
    case \"$real\" in\n\
      */lib/node_modules/*)\n\
        vnm=${{real%%/lib/node_modules/*}}/lib/node_modules; vrest=${{real#*/lib/node_modules/}}\n\
        vs1=${{vrest%%/*}}; vr2=${{vrest#*/}}; vs2=${{vr2%%/*}}\n\
        case \"$vs1\" in @*) vpdir=\"$vnm/$vs1/$vs2\" ;; *) vpdir=\"$vnm/$vs1\" ;; esac\n\
        vp_pj=$(tr ',' '\\n' < \"$vpdir/package.json\" 2>/dev/null | sed -n 's/^[[:space:]{{]*\"name\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' | head -n 1) ;;\n\
    esac\n\
    printf 'VP\\t%s\\t%s\\t%s\\n' \"$cmd\" \"$vp_bin\" \"$vp_pj\"\n\
  fi\n\
  brew_pre=\n\
  case \"$real\" in\n\
    */Cellar/*) brew_pre=${{real%%/Cellar/*}} ;;\n\
    */Caskroom/*) brew_pre=${{real%%/Caskroom/*}} ;;\n\
  esac\n\
  if [ -n \"$brew_pre\" ]; then\n\
    brew_bin=\n\
    if [ -x \"$brew_pre/bin/brew\" ]; then\n\
      brew_bin=\"$brew_pre/bin/brew\"\n\
    else\n\
      brew_bin=$(command -v brew 2>/dev/null || true)\n\
      case \"$brew_bin\" in /*) [ -x \"$brew_bin\" ] || brew_bin= ;; *) brew_bin= ;; esac\n\
    fi\n\
    printf 'BREW\\t%s\\t%s\\n' \"$cmd\" \"$brew_bin\"\n\
  fi\n\
  if [ \"$rt\" = {OPENCODEX} ] && [ -n \"$real\" ] && [ -f \"$real\" ]; then\n\
    ocx_w=0\n\
    real_dir=${{real%/*}}; [ -n \"$real_dir\" ] || real_dir=/\n\
    cmd_dir=${{cmd%/*}}; [ -n \"$cmd_dir\" ] || cmd_dir=/\n\
    [ -w \"$real_dir\" ] && [ -w \"$real\" ] && [ -w \"$cmd_dir\" ] && ocx_w=1\n\
    printf 'WRITABLE\\t%s\\t%s\\n' \"$cmd\" \"$ocx_w\"\n\
  fi\n\
  if [ -n \"$real\" ] && head -c 4096 \"$real\" 2>/dev/null | head -n 2 | grep -qx '{DESKTOP_SHIM_MARKER}'; then\n\
    cli=$(head -c 16384 \"$real\" | sed -n 's/^_ocx_cli=//p' | head -n 1)\n\
    printf 'SHIM\\t%s\\t%s\\n' \"$cmd\" \"$cli\"\n\
  fi\n\
}}\n\
is_grok_cand() {{\n\
  case \"$1\" in\n\
    */.grok/*|*/node_modules/@xai-official/grok/*|*/[Cc]askroom/[Gg]rok*|*/[Gg]rok|*/[Gg]rok-*|*/agent-host|*/agent-host-*) return 0 ;;\n\
  esac\n\
  case \"$3\" in\n\
    */.grok/*) return 0 ;;\n\
  esac\n\
  case \"$2\" in\n\
    [Gg]rok\\ *|[Gg]rok|*\"[unified]\"*|*\"[UNIFIED]\"*|*[Gg]rok-cli*|*xai-official/grok*) return 0 ;;\n\
  esac\n\
  return 1\n\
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
  path_prog=$prog\n\
  real=; v=\n\
  emit \"$rt\" path \"$p\" \"$progs\"\n\
  prog=$path_prog\n\
  cursor_found=0\n\
  if [ \"$rt\" = cursor ] && [ -n \"$p\" ] && ! is_grok_cand \"$real\" \"$v\" \"$p\"; then cursor_found=1; fi\n\
  path_v=$v; tries=0; seen=0\n\
  if [ -n \"$p\" ]; then\n\
    set -f; old_ifs=$IFS; IFS=:\n\
    for d in $PATH; do\n\
      c=\"$d/$prog\"\n\
      if [ \"$c\" = \"$p\" ]; then seen=1; continue; fi\n\
      if [ -n \"$d\" ] && [ \"$c\" != \"$p\" ] && [ -f \"$c\" ] && [ -x \"$c\" ]; then\n\
        cr=$(resolve \"$c\") || cr=\n\
        printf 'ALSO\\t%s\\t%s\\t%s\\n' \"$rt\" \"$c\" \"$cr\"\n\
        if [ \"$seen\" = 1 ] && [ \"$tries\" -lt 4 ] && {{ [ -z \"$path_v\" ] || {{ [ \"$rt\" = cursor ] && [ \"$cursor_found\" = 0 ]; }}; }}; then\n\
          real=; v=\n\
          emit \"$rt\" next \"$c\" \"$progs\"; prog=$path_prog; tries=$((tries + 1)); path_v=$v\n\
          if [ \"$rt\" = cursor ] && ! is_grok_cand \"$real\" \"$v\" \"$c\"; then cursor_found=1; fi\n\
        fi\n\
      fi\n\
    done\n\
    IFS=$old_ifs; set +f\n\
  fi\n\
  for a in $(printf '%s' \"$progs\" | tr ',' ' '); do\n\
    [ \"$a\" = \"$path_prog\" ] && continue\n\
    if [ \"$rt\" = cursor ]; then\n\
      alt_tries=0; alt_seen=\n\
      set -f; old_ifs=$IFS; IFS=:\n\
      for d in $PATH; do\n\
        [ -n \"$d\" ] || continue\n\
        ap=\"$d/$a\"\n\
        [ \"$ap\" != \"$p\" ] && [ -f \"$ap\" ] && [ -x \"$ap\" ] || continue\n\
        case \"$alt_seen\" in *\"|$ap|\"*) continue ;; esac\n\
        alt_seen=\"$alt_seen|$ap|\"\n\
        if [ \"$alt_tries\" -eq 0 ] || {{ [ \"$cursor_found\" = 0 ] && [ \"$alt_tries\" -lt 4 ]; }}; then\n\
          real=; v=\n\
          emit \"$rt\" next \"$ap\" \"$progs\"; alt_tries=$((alt_tries + 1))\n\
          if ! is_grok_cand \"$real\" \"$v\" \"$ap\"; then cursor_found=1; break; fi\n\
        else\n\
          break\n\
        fi\n\
      done\n\
      IFS=$old_ifs; set +f\n\
    else\n\
      ap=$(command -v \"$a\" 2>/dev/null || true)\n\
      case \"$ap\" in /*)\n\
        if [ \"$ap\" != \"$p\" ] && [ -f \"$ap\" ] && [ -x \"$ap\" ]; then\n\
          emit \"$rt\" next \"$ap\" \"$progs\"\n\
        fi ;;\n\
      esac\n\
    fi\n\
  done\n\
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
        platform = super::super::fleet_latest::REMOTE_PLATFORM_PROBE,
    )
}

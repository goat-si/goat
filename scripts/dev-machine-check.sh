#!/usr/bin/env bash
# Lane-machine tool check (AGENTS.md section 7): kache 2.4.0+ with kache-engine, its daemon running
# and the [cache] settings every lane machine uses. kache is a tool of the lane machines, not a
# dependency of the product: nothing in the repo names it, and CI (CI set) builds without it.
#
#   scripts/dev-machine-check.sh     exit 0 = ok; exit 1 = something is missing (printed, with the
#                                     commands to fix it); a heavy build must stop and the owner fix it
#
# Called by scripts/disk-preflight.sh and by scripts/build-dev-app.sh on the build host. It only reads:
# it never edits ~/.cargo/config.toml or the kache config (those are the owner's, AGENTS.md section 7).
set -u
# Rules come from origin/goat2, never from a stale checkout (scripts/lib/ops-fresh.sh).
if [ -f "$(dirname "$0")/lib/ops-fresh.sh" ]; then . "$(dirname "$0")/lib/ops-fresh.sh"; ops_fresh_guard "$0" "$@"; fi

# Windows (Git Bash, MSYS): paths from the Windows environment (USERPROFILE, CARGO_HOME) in a form bash can test.
# cygpath when there is one (Git Bash), else forward slashes (MSYS 1.0 has no cygpath but reads C:/Users/...).
posix_path() { cygpath -u "$1" 2>/dev/null || printf '%s' "$1" | tr '\\' '/'; }
# Git Bash or MSYS bash can start without HOME (only USERPROFILE is set); set -u would stop at the first "$HOME".
if [ -z "${HOME:-}" ] && [ -n "${USERPROFILE:-}" ]; then HOME="$(posix_path "$USERPROFILE")"; fi
export HOME="${HOME:-}"

host="$(hostname -s 2>/dev/null || hostname)"
if [ -n "${CI:-}" ]; then
  echo "dev-machine-check: CI ($host): kache is not required"
  exit 0
fi

min_version="2.4.0"
missing=()
fixes=()
add() { missing+=("$1"); [ -n "${2:-}" ] && fixes+=("$2"); }

# a >= b for dotted versions (numeric per part).
version_ge() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, x, "."); split(b, y, ".")
    for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
    exit 0
  }'
}

version=""
if ! command -v kache >/dev/null 2>&1; then
  add "kache is not installed" "cargo install kache --locked && kache init && kache daemon install"
else
  version="$(kache --version 2>/dev/null | awk '{print $2}')"
  if [ -z "$version" ]; then
    add "kache --version gave no version" "cargo install kache --locked --force"
  elif [ "${version%%.*}" = "1" ]; then
    add "kache $version is 1.x: 1.x runs dsymutil and floods target/ with .dSYM bundles" "cargo install kache --locked --force"
  elif ! version_ge "$version" "$min_version"; then
    add "kache $version is older than $min_version" "cargo install kache --locked --force"
  fi
  # kache-engine must come with this kache: beside the kache PATH finds, or beside the binary it
  # links to (an engine from another installation elsewhere on PATH does not count).
  kache_path="$(command -v kache)"
  kache_real="$kache_path"
  while [ -L "$kache_real" ]; do
    link="$(readlink "$kache_real")"
    case "$link" in /*) kache_real="$link" ;; *) kache_real="$(dirname "$kache_real")/$link" ;; esac
  done
  if [ ! -x "$(dirname "$kache_path")/kache-engine" ] && [ ! -x "$(dirname "$kache_real")/kache-engine" ]; then
    add "kache-engine is not beside $kache_path (it comes with kache 2.x)" "cargo install kache --locked --force"
  fi
  daemon_running() { kache daemon status --json 2>/dev/null | grep -q '"daemon_running": *true'; }
  if ! daemon_running; then
    # On hosts without a login service (cloud VMs without systemd) the daemon exits to reload its
    # config whenever ~/.config/kache/config.toml changes and nothing brings it back (2026-12-04). Start it
    # once; "kache daemon start" waits until it is ready. Never installs a service or edits config.
    if kache daemon start >/dev/null 2>&1 && daemon_running; then
      echo "dev-machine-check: the kache daemon was not running on $host: started the kache daemon (kache daemon start)"
    else
      add "the kache daemon is not running (kache daemon start did not bring it up)" "kache daemon install && kache daemon start"
    fi
  fi

  # [cache] settings: exact values, or a size that only has to be set (it differs per machine).
  config="$(kache config list 2>/dev/null || true)"
  value() { printf '%s\n' "$config" | sed -n "s/^cache\.$1 = //p" | head -1 | tr -d '"'; }
  for exact in "auto_clean_superseded_executables=2" "auto_clean_unused_units_days=3" \
    "auto_recover_targets=true" "auto_clean_orphaned_targets=true"; do
    key="${exact%%=*}"; want="${exact#*=}"; have="$(value "$key")"
    if [ "$have" != "$want" ]; then
      add "kache cache.$key is '${have:-unset}', must be $want" "kache config set cache.$key $want"
    fi
  done
  for sized in "local_max_size=30GiB" "auto_recover_min_free_bytes=40GiB"; do
    key="${sized%%=*}"; example="${sized#*=}"
    if [ -z "$(value "$key")" ]; then
      add "kache cache.$key is not set" "kache config set cache.$key \"$example\"   # size for this machine"
    fi
  done
fi

# cargo must run rustc through kache, and dev builds must not be incremental (MERGE_BACKLOG 3B.1, 2026-12-04: on
# every cloud lane VM the kache daemon ran with these settings and cached 0 B, because no cargo config named kache, while
# target/debug/incremental grew to 14-40 GB per checkout; kache cannot cache incremental crates). Read what cargo
# reads, in cargo's order: environment, then .cargo/config(.toml) from the working directory (where the caller runs
# cargo) up to /, then CARGO_HOME; the [profile.dev] fallback is the workspace root's Cargo.toml.
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
# cargo's home: CARGO_HOME, else ~/.cargo, where ~ on Windows is the profile folder (USERPROFILE), whatever the
# bash HOME says (MSYS 1.0 sets its own /home/<user>).
if [ -n "${CARGO_HOME:-}" ]; then cargo_home="$(posix_path "$CARGO_HOME")"
else
  case "$(uname -s 2>/dev/null)" in
    MINGW* | MSYS* | CYGWIN*) cargo_home="$(posix_path "${USERPROFILE:-$HOME}")/.cargo" ;;
    *) cargo_home="$HOME/.cargo" ;;
  esac
fi
# toml_get <file> <dotted key>: the value of "[a.b]" + "key = v" or a top-level "a.b.key = v". Table names and keys
# are compared with quotes and the spaces around dots removed ([profile."dev"], "build" . incremental); inline tables
# (profile = { dev = { ... } }) are not read.
toml_get() {
  awk -v want="$2" -v q="'" '
    function norm(x) { gsub(/"/, "", x); gsub(q, "", x); gsub(/[[:space:]]*\.[[:space:]]*/, ".", x); sub(/^[[:space:]]+/, "", x); sub(/[[:space:]]+$/, "", x); return x }
    /^[[:space:]]*(#|$)/ { next }
    /^[[:space:]]*\[/ { s = $0; sub(/^[[:space:]]*\[/, "", s); sub(/\][^\]]*$/, "", s); sect = norm(s); next }
    index($0, "=") > 0 {
      k = norm(substr($0, 1, index($0, "=") - 1))
      if ((sect == "" ? k : sect "." k) != want) next
      v = substr($0, index($0, "=") + 1); sub(/^[[:space:]]*/, "", v)
      if (v ~ /^"/) { sub(/^"/, "", v); sub(/".*$/, "", v) } else if (substr(v, 1, 1) == q) { v = substr(v, 2); sub(q ".*$", "", v) }
      else { sub(/[[:space:]]*#.*$/, "", v); sub(/[[:space:]]+$/, "", v) }
      print v; found = 1; exit
    }
    END { exit found ? 0 : 1 }' "$1" 2>/dev/null
}
cargo_config_files() {
  local d="$PWD" f
  while :; do
    for f in "$d/.cargo/config" "$d/.cargo/config.toml"; do [ -f "$f" ] && { echo "$f"; break; }; done
    [ "$d" = / ] && break
    d="$(dirname "$d")"
  done
  for f in "$cargo_home/config" "$cargo_home/config.toml"; do [ -f "$f" ] && { echo "$f"; break; }; done
}
# cargo_config_get <dotted key>: prints "<value> (<file>)" for the first config file that sets it.
# The file lists are read through here-strings, never < <(...): MSYS 1.0 bash (bash 3.1, first on PATH on some
# Windows machines) has no process substitution, so every config file was silently skipped there.
cargo_config_get() {
  local f v files
  files="$(cargo_config_files)"
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    if v="$(toml_get "$f" "$1")"; then echo "$v"; echo "$f"; return 0; fi
  done <<<"$files"
  return 1
}

wrapper=""; wrapper_from="no cargo config sets build.rustc-wrapper"
if [ -n "${RUSTC_WRAPPER+set}" ]; then wrapper="$RUSTC_WRAPPER"; wrapper_from="RUSTC_WRAPPER"
elif [ -n "${CARGO_BUILD_RUSTC_WRAPPER+set}" ]; then wrapper="$CARGO_BUILD_RUSTC_WRAPPER"; wrapper_from="CARGO_BUILD_RUSTC_WRAPPER"
elif got="$(cargo_config_get build.rustc-wrapper)"; then wrapper="$(sed -n 1p <<<"$got")"; wrapper_from="$(sed -n 2p <<<"$got")"
fi
case "$(basename "${wrapper:-none}")" in
  kache | kache.exe) ;;
  *) add "cargo does not run rustc through kache (rustc-wrapper is '${wrapper:-unset}', from $wrapper_from), so kache caches nothing" \
    "add under [build] in ~/.cargo/config.toml: rustc-wrapper = \"kache\"   (and unset any RUSTC_WRAPPER in the agent's launch environment)" ;;
esac

incremental=""; incremental_from=""
if [ -n "${CARGO_INCREMENTAL+set}" ]; then incremental="$CARGO_INCREMENTAL"; incremental_from="CARGO_INCREMENTAL"
elif [ -n "${CARGO_BUILD_INCREMENTAL+set}" ]; then incremental="$CARGO_BUILD_INCREMENTAL"; incremental_from="CARGO_BUILD_INCREMENTAL"
elif got="$(cargo_config_get build.incremental)"; then incremental="$(sed -n 1p <<<"$got")"; incremental_from="build.incremental in $(sed -n 2p <<<"$got")"
elif [ -n "${CARGO_PROFILE_DEV_INCREMENTAL+set}" ]; then incremental="$CARGO_PROFILE_DEV_INCREMENTAL"; incremental_from="CARGO_PROFILE_DEV_INCREMENTAL"
elif got="$(cargo_config_get profile.dev.incremental)"; then incremental="$(sed -n 1p <<<"$got")"; incremental_from="profile.dev.incremental in $(sed -n 2p <<<"$got")"
elif incremental="$(toml_get "$repo_root/Cargo.toml" profile.dev.incremental)"; then incremental_from="[profile.dev] in Cargo.toml"
else incremental="true"; incremental_from="cargo's dev default"
fi
case "$incremental" in
  0 | false) ;;
  *) add "dev builds are incremental ($incremental_from = $incremental): kache cannot cache them and target/debug/incremental grows" \
    "unset CARGO_INCREMENTAL in the agent's launch environment and remove incremental = true from cargo config (Cargo.toml [profile.dev] sets incremental = false)" ;;
esac

# Dev and test builds carry no debug info (AGENTS.md section 1): on macOS rustc or kache writes a .dSYM next to every
# test or bin executable built with any debug info (line-tables-only included), and on 2026-11-29 hundreds of them
# filled the build Macs. Root Cargo.toml sets [profile.dev] debug = false; refuse whatever turns it back on, in
# cargo's order: CARGO_PROFILE_DEV_DEBUG, then profile.dev.debug in cargo config, then the workspace Cargo.toml; and
# rustc flags with -g, a nonzero -C debuginfo or -C split-debuginfo=packed.
debug=""; debug_from=""
if [ -n "${CARGO_PROFILE_DEV_DEBUG+set}" ]; then debug="$CARGO_PROFILE_DEV_DEBUG"; debug_from="CARGO_PROFILE_DEV_DEBUG"
elif got="$(cargo_config_get profile.dev.debug)"; then debug="$(sed -n 1p <<<"$got")"; debug_from="profile.dev.debug in $(sed -n 2p <<<"$got")"
elif debug="$(toml_get "$repo_root/Cargo.toml" profile.dev.debug)"; then debug_from="[profile.dev] in Cargo.toml"
else debug="true"; debug_from="cargo's dev default"
fi
case "$debug" in
  0 | false | none) ;;
  *) add "dev builds carry debug info ($debug_from = $debug): on macOS every test and bin build writes a .dSYM" \
    "unset CARGO_PROFILE_DEV_DEBUG and remove profile.dev.debug from cargo config (Cargo.toml [profile.dev] sets debug = false); for file:line in backtrace frames use CARGO_PROFILE_DEV_DEBUG=line-tables-only for one cargo run, then cargo clean -p <crate>" ;;
esac
# debug_flag <rustflags>: prints the first flag that brings debug info back. Flags may be separated by spaces, the
# CARGO_ENCODED_RUSTFLAGS 0x1f byte, or written as a TOML array; "-C x" and "--codegen x" read as "-Cx".
debug_flag() {
  printf '%s' "$1" | tr '\037' ' ' | sed -e "s/[][,\"']/ /g" | awk '{
    for (i = 1; i <= NF; i++) {
      t = $i
      if ((t == "-C" || t == "--codegen") && i < NF) { i++; t = "-C" $i }
      else if (t ~ /^--codegen=/) t = "-C" substr(t, 11)
      if (t == "-g" || t == "-Csplit-debuginfo=packed") { print t; exit }
      if (t ~ /^-Cdebuginfo=/) { v = substr(t, 13); if (v != "0" && v != "none" && v != "false") { print t; exit } }
    }
  }'
}
# rustflags_entries <file>: "<key><TAB><value>" for every build.rustflags and target.<triple or cfg>.rustflags in a
# cargo config file: table, dotted and inline-table keys, multiline arrays joined onto one line. scan() drops a
# comment and counts brackets only outside "basic" and 'literal' strings, so "-C", # note / "debuginfo=2" or a ] in a
# comment cannot hide a flag.
rustflags_entries() {
  awk -v q="'" '
    function norm(x) { gsub(/"/, "", x); gsub(q, "", x); gsub(/[[:space:]]*\.[[:space:]]*/, ".", x); sub(/^[[:space:]]+/, "", x); sub(/[[:space:]]+$/, "", x); return x }
    function scan(s,   i, c, n, inq, out, d) {
      n = length(s); inq = ""; out = ""; d = 0
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1)
        if (inq != "") {
          if (inq == "\"" && c == "\\") { out = out c substr(s, i + 1, 1); i++; continue }
          if (c == inq) inq = ""
        } else if (c == "#") break
        else if (c == "\"" || c == q) inq = c
        else if (c == "[") d++
        else if (c == "]") d--
        out = out c
      }
      CODE = out; D = d
    }
    function emit() { if (key ~ /^(build\.rustflags$|target\.)/) print key "\t" val }
    open > 0 { scan($0); val = val " " CODE; open += D; if (open <= 0) { open = 0; emit() } next }
    /^[[:space:]]*(#|$)/ { next }
    /^[[:space:]]*\[/ { s = $0; sub(/^[[:space:]]*\[/, "", s); sub(/\][^\]]*$/, "", s); sect = norm(s); next }
    { scan($0); line = CODE }
    match(line, /(^|[^A-Za-z0-9_-])rustflags[[:space:]"\047]*=/) {
      lhs = norm(substr(line, 1, index(line, "=") - 1)); key = (sect == "" ? lhs : sect "." lhs)
      if (key !~ /rustflags$/) key = key ".rustflags"
      val = substr(line, RSTART + RLENGTH); scan(val); open = D
      if (open <= 0) { open = 0; emit() }
    }' "$1" 2>/dev/null
}
# Precedence (cargo): CARGO_ENCODED_RUSTFLAGS, then RUSTFLAGS, then every matching target.<triple>/<cfg>.rustflags
# (CARGO_TARGET_<TRIPLE>_RUSTFLAGS included), then build.rustflags (CARGO_BUILD_RUSTFLAGS included), array values merged
# across every config layer. Which target tables apply depends on the target, so below the two variables every target
# and build entry in every layer counts (fail closed).
bad_flag=""; flags_from=""
check_flags() { local f; f="$(debug_flag "$2")"; [ -n "$f" ] && [ -z "$bad_flag" ] && { bad_flag="$f"; flags_from="$1"; }; return 0; }
if [ -n "${CARGO_ENCODED_RUSTFLAGS+set}" ]; then check_flags CARGO_ENCODED_RUSTFLAGS "$CARGO_ENCODED_RUSTFLAGS"
elif [ -n "${RUSTFLAGS+set}" ]; then check_flags RUSTFLAGS "$RUSTFLAGS"
else
  for name in $(compgen -e | grep -E '^CARGO_TARGET_.+_RUSTFLAGS$'); do check_flags "$name" "${!name}"; done
  [ -n "${CARGO_BUILD_RUSTFLAGS+set}" ] && check_flags CARGO_BUILD_RUSTFLAGS "$CARGO_BUILD_RUSTFLAGS"
  config_files="$(cargo_config_files)"
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    entries="$(rustflags_entries "$file")"
    while IFS="$(printf '\t')" read -r key val; do
      [ -n "$key" ] && check_flags "$key in $file" "$val"
    done <<<"$entries"
  done <<<"$config_files"
fi
if [ -n "$bad_flag" ]; then
  add "dev builds carry debug info ($flags_from has $bad_flag): on macOS every test and bin build writes a .dSYM" \
    "remove $bad_flag from $flags_from (AGENTS.md section 1: no RUSTFLAGS that bring debug info back)"
fi

# Linux: goat2-host links OpenSSL through openssl-sys, which needs its headers through pkg-config. Without
# them a build fails half way, so a new machine fails here first (owner 2026-11-30).
if [ "$(uname -s)" = "Linux" ]; then
  if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists openssl; then
    add "pkg-config cannot find OpenSSL (openssl-sys needs libssl-dev, pkg-config and a C compiler)" \
      "sudo apt-get install -y libssl-dev pkg-config build-essential"
  fi
fi

if [ ${#missing[@]} -gt 0 ]; then
  echo "dev-machine-check: $host is not ready for GOAT 2 builds (AGENTS.md section 7):" >&2
  for m in "${missing[@]}"; do echo "  - $m" >&2; done
  if [ ${#fixes[@]} -gt 0 ]; then
    echo "fix (owner, once per machine; lanes never edit global config):" >&2
    printf '%s\n' "${fixes[@]}" | awk '!seen[$0]++ {print "  " $0}' >&2
  fi
  exit 1
fi
echo "dev-machine-check: ok, kache $version with its daemon and cache settings on $host"

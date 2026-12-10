#!/usr/bin/env bash
# Harness for scripts/dev-machine-check.sh: runs it in a scratch HOME with a stub kache (daemon state in a file) and
# pkg-config on PATH, and checks two things:
# - the kache daemon: on cloud VMs without systemd, so the daemon exits to reload its config and
#   nothing restarts it (a lane-merge preflight, 2026-12-04); the check starts it once and fails only if it stays down;
# - cargo itself: a machine where cargo does not run rustc through kache, or builds incrementally, is refused
#   (MERGE_BACKLOG 3B.1: every cloud lane VM had a healthy kache daemon caching 0 B while target/debug/incremental grew),
#   and so is one whose environment or cargo config turns dev debug info back on (AGENTS.md section 1: every such
#   test or bin build writes a .dSYM on macOS).
#
# usage: scripts/test-dev-machine-check.sh [<script under test>]   (default: scripts/dev-machine-check.sh)
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHECK="${1:-$ROOT/scripts/dev-machine-check.sh}"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# Stub kache 2.4.0 with the AGENTS.md section 7 settings. FAKE_DAEMON (a file) holds "running" or "down";
# "kache daemon start" sets it to running when FAKE_START=ok and fails otherwise. Every daemon call goes to FAKE_LOG.
STUB="$WORK/bin"; mkdir -p "$STUB"
cat > "$STUB/kache" <<'EOF'
#!/usr/bin/env bash
case "$1 ${2:-}" in
  "--version "*) echo "kache 2.4.0" ;;
  "daemon status")
    echo "daemon status" >> "$FAKE_LOG"
    if [ "$(cat "$FAKE_DAEMON")" = running ]; then echo '{"daemon_running": true}'; else echo '{"daemon_running": false}'; fi ;;
  "daemon start")
    echo "daemon start" >> "$FAKE_LOG"
    if [ "$FAKE_START" = ok ]; then echo running > "$FAKE_DAEMON"; else echo "error: daemon did not become ready" >&2; exit 1; fi ;;
  "daemon install") echo "daemon install" >> "$FAKE_LOG" ;;
  "config list") printf '%s\n' 'cache.auto_clean_orphaned_targets = true' 'cache.auto_clean_superseded_executables = 2' \
    'cache.auto_clean_unused_units_days = 3' 'cache.auto_recover_min_free_bytes = "120GiB"' \
    'cache.auto_recover_targets = true' 'cache.local_max_size = "30GiB"' ;;
esac
EOF
printf '#!/bin/sh\nexit 0\n' > "$STUB/kache-engine"
printf '#!/bin/sh\nexit 0\n' > "$STUB/pkg-config"
chmod +x "$STUB"/*
NOKACHE="$WORK/nokache"; mkdir -p "$NOKACHE"; cp "$STUB/pkg-config" "$NOKACHE/"

# A repo copy whose root Cargo.toml is the real one: the check reads [profile.dev] from it.
REPO="$WORK/repo"; mkdir -p "$REPO/scripts"
cp "$CHECK" "$REPO/scripts/dev-machine-check.sh"
cp "$ROOT/Cargo.toml" "$REPO/Cargo.toml"

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }

WRAP='[build]
rustc-wrapper = "kache"'
# newhome <name>: a fresh HOME ($H) with an empty ~/.cargo; the case writes its cargo config there.
H=""
newhome() { H="$WORK/home.$1"; rm -rf "$H"; mkdir -p "$H/.cargo"; }
# wrapped <name>: a fresh HOME whose cargo runs rustc through kache (the daemon cases).
wrapped() { newhome "$1"; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"; }
OUT=""; RC=0; RUNDIR=""
# run <daemon state> <start result> <stub dir> [VAR=value ...]: the check in a clean environment with HOME=$H, from
# $RUNDIR (default: the repo copy's root), where the caller would run cargo.
run() {
  local state=$1 start=$2 stub=$3; shift 3
  echo "$state" > "$WORK/daemon"; : > "$WORK/log"
  set +e
  OUT=$(cd "${RUNDIR:-$REPO}" && env -i PATH="$stub:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$H" FAKE_DAEMON="$WORK/daemon" \
    FAKE_LOG="$WORK/log" FAKE_START="$start" "$@" bash "$REPO/scripts/dev-machine-check.sh" 2>&1)
  RC=$?
  set -e
}
expect() {  # expect <name> <rc> <grep -E pattern>
  if [ "$RC" -ne "$2" ]; then fail "$1: exit $RC, want $2"; sed 's/^/    /' <<<"$OUT"; return; fi
  if ! grep -Eq -- "$3" <<<"$OUT"; then fail "$1: output lacks /$3/"; sed 's/^/    /' <<<"$OUT"; return; fi
  ok "$1"
}
starts() { grep -c '^daemon start$' "$WORK/log" || true; }
# check <name> <rc> <pattern> [VAR=value ...]: a cargo-side case with the daemon running.
check() { local name=$1 rc=$2 pat=$3; shift 3; run running ok "$STUB" "$@"; expect "$name" "$rc" "$pat"; }

echo "==> the kache daemon"
wrapped running; run running ok "$STUB"
expect "daemon running: ok" 0 "^dev-machine-check: ok"
[ "$(starts)" = 0 ] && ok "daemon running: never started" || fail "daemon running: started it anyway"

wrapped down; run down ok "$STUB"
expect "daemon down, start works: started once and ok" 0 "^dev-machine-check: ok"
expect "daemon down, start works: says it started the daemon" 0 "started the kache daemon"
[ "$(starts)" = 1 ] && ok "daemon down: exactly one kache daemon start" || fail "daemon down: $(starts) starts"
! grep -q 'daemon install' "$WORK/log" && ok "daemon down: no service installed" || fail "daemon down: installed a service"

wrapped downfail; run down fail "$STUB"
expect "daemon down, start fails: refused" 1 "the kache daemon is not running"
[ "$(starts)" = 1 ] && ok "daemon down, start fails: tried once" || fail "daemon down, start fails: $(starts) starts"

wrapped nokache; run down ok "$NOKACHE"
expect "kache not installed: refused without starting anything" 1 "kache is not installed"

newhome ci; run down ok "$STUB" CI=1
expect "CI: kache not required, nothing started" 0 "CI .*not required"
[ "$(starts)" = 0 ] && ok "CI: never started" || fail "CI: started the daemon"

echo "==> cargo runs rustc through kache, never incrementally"
newhome none
check "no cargo config: refused, cargo never calls kache" 1 "rustc through kache"

newhome wrapped; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "[build] rustc-wrapper = kache: ok (auto_recover_min_free_bytes 120GiB is fine)" 0 "^dev-machine-check: ok"

newhome dotted; printf '%s\n' 'build.rustc-wrapper = "/opt/kache/bin/kache" # full path' > "$H/.cargo/config.toml"
check "dotted build.rustc-wrapper with a path to kache: ok" 0 "^dev-machine-check: ok"

newhome literal; printf '%s\n' '[build]' "rustc-wrapper = 'kache' # TOML literal string" > "$H/.cargo/config.toml"
check "literal-string rustc-wrapper: ok" 0 "^dev-machine-check: ok"

newhome other; printf '%s\n' '[build]' 'rustc-wrapper = "sccache"' > "$H/.cargo/config.toml"
check "another wrapper: refused" 1 "rustc-wrapper is 'sccache'"

newhome envwrap
check "RUSTC_WRAPPER=kache without config: ok" 0 "^dev-machine-check: ok" RUSTC_WRAPPER=kache

newhome envempty; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "empty RUSTC_WRAPPER overrides the config: refused" 1 "rustc through kache" RUSTC_WRAPPER=

newhome cargohome; mkdir -p "$WORK/ch"; printf '%s\n' "$WRAP" > "$WORK/ch/config.toml"
check "CARGO_HOME config is read: ok" 0 "^dev-machine-check: ok" CARGO_HOME="$WORK/ch"

newhome incenv; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "CARGO_INCREMENTAL=1: refused" 1 "incremental" CARGO_INCREMENTAL=1

newhome inccfg; printf '%s\n' "$WRAP" 'incremental = true' > "$H/.cargo/config.toml"
check "config build.incremental = true: refused" 1 "incremental"

newhome inc0; printf '%s\n' "$WRAP" 'incremental = true' > "$H/.cargo/config.toml"
check "CARGO_INCREMENTAL=0 wins over the config: ok" 0 "^dev-machine-check: ok" CARGO_INCREMENTAL=0

newhome quoted; printf '%s\n' "$WRAP" '' '[profile."dev"]' 'incremental = true' > "$H/.cargo/config.toml"
check "quoted table [profile.\"dev\"] incremental = true: refused" 1 "profile.dev.incremental"

newhome spaced; printf '%s\n' '"build" . "rustc-wrapper" = "kache"' > "$H/.cargo/config.toml"
check "quoted dotted key with spaces: ok" 0 "^dev-machine-check: ok"

newhome nested; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
mkdir -p "$REPO/sub/.cargo"; printf '%s\n' '[build]' 'incremental = true' > "$REPO/sub/.cargo/config.toml"
RUNDIR="$REPO/sub" check "config in the working directory is read (cargo starts there): refused" 1 "build.incremental in .*/sub/.cargo"
RUNDIR=""; rm -rf "$REPO/sub"

echo "==> dev builds carry no debug info (no .dSYM)"
newhome dbgenv; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "CARGO_PROFILE_DEV_DEBUG=line-tables-only: refused" 1 "debug info .*CARGO_PROFILE_DEV_DEBUG" CARGO_PROFILE_DEV_DEBUG=line-tables-only
check "CARGO_PROFILE_DEV_DEBUG=0: ok" 0 "^dev-machine-check: ok" CARGO_PROFILE_DEV_DEBUG=0
check "CARGO_PROFILE_DEV_DEBUG=none: ok" 0 "^dev-machine-check: ok" CARGO_PROFILE_DEV_DEBUG=none

newhome dbgcfg; printf '%s\n' "$WRAP" '' '[profile.dev]' 'debug = true' > "$H/.cargo/config.toml"
check "config profile.dev.debug = true: refused" 1 "debug info .*profile.dev.debug in "
check "CARGO_PROFILE_DEV_DEBUG=false wins over the config: ok" 0 "^dev-machine-check: ok" CARGO_PROFILE_DEV_DEBUG=false

newhome dbgflags; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "RUSTFLAGS=-g: refused" 1 "debug info .*RUSTFLAGS" RUSTFLAGS=-g
check "RUSTFLAGS='-C debuginfo=1': refused" 1 "debug info .*RUSTFLAGS" "RUSTFLAGS=-C debuginfo=1"
check "RUSTFLAGS=-Cdebuginfo=line-tables-only: refused" 1 "debug info .*RUSTFLAGS" RUSTFLAGS=-Cdebuginfo=line-tables-only
check "RUSTFLAGS='-C split-debuginfo=packed': refused" 1 "debug info .*RUSTFLAGS" "RUSTFLAGS=-C split-debuginfo=packed"
check "RUSTFLAGS='-C debuginfo=0 -W unused': ok" 0 "^dev-machine-check: ok" "RUSTFLAGS=-C debuginfo=0 -W unused"
check "RUSTFLAGS=-Cforce-frame-pointers: ok" 0 "^dev-machine-check: ok" RUSTFLAGS=-Cforce-frame-pointers=yes

newhome dbgrf; printf '%s\n' "$WRAP" 'rustflags = ["-C", "debuginfo=2"]' > "$H/.cargo/config.toml"
check "config build.rustflags with debuginfo=2: refused" 1 "debug info .*build.rustflags in "
check "RUSTFLAGS wins over build.rustflags: ok" 0 "^dev-machine-check: ok" RUSTFLAGS=-Wunused

newhome dbgtgt; printf '%s\n' "$WRAP" '' '[target.aarch64-apple-darwin]' 'rustflags = ["-g"]' > "$H/.cargo/config.toml"
check "config target.<triple>.rustflags with -g: refused" 1 "debug info .*target.aarch64-apple-darwin.rustflags in "
check "RUSTFLAGS wins over target rustflags: ok" 0 "^dev-machine-check: ok" RUSTFLAGS=-Wunused

newhome dbgcfgt; printf '%s\n' "$WRAP" '' "[target.'cfg(target_os = \"macos\")']" 'rustflags = [' '  "-C",' '  "debuginfo=2",' ']' \
  > "$H/.cargo/config.toml"
check "config target.<cfg>.rustflags as a multiline array: refused" 1 "debug info .*target.cfg.*rustflags in "

newhome dbgcmt; printf '%s\n' "$WRAP" 'rustflags = [' '  "-C", # codegen option' '  "debuginfo=2",' ']' > "$H/.cargo/config.toml"
check "multiline array with an inline comment between -C and its value: refused" 1 "debug info .*build.rustflags in "

newhome dbgbrk; printf '%s\n' "$WRAP" 'rustflags = [ # see [notes]' '  "-Wunused", # not ] the end' '  "-g",' ']' > "$H/.cargo/config.toml"
check "comments holding brackets do not end the array early: refused" 1 "debug info .*build.rustflags in "

newhome dbgstr; printf '%s\n' "$WRAP" 'rustflags = ["--cfg=x=\"#]\"", "-g"]' > "$H/.cargo/config.toml"
check "a # or ] inside a string is not a comment or an array end: refused" 1 "debug info .*build.rustflags in "

newhome dbginl; printf '%s\n' 'target.x86_64-unknown-linux-gnu = { rustflags = ["-Cdebuginfo=1"] }' "$WRAP" > "$H/.cargo/config.toml"
check "config inline-table target rustflags: refused" 1 "debug info .*target.x86_64-unknown-linux-gnu.rustflags in "

newhome dbgtenv; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "CARGO_TARGET_<TRIPLE>_RUSTFLAGS=-g: refused" 1 "debug info .*CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS" \
  CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS=-g

newhome dbglayer; printf '%s\n' '[build]' 'rustflags = ["-Wunused"]' > "$H/.cargo/config.toml"
mkdir -p "$REPO/.cargo"; printf '%s\n' "$WRAP" 'rustflags = ["-W", "dead_code"]' > "$REPO/.cargo/config.toml"
check "build.rustflags in two layers, neither with debug info: ok" 0 "^dev-machine-check: ok"
printf '%s\n' '[build]' 'rustflags = ["-g"]' > "$H/.cargo/config.toml"
check "build.rustflags merged across layers (debug info only in CARGO_HOME): refused" 1 "debug info .*build.rustflags in .*home.dbglayer"
rm -rf "$REPO/.cargo"

newhome dbgroot; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
cp "$REPO/Cargo.toml" "$WORK/Cargo.toml.real"
sed 's/^debug = false$/debug = "line-tables-only"/' "$WORK/Cargo.toml.real" > "$REPO/Cargo.toml"
check "root Cargo.toml [profile.dev] debug turned back on: refused" 1 "debug info .*Cargo.toml"
cp "$WORK/Cargo.toml.real" "$REPO/Cargo.toml"
check "the real root Cargo.toml: ok" 0 "^dev-machine-check: ok"

echo "==> Windows: no HOME (Git Bash, MSYS set only USERPROFILE), bash 3.1 without process substitution (MSYS 1.0)"
newhome profile; printf '%s\n' "$WRAP" > "$H/.cargo/config.toml"
check "HOME empty, USERPROFILE set: cargo config read from there: ok" 0 "^dev-machine-check: ok" HOME= USERPROFILE="$H"
newhome profiledbg; printf '%s\n' "$WRAP" 'rustflags = ["-g"]' > "$H/.cargo/config.toml"
check "HOME empty, USERPROFILE set: its rustflags are still read: refused" 1 "debug info .*build.rustflags in " \
  HOME= USERPROFILE="$H"
grep -nE '^[^#]*<\(' "$REPO/scripts/dev-machine-check.sh" >/dev/null \
  && fail "dev-machine-check.sh uses <(...): MSYS 1.0 bash 3.1 has no process substitution and skips every config" \
  || ok "no process substitution (MSYS 1.0 bash 3.1 has none)"

echo
if [ "$FAILS" -gt 0 ]; then echo "test-dev-machine-check: $FAILS failure(s)"; exit 1; fi
echo "test-dev-machine-check: all passed"

#!/usr/bin/env bash
# Harness for scripts/dev-machine-check.sh: runs it in a scratch HOME with a stub kache (daemon state in a file) and
# pkg-config on PATH, and checks two things:
# - the kache daemon: on cloud VMs without systemd, so the daemon exits to reload its config and
#   nothing restarts it (a lane-merge preflight, 2026-12-04); the check starts it once and fails only if it stays down;
# - cargo itself: a machine where cargo does not run rustc through kache, or builds incrementally, is refused
#   (MERGE_BACKLOG 3B.1: every cloud lane VM had a healthy kache daemon caching 0 B while target/debug/incremental grew).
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

# GOAT agent shells export CI, so CI alone must not skip the check (coordinator 2026-12-04: every lane run skipped it).
newhome ci; run down fail "$STUB" CI=1
expect "CI=1 alone (agent shells export it) still checks: refused here" 1 "rustc through kache"
newhome gha; run down ok "$STUB" CI=true GITHUB_ACTIONS=true
expect "a GitHub Actions runner: kache not required" 0 "CI runner .*not required"
[ "$(starts)" = 0 ] && ok "a GitHub Actions runner: nothing started" || fail "GitHub Actions: started the daemon"
newhome skip; run down ok "$STUB" GOAT2_DEV_MACHINE_CHECK=skip
expect "GOAT2_DEV_MACHINE_CHECK=skip: skipped, and it says why" 0 "skipped: GOAT2_DEV_MACHINE_CHECK=skip"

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

echo
if [ "$FAILS" -gt 0 ]; then echo "test-dev-machine-check: $FAILS failure(s)"; exit 1; fi
echo "test-dev-machine-check: all passed"

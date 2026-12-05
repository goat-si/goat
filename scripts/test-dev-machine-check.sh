#!/usr/bin/env bash
# Harness for scripts/dev-machine-check.sh: runs it in a scratch HOME with a stub kache (daemon state in a file) and
# pkg-config on PATH. On the cc VMs there is no systemd user session, so the kache daemon cannot run as a service; it
# exits to reload its config whenever ~/.config/kache/config.toml changes and nothing restarts it (cc-08 lane-merge
# preflight 2026-12-04: "the kache daemon is not running"). The check starts it once and fails only if it stays down.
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
    'cache.auto_clean_unused_units_days = 3' 'cache.auto_recover_min_free_bytes = "40GiB"' \
    'cache.auto_recover_targets = true' 'cache.local_max_size = "30GiB"' ;;
esac
EOF
printf '#!/bin/sh\nexit 0\n' > "$STUB/kache-engine"
printf '#!/bin/sh\nexit 0\n' > "$STUB/pkg-config"
chmod +x "$STUB"/*
NOKACHE="$WORK/nokache"; mkdir -p "$NOKACHE"; cp "$STUB/pkg-config" "$NOKACHE/"

REPO="$WORK/repo"; mkdir -p "$REPO/scripts" "$WORK/home"
cp "$CHECK" "$REPO/scripts/dev-machine-check.sh"
[ -f "$ROOT/Cargo.toml" ] && cp "$ROOT/Cargo.toml" "$REPO/Cargo.toml"

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
OUT=""; RC=0
# run <daemon state> <start result> <stub dir> [VAR=value ...]: runs the check in a clean environment.
run() {
  local state=$1 start=$2 stub=$3; shift 3
  echo "$state" > "$WORK/daemon"; : > "$WORK/log"
  set +e
  OUT=$(cd "$REPO" && env -i PATH="$stub:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$WORK/home" FAKE_DAEMON="$WORK/daemon" \
    FAKE_LOG="$WORK/log" FAKE_START="$start" "$@" bash scripts/dev-machine-check.sh 2>&1)
  RC=$?
  set -e
}
expect() {  # expect <name> <rc> <grep -E pattern>
  if [ "$RC" -ne "$2" ]; then fail "$1: exit $RC, want $2"; sed 's/^/    /' <<<"$OUT"; return; fi
  if ! grep -Eq -- "$3" <<<"$OUT"; then fail "$1: output lacks /$3/"; sed 's/^/    /' <<<"$OUT"; return; fi
  ok "$1"
}
starts() { grep -c '^daemon start$' "$WORK/log" || true; }

run running ok "$STUB"
expect "daemon running: ok" 0 "^dev-machine-check: ok"
[ "$(starts)" = 0 ] && ok "daemon running: never started" || fail "daemon running: started it anyway"

run down ok "$STUB"
expect "daemon down, start works: started once and ok" 0 "^dev-machine-check: ok"
expect "daemon down, start works: says it started the daemon" 0 "started the kache daemon"
[ "$(starts)" = 1 ] && ok "daemon down: exactly one kache daemon start" || fail "daemon down: $(starts) starts"
! grep -q 'daemon install' "$WORK/log" && ok "daemon down: no service installed" || fail "daemon down: installed a service"

run down fail "$STUB"
expect "daemon down, start fails: refused" 1 "the kache daemon is not running"
[ "$(starts)" = 1 ] && ok "daemon down, start fails: tried once" || fail "daemon down, start fails: $(starts) starts"

run down ok "$NOKACHE"
expect "kache not installed: refused without starting anything" 1 "kache is not installed"

run down ok "$STUB" CI=1
expect "CI: kache not required, nothing started" 0 "CI .*not required"
[ "$(starts)" = 0 ] && ok "CI: never started" || fail "CI: started the daemon"

echo
if [ "$FAILS" -gt 0 ]; then echo "test-dev-machine-check: $FAILS failure(s)"; exit 1; fi
echo "test-dev-machine-check: all passed"

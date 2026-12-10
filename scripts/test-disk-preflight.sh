#!/usr/bin/env bash
# Harness for scripts/disk-preflight.sh: runs a copy in a scratch repo (scratch HOME, stub dev-machine-check.sh) and
# checks that leftover .dSYM bundles in this worktree's target/ are reported with their count and size, never deleted
# (AGENTS.md section 1: old bundles stay until the lane's one-time cargo clean, and the preflight only reports).
#
# usage: scripts/test-disk-preflight.sh [<script under test>]   (default: scripts/disk-preflight.sh)
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHECK="${1:-$ROOT/scripts/disk-preflight.sh}"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

REPO="$WORK/repo"; mkdir -p "$REPO/scripts" "$WORK/home"
cp "$CHECK" "$REPO/scripts/disk-preflight.sh"
printf '#!/bin/sh\necho "dev-machine-check: stub ok"\n' > "$REPO/scripts/dev-machine-check.sh"
chmod +x "$REPO/scripts/"*.sh

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
OUT=""; RC=0
# run [VAR=value ...]: the preflight in a clean environment; HOME is the scratch home unless the args say otherwise.
run() {
  set +e
  OUT=$(cd "$REPO" && env -i PATH="/usr/bin:/bin:/usr/sbin:/sbin" GOAT2_OPS_FRESH=1 \
    GOAT2_MIN_FREE_GB=0 GOAT2_WARN_FREE_GB=0 "${@:-HOME=$WORK/home}" bash "$REPO/scripts/disk-preflight.sh" 2>&1)
  RC=$?
  set -e
}
# bundle <path>: a .dSYM bundle as rustc/kache writes it, with a 1 MB DWARF file.
bundle() { mkdir -p "$1/Contents/Resources/DWARF"; head -c 1048576 /dev/zero > "$1/Contents/Resources/DWARF/$(basename "$1" .dSYM)"; }

echo "==> no .dSYM: no warning"
mkdir -p "$REPO/target/debug/deps"
run
[ "$RC" -eq 0 ] && ok "clean target: exit 0" || { fail "clean target: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
! grep -q 'dSYM' <<<"$OUT" && ok "clean target: says nothing about .dSYM" || fail "clean target: mentions .dSYM"

echo "==> leftover .dSYM bundles: warned with count and size, kept"
bundle "$REPO/target/debug/deps/goat2_host-1a2b.dSYM"
bundle "$REPO/target/debug/deps/worktree_threads-3c4d.dSYM"
bundle "$REPO/target/debug/goat2-host.dSYM"
run
[ "$RC" -eq 0 ] && ok "bundles: still exit 0 (a warning, never a refusal)" || { fail "bundles: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
grep -Eq 'WARNING: 3 \.dSYM bundles? .*target' <<<"$OUT" && ok "bundles: counted (3)" || { fail "bundles: no count"; sed 's/^/    /' <<<"$OUT"; }
grep -Eq '[0-9.]+ (MB|GB)' <<<"$(grep dSYM <<<"$OUT")" && ok "bundles: size shown" || fail "bundles: no size"
grep -q 'cargo clean' <<<"$OUT" && ok "bundles: names the fix" || fail "bundles: no fix named"
[ -d "$REPO/target/debug/deps/goat2_host-1a2b.dSYM" ] && [ -d "$REPO/target/debug/goat2-host.dSYM" ] \
  && ok "bundles: nothing deleted" || fail "bundles: the preflight deleted a bundle"

echo "==> no HOME (Windows Git Bash sets only USERPROFILE): USERPROFILE is the home"
mkdir -p "$WORK/profile"
run USERPROFILE="$WORK/profile"
[ "$RC" -eq 0 ] && ok "no HOME: exit 0" || { fail "no HOME: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
! grep -q 'unbound variable' <<<"$OUT" && ok "no HOME: no unbound variable" || fail "no HOME: unbound variable"
[ -e "$WORK/profile/.cache/goat2/.metadata_never_index" ] && ok "no HOME: markers under USERPROFILE" \
  || fail "no HOME: no marker under USERPROFILE"
grep -q 'dev-machine-check: stub ok' <<<"$OUT" && ok "no HOME: dev-machine-check still runs" || fail "no HOME: check skipped"

echo "==> neither HOME nor USERPROFILE: free-space check still runs, nothing written under /"
run GOAT2_TEST_NO_HOME=1
[ "$RC" -eq 0 ] && ok "no home at all: exit 0" || { fail "no home at all: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
grep -q '^disk-preflight: ok' <<<"$OUT" && ok "no home at all: free space reported" || fail "no home at all: no report"

echo
if [ "$FAILS" -gt 0 ]; then echo "test-disk-preflight: $FAILS failure(s)"; exit 1; fi
echo "test-disk-preflight: all passed"

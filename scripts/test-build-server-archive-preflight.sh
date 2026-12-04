#!/usr/bin/env bash
# Harness for the disk-preflight decision of scripts/build-goat2-server-archive.sh: only a GitHub Actions runner
# (the release workflow) or GOAT2_DISK_PREFLIGHT=skip skips it; CI alone does not, because GOAT agent shells export CI
# (coordinator 2026-12-04). Runs a fixture copy with fake uname (Linux), a fake disk-preflight.sh that records it ran and
# refuses, and a fake cargo that stops the script at its first build step. Never builds anything.
# usage: scripts/test-build-server-archive-preflight.sh
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid

FIX="$WORK/repo"; mkdir -p "$FIX/scripts"
cp "$ROOT/scripts/build-goat2-server-archive.sh" "$FIX/scripts/"
cat > "$FIX/scripts/disk-preflight.sh" <<'EOF'
#!/usr/bin/env bash
echo "FAKE disk-preflight ran"
exit 1
EOF
chmod +x "$FIX/scripts/disk-preflight.sh"
git -C "$FIX" init -q && git -C "$FIX" add -A && git -C "$FIX" commit -q -m fixture
printf '%s\n' '-----BEGIN PUBLIC KEY-----' 'fixture' '-----END PUBLIC KEY-----' > "$WORK/key.pem"

FAKES="$WORK/bin"; mkdir -p "$FAKES"
cat > "$FAKES/uname" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in -m) echo x86_64 ;; *) echo Linux ;; esac
EOF
cat > "$FAKES/cargo" <<'EOF'
#!/usr/bin/env bash
echo "FAKE cargo reached"
exit 97
EOF
chmod +x "$FAKES"/*

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
OUT=""; RC=0
run() {  # run [VAR=value ...]: the archive script in a clean environment
  set +e
  OUT=$(env -i PATH="$FAKES:/usr/bin:/bin" HOME="$WORK/home" "$@" bash "$FIX/scripts/build-goat2-server-archive.sh" "$WORK/out" --public-key-file "$WORK/key.pem" 2>&1)
  RC=$?
  set -e
}
ran() { grep -q 'FAKE disk-preflight ran' <<<"$OUT"; }
reached_cargo() { grep -q 'FAKE cargo reached' <<<"$OUT"; }

run CI=1
ran && ! reached_cargo && [ "$RC" -ne 0 ] && ok "CI=1 alone (agent shells export it): disk-preflight runs and its refusal stops the build" ||
  { fail "CI=1 alone: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
run CI=true GITHUB_ACTIONS=true
! ran && reached_cargo && ok "GitHub Actions runner (the release workflow): no preflight, the build goes on" ||
  { fail "GitHub Actions: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
run GOAT2_DISK_PREFLIGHT=skip
! ran && reached_cargo && ok "GOAT2_DISK_PREFLIGHT=skip: no preflight, the build goes on" ||
  { fail "explicit skip: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
run
ran && ! reached_cargo && ok "no CI at all: disk-preflight runs" || { fail "plain run: exit $RC"; sed 's/^/    /' <<<"$OUT"; }

echo
if [ "$FAILS" -gt 0 ]; then echo "test-build-server-archive-preflight: $FAILS failure(s)"; exit 1; fi
echo "test-build-server-archive-preflight: all passed"

#!/usr/bin/env bash
# Harness for the origin/goat2 freshness guard of scripts/dev-machine-check.sh, scripts/disk-preflight.sh and
# scripts/sweep-lane.sh (owner 2026-12-04: one lane VM's ~/Developer/goat2 was 1,592 commits behind, so its
# dev-machine-check demanded auto_clean_unused_units_days=7 while goat2 says 3). A fixture origin's goat2 is one
# commit ahead of a checkout whose copies print "STALE RULES"; run from the checkout, every script must apply
# origin/goat2's rules and say so, and must leave the checkout as it was.
# usage: scripts/test-ops-fresh.sh [<scripts dir under test>]   (default: this checkout's scripts/)
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${1:-$ROOT/scripts}"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }

SCRIPTS="dev-machine-check.sh disk-preflight.sh sweep-lane.sh"
git init -q --bare -b goat2 "$WORK/origin.git"
git clone -q "$WORK/origin.git" "$WORK/seed" 2>/dev/null
(
  cd "$WORK/seed"
  git checkout -q -b goat2
  mkdir -p scripts
  cp -R "$SRC"/. scripts/
  cp "$ROOT/Cargo.toml" Cargo.toml
  # The stale commit: the same scripts, each printing STALE RULES right after its freshness guard (or its shebang
  # when it has none).
  for s in $SCRIPTS; do
    if grep -q ops_fresh_guard "scripts/$s"; then
      awk '{ print } (!done && /ops_fresh_guard/) { print "echo \"STALE RULES $(basename \"$0\")\""; done = 1 }' "scripts/$s" > "scripts/$s.tmp"
    else
      awk '{ print } NR == 1 { print "echo \"STALE RULES $(basename \"$0\")\"" }' "scripts/$s" > "scripts/$s.tmp"
    fi
    cat "scripts/$s.tmp" > "scripts/$s"; rm "scripts/$s.tmp"   # keeps the file mode (disk-preflight runs its sibling)
  done
  git add -A; git commit -q -m stale; git push -q origin goat2
)
STALE=$(git -C "$WORK/seed" rev-parse HEAD)
(
  cd "$WORK/seed"
  cp -R "$SRC"/. scripts/
  git add -A; git commit -q -m current; git push -q origin goat2
)
git clone -q "$WORK/origin.git" "$WORK/home/Developer/goat2" 2>/dev/null
OPS="$WORK/home/Developer/goat2"
git -C "$OPS" checkout -q goat2 2>/dev/null || git -C "$OPS" checkout -q -b goat2 origin/goat2
git -C "$OPS" reset -q --hard "$STALE"

OUT=""; RC=0
# PATHDIRS: extra directories in front of PATH (a fake git for the slow-origin case).
PATHDIRS=""
run() {  # run <script> [args...]; env: extra VAR=value pairs in EXTRA
  set +e
  OUT=$(cd "$OPS" && env -i PATH="${PATHDIRS:+$PATHDIRS:}/usr/bin:/bin:/usr/sbin:/sbin" HOME="$WORK/home" GIT_CONFIG_GLOBAL=/dev/null \
    GIT_CONFIG_NOSYSTEM=1 CI=1 GOAT2_MIN_FREE_GB=0 GOAT2_WARN_FREE_GB=0 TMPDIR="$WORK/tmp" ${EXTRA:-} bash "scripts/$1" "${@:2}" 2>&1)
  RC=$?
  set -e
}
mkdir -p "$WORK/tmp"
for s in $SCRIPTS; do
  args=(); [ "$s" = sweep-lane.sh ] && args=(--list)
  EXTRA="" run "$s" "${args[@]+"${args[@]}"}"
  if [ "$RC" -eq 0 ] && ! grep -q 'STALE RULES' <<<"$OUT" && grep -q 'using origin/goat2 rules (checkout 1 commits behind)' <<<"$OUT"; then
    ok "$s in a checkout 1 commit behind runs origin/goat2's rules and says so"
  else
    fail "$s in a stale checkout: exit $RC"; sed 's/^/    /' <<<"$OUT"
  fi
done
[ "$(git -C "$OPS" rev-parse HEAD)" = "$STALE" ] && [ -z "$(git -C "$OPS" status --porcelain)" ] &&
  ok "the stale checkout is left as it was (HEAD and files)" || fail "the guard changed the checkout"

EXTRA="GOAT2_OPS_FRESH=1" run dev-machine-check.sh
grep -q 'STALE RULES' <<<"$OUT" && ! grep -q 'using origin/goat2' <<<"$OUT" &&
  ok "GOAT2_OPS_FRESH=1 runs this checkout's copy" || { fail "GOAT2_OPS_FRESH=1"; sed 's/^/    /' <<<"$OUT"; }

git -C "$OPS" remote set-url origin "$WORK/no-such-origin.git"
EXTRA="" run dev-machine-check.sh
[ "$RC" -eq 0 ] && grep -q 'STALE RULES' <<<"$OUT" && grep -q 'could not fetch origin/goat2' <<<"$OUT" &&
  ok "offline: warns and runs this checkout's copy" || { fail "offline: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
git -C "$OPS" remote set-url origin "$WORK/origin.git"

# Review P2: a fetch that hangs past the cap, under sweep-lane.sh's set -e: warn and go on with this copy, exit 0.
REAL_GIT="$(command -v git)"
mkdir -p "$WORK/slowgit"
cat > "$WORK/slowgit/git" <<EOF
#!/usr/bin/env bash
for a in "\$@"; do [ "\$a" = fetch ] && { sleep 60; exit 1; }; done
exec "$REAL_GIT" "\$@"
EOF
chmod +x "$WORK/slowgit/git"
PATHDIRS="$WORK/slowgit" EXTRA="GOAT2_OPS_FRESH_FETCH_SECONDS=1" run sweep-lane.sh --list
[ "$RC" -eq 0 ] && grep -q 'could not fetch origin/goat2' <<<"$OUT" && grep -q 'STALE RULES' <<<"$OUT" &&
  ok "sweep-lane.sh (set -e), origin hangs past the fetch cap: warns and runs this copy" ||
  { fail "slow origin under set -e: exit $RC"; sed 's/^/    /' <<<"$OUT"; }

# Review P2: origin's copy exits nonzero: the exit code comes through and the temporary copy is removed.
EXTRA="" run sweep-lane.sh "$WORK/no-such-lane"
[ "$RC" -eq 1 ] && grep -q 'using origin/goat2 rules' <<<"$OUT" && grep -q 'no such folder' <<<"$OUT" &&
  ok "origin's copy fails: its exit code comes through" || { fail "failing re-exec: exit $RC"; sed 's/^/    /' <<<"$OUT"; }
[ -z "$(ls -A "$WORK/tmp")" ] && ok "no temporary copy is left behind (exit 0 or 1)" ||
  { fail "temporary copies left:"; ls -A "$WORK/tmp" | sed 's/^/    /'; }

git -C "$OPS" reset -q --hard origin/goat2
EXTRA="" run dev-machine-check.sh
[ "$RC" -eq 0 ] && ! grep -q 'using origin/goat2' <<<"$OUT" && ! grep -q 'STALE RULES' <<<"$OUT" &&
  ok "an up-to-date checkout runs its own copy without a notice" || { fail "up to date: exit $RC"; sed 's/^/    /' <<<"$OUT"; }

echo
if [ "$FAILS" -gt 0 ]; then echo "test-ops-fresh: $FAILS failure(s)"; exit 1; fi
echo "test-ops-fresh: all passed"

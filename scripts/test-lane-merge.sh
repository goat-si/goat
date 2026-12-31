#!/usr/bin/env bash
# Fixture test for scripts/lane-merge.sh (single branch and --batch train). Builds a scratch origin (bare repo) with
# lane branches and local cargo/pnpm fixtures. A branch that adds a marker line is the red squash for bisect.
# Never touches the real origin; it takes this machine's merge lock for a few seconds per merge, like a real merge.
#
# usage: scripts/test-lane-merge.sh [--compat <git ref>]
#   --compat <ref>: also run lane-merge.sh as of <ref> (e.g. the commit before a change) on an identical fixture and
#   require byte-identical output, exit code and origin refs for every single-branch case.
# Checks below read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015);
# multi-line output is indented with sed (SC2001).
# shellcheck disable=SC2015,SC2001
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
COMPAT_REF=""
[ "${1:-}" = --compat ] && COMPAT_REF=${2:?--compat needs a git ref}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
ln -s "$ROOT/node_modules" "$WORK/node_modules"
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
# Isolate from the caller's git config (signing, hooks, templates) and pin dates, so shas repeat across fixtures.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_DATE="2026-12-04T00:00:00Z" GIT_COMMITTER_DATE="2026-12-04T00:00:00Z"
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
unset GOAT2_MERGE_SKIP_GATES GOAT2_MERGE_TEST_GATE_HOOK FAKE_ON_INSTALL
# Real gate path with a fake cargo (no crates) and a fake pnpm whose "install" (the first gate step) runs
# $FAKE_ON_INSTALL: that is how a test makes Desk A land, withdraw or replace its candidate while Desk B gates.
FAKE2="$WORK/fakebin2"; mkdir -p "$FAKE2"
cat > "$FAKE2/cargo" <<'EOF'
#!/usr/bin/env bash
[ "$1" = metadata ] && printf '{"workspace_root":"%s","packages":[]}\n' "$PWD"
exit 0
EOF
cat > "$FAKE2/pnpm" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = install ] && [ -n "${FAKE_ON_INSTALL:-}" ]; then exec bash -c "$FAKE_ON_INSTALL" >/dev/null 2>&1; fi
exit 0
EOF
chmod +x "$FAKE2/cargo" "$FAKE2/pnpm"
export PATH="$FAKE2:$PATH"
unset GOAT2_MERGE_DRY GOAT2_MERGE_FULL GOAT2_MERGE_TEST_BASE GOAT2_MERGE_SKIP_TESTS
# Gate results recorded by --batch runs stay inside this test (the fixtures repeat shas: dates are pinned).
export GOAT2_MERGE_CACHE_DIR="$WORK/gate-cache"
export GOAT2_MERGE_SHARD_WEIGHTS="$WORK/shard-weights.json"

NEW_SCRIPT="$ROOT/scripts/lane-merge.sh"
OLD_SCRIPT=""
if [ -n "$COMPAT_REF" ]; then
  OLD_SCRIPT="$WORK/lane-merge.old.sh"
  git -C "$ROOT" show "$COMPAT_REF:scripts/lane-merge.sh" > "$OLD_SCRIPT"
fi

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }

# fixture <dir>: bare origin + seed with goat2 and lane branches; prints nothing.
#   goat2_a, goat2_b: add a.txt / b.txt        goat2_bad: adds a conflict-marker line (red gate)
#   goat2_c: adds c.txt                         goat2_x: edits base.txt (conflicts with goat2_y)
#   goat2_y: edits base.txt differently         goat2_late: approved commit, then one more commit on top
#   goat2_done: no change against goat2         goat2_other: (on origin only) lands on goat2 later, for the fast path
fixture() {
  local d=$1
  git init -q --bare -b goat2 "$d/origin.git"
  git clone -q "$d/origin.git" "$d/seed" 2>/dev/null
  (
    cd "$d/seed"
    git checkout -q -b goat2
    echo base > base.txt; mkdir -p apps/web crates/k/src scripts/lib
    cp "$ROOT/scripts/check-discipline.ts" "$ROOT/scripts/ratchets.json" scripts/
    cp "$ROOT/scripts/lib/"{ratchet-test-bloat,discipline-ast}.ts scripts/lib/
    cat > scripts/run-policy.sh <<'EOF'
set -eu
[ "$#" = 2 ] && [ "$1" = "$(git rev-parse "$1")" ] && [ "$2" = "$(git rev-parse HEAD)" ] || exit 2
[ -z "${DISCIPLINE_TRAIN:-}${DISCIPLINE_MANIFEST:-}${DISCIPLINE_SKIP_PR_BUDGET:-}" ] || exit 2
echo "fixture policy $1 $2"
node scripts/check-discipline.ts "$1" "$2"
pnpm check:ratchets
if [ -n "${REJECT_BASE:-}" ] && [ "$1" = "$REJECT_BASE" ]; then exit 1; fi
EOF
    printf '1
2
3
4
5
' > apps/web/shared.ts
    printf '1
2
3
4
5
' > crates/k/src/lib.rs; cp apps/web/shared.ts apps/web/more.ts; git add base.txt apps crates scripts; git commit -q -m base
    git push -q origin goat2
    lane() { git checkout -q -b "$1" goat2; shift; "$@"; git push -q origin HEAD; }
    lane goat2_a sh -c 'echo a > a.txt && git add a.txt && git commit -q -m a1 && echo a2 >> a.txt && git commit -qam a2'
    lane goat2_b sh -c 'echo b > b.txt && git add b.txt && git commit -q -m b'
    lane goat2_bad sh -c 'printf "%s %s\n" "<<<<<<<" broken > bad.txt && git add bad.txt && git commit -q -m bad'
    lane goat2_c sh -c 'echo c > c.txt && git add c.txt && git commit -q -m c'
    lane goat2_x sh -c 'echo x > base.txt && git commit -qam x'
    lane goat2_y sh -c 'echo y > base.txt && git commit -qam y'
    lane goat2_late sh -c 'echo ok > late.txt && git add late.txt && git commit -q -m approved && echo unreviewed > late2.txt && git add late2.txt && git commit -q -m unreviewed'
    lane goat2_done true
    lane goat2_tsm sh -c "sed -i.bak 's/^1\$/one/' apps/web/shared.ts && rm apps/web/shared.ts.bak && git commit -qam tsm"
    lane goat2_rsm sh -c "sed -i.bak 's/^1\$/one/' crates/k/src/lib.rs && rm crates/k/src/lib.rs.bak && git commit -qam rsm"
    # Not pushed: each lands on goat2 later, while a train gated on the older goat2 (overlap re-gate cases).
    git checkout -q -b goat2_tst goat2; sed -i.bak 's/^5$/five/' apps/web/shared.ts; rm apps/web/shared.ts.bak; git commit -qam tst
    git checkout -q -b goat2_rst goat2; sed -i.bak 's/^5$/five/' crates/k/src/lib.rs; rm crates/k/src/lib.rs.bak; git commit -qam rst
    git checkout -q -b goat2_other goat2
    echo other > other.txt; git add other.txt; git commit -q -m other
    # Manifest classes (Desk B 2026-12-05): a Rust manifest against a Node one is no shared risk; two Node ones are.
    git checkout -q goat2
    lane goat2_rman sh -c 'printf "[workspace]\n" > Cargo.toml && git add Cargo.toml && git commit -q -m rman'
    lane goat2_nlock sh -c 'echo "lockfileVersion: 9" > pnpm-lock.yaml && git add pnpm-lock.yaml && git commit -q -m nlock'
    lane goat2_tsm2 sh -c "sed -i.bak 's/^1\$/one/' apps/web/more.ts && rm apps/web/more.ts.bak && git commit -qam tsm2"
    git checkout -q -b goat2_nman goat2; echo '{}' > package.json; git add package.json; git commit -q -m nman
    git checkout -q -b goat2_nws goat2; echo 'packages: []' > pnpm-workspace.yaml; git add pnpm-workspace.yaml; git commit -q -m nws
    git checkout -q goat2
    lane goat2_cman sh -c 'printf "[package]\n" > crates/k/Cargo.toml && git add crates/k/Cargo.toml && git commit -q -m cman'
    git checkout -q -b goat2_npkg2 goat2; mkdir -p packages/foo; echo '{}' > packages/foo/package.json
    git add packages/foo/package.json; git commit -q -m npkg2
    # The reverse direction (a Node train, a Rust manifest move) and a Node manifest Rust tests read.
    git checkout -q goat2
    lane goat2_wpkg sh -c 'mkdir -p apps/web && echo "{}" > apps/web/package.json && git add apps/web/package.json && git commit -q -m wpkg'
    lane goat2_rtool sh -c 'printf "[toolchain]\n" > rust-toolchain.toml && git add rust-toolchain.toml && git commit -q -m rtool'
    git checkout -q -b goat2_rlock goat2; echo '# lock' > Cargo.lock; git add Cargo.lock; git commit -q -m rlock
    git checkout -q -b goat2_hpkg goat2; mkdir -p apps/forge-helper; echo '{}' > apps/forge-helper/package.json
    git add apps/forge-helper/package.json; git commit -q -m hpkg
    # Another web path next to a TS edit: no Rust input changes.
    git checkout -q -b goat2_v1d goat2; sed -i.bak 's/^5$/five/' apps/web/more.ts; rm apps/web/more.ts.bak
    echo web > apps/web/extra.ts; git add -A; git commit -q -m v1d
  )
  git clone -q "$d/origin.git" "$d/desk" 2>/dev/null
  git -C "$d/desk" checkout -q goat2
}
sha() { git -C "$1/origin.git" rev-parse "$2"; }
refs() { git -C "$1/origin.git" for-each-ref --format='%(refname) %(objectname)' refs/heads refs/locks; }

# run <dir> <script> <cwd> args...: sets OUT (stdout+stderr) and RC.
run() {
  local d=$1 script=$2 cwd=$3; shift 3
  set +e
  OUT=$(cd "$cwd" && bash "$script" "$@" 2>&1)
  RC=$?
  set -e
}
expect() {  # expect <name> <rc> <grep -E pattern on OUT>
  if [ "$RC" -ne "$2" ]; then fail "$1: exit $RC, want $2. Output:"; sed 's/^/    /' <<<"$OUT"; return; fi
  if ! grep -Eq -- "$3" <<<"$OUT"; then fail "$1: output lacks /$3/. Output:"; sed 's/^/    /' <<<"$OUT"; return; fi
  ok "$1"
}

# ---- single branch ----------------------------------------------------------------------------------------------
# single <script> <dir>: runs every single-branch case on a fresh fixture in <dir>; prints a transcript.
single() {
  local script=$1 d=$2
  mkdir -p "$d"; fixture "$d"
  # Lane worktree on its branch, as the rules require: merge, then the branch is replanted on goat2.
  git clone -q "$d/origin.git" "$d/lane_a" 2>/dev/null; git -C "$d/lane_a" checkout -q goat2_a
  run "$d" "$script" "$d/lane_a" goat2_a "lane a work"; echo "## merge goat2_a rc=$RC"; echo "$OUT"; refs "$d"
  git -C "$d/desk" fetch -q origin
  run "$d" "$script" "$d/desk" goat2_x "x"; echo "## merge goat2_x rc=$RC"; echo "$OUT"
  run "$d" "$script" "$d/desk" goat2_y "y"; echo "## conflict goat2_y rc=$RC"; echo "$OUT"
  run "$d" "$script" "$d/desk" goat2_done "done"; echo "## nothing goat2_done rc=$RC"; echo "$OUT"
  run "$d" "$script" "$d/desk" goat2_bad "bad"; echo "## gate goat2_bad rc=$RC"; echo "$OUT"
  run "$d" "$script" "$d/desk" goat2_b; echo "## usage rc=$RC"; echo "$OUT"
  refs "$d"
  git -C "$d/origin.git" log --format='%s%n%b' goat2
}

D=$WORK/single
single "$NEW_SCRIPT" "$D" > "$WORK/single.new.txt"
T=$WORK/single.new.txt
grep -q '^## merge goat2_a rc=0$' "$T" && grep -q '^MERGED goat2_a -> goat2 ' "$T" &&
  grep -q '^lane branch goat2_a now on goat2 ' "$T" && grep -q '^goat2_a: lane a work (squash of goat2_a@' "$T" &&
  ok "single: squash-merge, push and replant" || { fail "single: merge goat2_a"; cat "$T"; }
[ "$(git -C "$D/origin.git" rev-parse goat2_a)" = "$(git -C "$D/origin.git" rev-parse goat2~1)" ] &&
  ok "single: lane branch replanted on goat2 at its squash" || fail "single: goat2_a not replanted"
grep -A1 -q '^## conflict goat2_y rc=1$' "$T" && grep -q '^CONFLICT: goat2_y does not merge cleanly into goat2 ' "$T" &&
  ok "single: conflict stops with exit 1" || { fail "single: conflict"; cat "$T"; }
grep -q '^## nothing goat2_done rc=0$' "$T" && grep -q '^nothing to merge: goat2_done is already in goat2$' "$T" &&
  ok "single: nothing to merge" || { fail "single: nothing to merge"; cat "$T"; }
grep -q '^## gate goat2_bad rc=1$' "$T" && grep -q '^GATE FAILED on ' "$T" &&
  ok "single: red gate stops with exit 1" || { fail "single: red gate"; cat "$T"; }
grep -q '^## usage rc=2$' "$T" && grep -q '^usage: scripts/lane-merge.sh \[--full-tests\] goat2_<lane> "<what>"$' "$T" &&
  ok "single: usage" || { fail "single: usage"; cat "$T"; }

if [ -n "$OLD_SCRIPT" ]; then
  single "$OLD_SCRIPT" "$WORK/single_old" > "$WORK/single.old.txt"
  # The fixture folders differ (single vs single_old); the transcripts must not mention them.
  if diff -u "$WORK/single.old.txt" "$WORK/single.new.txt"; then
    ok "compat: single-branch transcript byte-identical to lane-merge.sh at $COMPAT_REF ($(wc -l < "$T") lines)"
  else
    fail "compat: single-branch transcript differs from lane-merge.sh at $COMPAT_REF"
  fi
fi

# ---- batch train ------------------------------------------------------------------------------------------------
D=$WORK/batch; mkdir -p "$D"; fixture "$D"
A=$(sha "$D" goat2_a); B=$(sha "$D" goat2_b); C=$(sha "$D" goat2_c); BAD=$(sha "$D" goat2_bad)
X=$(sha "$D" goat2_x); Y=$(sha "$D" goat2_y); APPROVED=$(sha "$D" goat2_late~1)
G0=$(sha "$D" goat2)

for flag in GOAT2_MERGE_SKIP_GATES GOAT2_MERGE_TEST_BASE GOAT2_MERGE_TEST_GATE_HOOK; do
  export "$flag=1"
  run "$D" "$NEW_SCRIPT" "$D/desk" goat2_bad "bad"
  unset "$flag"
  expect "fixture: $flag refused outside a dry run" 2 'GOAT2_MERGE_DRY=1'
done
GOAT2_MERGE_SKIP_GATES=1 GOAT2_MERGE_DRY=1 run "$D" "$NEW_SCRIPT" "$D/desk" --batch --precheck "goat2_a@$A" "a"
expect "fixture: skipped gates cannot certify precheck" 2 'GOAT2_MERGE_DRY=1'
GOAT2_MERGE_SKIP_GATES=1 GOAT2_MERGE_DRY=1 run "$D" "$NEW_SCRIPT" "$D/desk" goat2_a "a"
expect "fixture: dry marker-only run still works" 0 'gates skipped'
[ "$(sha "$D" goat2)" = "$G0" ] && ok "fixture: no skipped gate landed" || fail "fixture: goat2 moved"
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@$A" "a" "goat2_bad@$BAD" "bad" "goat2_b@$B" "b" "goat2_c@$C" "c"
expect "batch: red train exits 1" 1 "^GATE FAILED on "
expect "batch: bisect names the red squash" 1 "^BROKEN BY squash 2 of 4: goat2_bad@$BAD "
[ "$(sha "$D" goat2)" = "$G0" ] && ok "batch: red train leaves goat2 untouched" || fail "batch: goat2 moved on a red train"
[ "$(git -C "$D/desk" symbolic-ref -q --short HEAD)" = goat2 ] && [ -z "$(git -C "$D/desk" status --porcelain)" ] &&
  ok "batch: desk worktree back on its branch and clean" || fail "batch: desk worktree left dirty or detached"

run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@$A" "a" "goat2_b@$B" "b" "goat2_c@$C" "c" "goat2_bad@$BAD" "bad"
expect "batch: red squash last is found" 1 "^BROKEN BY squash 4 of 4: goat2_bad@$BAD "
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_bad@$BAD" "bad" "goat2_a@$A" "a"
expect "batch: red squash first is found" 1 "^BROKEN BY squash 1 of 2: goat2_bad@$BAD "
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_bad@$BAD" "bad"
expect "batch: train of one red squash" 1 "^BROKEN BY squash 1 of 1: goat2_bad@$BAD"

run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_x@$X" "x" "goat2_y@$Y" "y"
expect "batch: squash that does not apply stops the train" 1 "^CONFLICT: squash 2 of 2 \(goat2_y@$Y\) does not apply on goat2 $G0 plus squashes 1..1\."
[ "$(sha "$D" goat2)" = "$G0" ] && ok "batch: conflict leaves goat2 untouched" || fail "batch: goat2 moved on a conflict"

run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@$A" "a"  "goat2_b@$B"
expect "batch: odd argument count is a usage error" 2 "^usage: scripts/lane-merge.sh \[--full-tests\] --batch "
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a" "a"
expect "batch: entry without @sha is refused" 2 "^bad train entry 'goat2_a'"
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@$B" "a"
expect "batch: sha not on its branch is refused" 1 "is not a commit on origin/goat2_a"

# Green train: a, then late (pinned to its approved commit), b, and done (adds nothing).
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@${A:0:9}" "lane a" "goat2_late@$APPROVED" "late" "goat2_done@$(sha "$D" goat2_done)" "done" "goat2_b@$B" "lane b"
expect "batch: green train merges" 0 "^MERGED train of 3 squashes \(goat2_a@${A:0:9} goat2_late@$APPROVED goat2_b@$B\) -> goat2 "
expect "batch: moved branch squashes the approved sha" 0 "^note: origin/goat2_late moved past the approved ${APPROVED:0:11}"
expect "batch: empty squash is skipped" 0 "^skip: goat2_done@"
expect "batch: lane branches are left for their lanes" 0 "^lane branches not replanted"
SUBJECTS=$(git -C "$D/origin.git" log --format=%s "$G0..goat2")
WANT="goat2_b: lane b (squash of goat2_b@${B:0:11})
goat2_late: late (squash of goat2_late@${APPROVED:0:11})
goat2_a: lane a (squash of goat2_a@${A:0:11})"
[ "$SUBJECTS" = "$WANT" ] && ok "batch: one squash commit per branch, in train order, on top of goat2" ||
  { fail "batch: commits on goat2:"; sed 's/^/    /' <<<"$SUBJECTS"; }
git -C "$D/origin.git" cat-file -e goat2:late.txt && ! git -C "$D/origin.git" cat-file -e goat2:late2.txt 2>/dev/null &&
  ok "batch: commits after the approved sha stay out" || fail "batch: unreviewed commit landed"
[ "$(git -C "$D/origin.git" rev-parse goat2_a)" = "$A" ] && ok "batch: lane branch refs untouched" || fail "batch: goat2_a was rewritten"
[ -z "$(git -C "$D/origin.git" for-each-ref refs/locks)" ] && ok "batch: merge lock released" || fail "batch: lock ref left behind"

# Move the scratch origin once, during the first gate, as a concurrent landing would.
move_during_gate() {
  local old=$1 new; shift
  new=$(sha "$D" goat2)
  git -C "$D/origin.git" update-ref refs/heads/goat2 "$old" "$new"
  FAKE_ON_INSTALL="if git -C '$D/origin.git' rev-parse goat2 | grep -qx $old; then git -C '$D/origin.git' update-ref refs/heads/goat2 $new $old; fi" run "$@"
}
G1=$(sha "$D" goat2)
git -C "$D/seed" push -q origin "goat2_other:goat2" 2>/dev/null || {
  git -C "$D/seed" fetch -q origin goat2 && git -C "$D/seed" rebase -q origin/goat2 goat2_other && git -C "$D/seed" push -q origin goat2_other:goat2; }
G2=$(sha "$D" goat2)
git -C "$D/desk" fetch -q origin
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_c@$C" "c" "goat2_x@$X" "x"
expect "batch: fast path (control run on the current goat2)" 0 "^MERGED train of 2 squashes "
G3=$(sha "$D" goat2)
git -C "$D/origin.git" update-ref refs/heads/goat2 "$G2" "$G3"   # undo the control run, keep the fixture
REJECT_BASE=$G2 move_during_gate "$G1" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_c@$C" "c" "goat2_x@$X" "x"
expect "batch: a red policy after recombination stops the push" 1 "^cheap check red: policy on $G2\.\.[0-9a-f]{40}$"
[ "$(sha "$D" goat2)" = "$G2" ] && ok "batch: failed recombination leaves origin alone" || fail "batch: pushed a red recombination"
DISCIPLINE_TRAIN=1 DISCIPLINE_MANIFEST=unverified DISCIPLINE_SKIP_PR_BUDGET=1 move_during_gate "$G1" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_c@$C" "c" "goat2_x@$X" "x"
expect "batch: cached cheap checks still measure the original candidate" 0 "^fixture policy $G1 [0-9a-f]{40}$"
expect "batch: the fast path measures the new base and exact pushed tip" 0 "^fixture policy $G2 $(sha "$D" goat2)$"
expect "batch: origin moved without overlap -> cherry-pick the whole train" 0 "fast path: origin moved without overlap"
[ "$(git -C "$D/origin.git" rev-list --count "$G2..goat2")" = 2 ] && [ "$(sha "$D" goat2~2)" = "$G2" ] &&
  git -C "$D/origin.git" cat-file -e goat2:other.txt &&
  ok "batch: fast path keeps both squashes on top of the new goat2" || fail "batch: fast path result"

# Overlap re-gate. land_on_goat2 <branch>: a lane lands <branch> (rebased onto the current goat2) after the train's round 1.
land_on_goat2() {
  git -C "$D/seed" fetch -q origin goat2 && git -C "$D/seed" rebase -q origin/goat2 "$1" && git -C "$D/seed" push -q origin "$1:goat2"
  git -C "$D/desk" fetch -q origin
}
# TS-only: the train and the newer goat2 both edit apps/web/shared.ts (other lines). goat2 moved only in TS paths since
# the round-1 gate, so round 2 re-gates without cargo and the train lands on the new goat2.
TSM=$(sha "$D" goat2_tsm); G4=$(sha "$D" goat2); land_on_goat2 goat2_tst; G5=$(sha "$D" goat2)
move_during_gate "$G4" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_tsm@$TSM" "tsm"
expect "overlap: TS-only goat2 move re-gates without cargo" 0 "re-gating on the new goat2 without cargo \(goat2 moved only in TS/docs paths since cargo passed on ${G4:0:11}\)"
expect "overlap: TS-only re-gate lands the train" 0 "^MERGED train of 1 squashes \(goat2_tsm@$TSM\)"
[ "$(sha "$D" goat2~1)" = "$G5" ] && [ "$(git -C "$D/origin.git" show goat2:apps/web/shared.ts | tr '\n' ' ')" = "one 2 3 4 five " ] &&
  ok "overlap: TS-only train sits on the new goat2 with both edits" || fail "overlap: TS-only result"
# Rust: the same with crates/k/src/lib.rs re-gates in full (cargo runs again).
RSM=$(sha "$D" goat2_rsm); G6=$(sha "$D" goat2); land_on_goat2 goat2_rst
move_during_gate "$G6" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_rsm@$RSM" "rsm"
expect "overlap: Rust goat2 move re-gates in full" 0 "with overlap \(paths: crates/k/src/lib.rs \): re-gating on the new goat2$"
expect "overlap: Rust re-gate lands the train" 0 "^MERGED train of 1 squashes \(goat2_rsm@$RSM\)"
grep -q "without cargo" <<<"$OUT" && fail "overlap: Rust move skipped cargo" || ok "overlap: Rust move never skips cargo"
# A Rust-manifest train while goat2 moved only in a Node manifest: different classes, so the fast path applies.
RMAN=$(sha "$D" goat2_rman); G7=$(sha "$D" goat2); land_on_goat2 goat2_nman
move_during_gate "$G7" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_rman@$RMAN" "rman"
expect "manifests: Cargo.toml train vs package.json move takes the fast path" 0 "fast path: origin moved without overlap"
# A crate's Cargo.toml in the train while goat2 moved pnpm-workspace.yaml (Rust tests install through it): re-gate.
CMAN=$(sha "$D" goat2_cman); G8=$(sha "$D" goat2); land_on_goat2 goat2_nws
move_during_gate "$G8" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_cman@$CMAN" "cman"
expect "manifests: crate Cargo.toml train vs pnpm-workspace.yaml move re-gates" 0 "both touch a Rust manifest or a Node manifest Rust tests read.*: re-gating on the new goat2"
# Two Node manifests (pnpm-lock.yaml in the train, packages/foo/package.json on goat2) still re-gate.
NLOCK=$(sha "$D" goat2_nlock); G8b=$(sha "$D" goat2); land_on_goat2 goat2_npkg2
move_during_gate "$G8b" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_nlock@$NLOCK" "nlock"
expect "manifests: two Node manifests re-gate" 0 "both touch a Node manifest.*: re-gating on the new goat2"
# A Node train (apps/web/package.json) while goat2 moved only in Cargo.lock: the fast path, too.
WPKG=$(sha "$D" goat2_wpkg); G10=$(sha "$D" goat2); land_on_goat2 goat2_rlock
move_during_gate "$G10" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_wpkg@$WPKG" "wpkg"
expect "manifests: package.json train vs Cargo.lock move takes the fast path" 0 "fast path: origin moved without overlap"
# A Rust-manifest train while goat2 moved a helper's package.json (Rust tests install from it): re-gate.
RTOOL=$(sha "$D" goat2_rtool); G11=$(sha "$D" goat2); land_on_goat2 goat2_hpkg
move_during_gate "$G11" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_rtool@$RTOOL" "rtool"
expect "manifests: rust-toolchain.toml train vs forge-helper package.json move re-gates" 0 "both touch a Rust manifest or a Node manifest Rust tests read.*: re-gating on the new goat2"
# goat2 moved in a TS file the train also edits plus apps/web/extra.ts: the re-gate skips cargo.
TSM2=$(sha "$D" goat2_tsm2); G9=$(sha "$D" goat2); land_on_goat2 goat2_v1d
move_during_gate "$G9" "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_tsm2@$TSM2" "tsm2"
expect "overlap: TS + apps/web/extra.ts move re-gates without cargo" 0 "re-gating on the new goat2 without cargo"
expect "overlap: TS + extra web file re-gate lands the train" 0 "^MERGED train of 1 squashes \(goat2_tsm2@$TSM2\)"

# ---- gate budget (P1 backlog: host-test OOM kills on 48/64 GB Macs) ---------------------------------------------
# The real gate runs against a fake cargo and pnpm that record what they were given. A Rust squash (crates/k) must reach
# cargo clippy and cargo test with the gate's budget: RUST_TEST_THREADS=4 and CARGO_BUILD_JOBS from RAM and cores, even
# when the caller's shell sets bigger values; GOAT2_MERGE_JOBS / GOAT2_MERGE_TEST_THREADS override it.
D=$WORK/budget; mkdir -p "$D"; fixture "$D"
FAKE="$D/fakebin"; mkdir -p "$FAKE"
cat > "$FAKE/cargo" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = metadata ]; then
  printf '{"workspace_root":"%s","packages":[{"name":"k","manifest_path":"%s/crates/k/Cargo.toml"}]}\n' "$PWD" "$PWD"; exit 0
fi
echo "$* | CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS-unset} RUST_TEST_THREADS=${RUST_TEST_THREADS-unset}" >> "$CARGO_LOG"
EOF
printf '#!/bin/sh\nexit 0\n' > "$FAKE/pnpm"
chmod +x "$FAKE/cargo" "$FAKE/pnpm"
CORES=$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu)
export CARGO_LOG="$D/cargo.log"
: > "$CARGO_LOG"
PATH="$FAKE:$PATH" GOAT2_MERGE_DRY=1 RUST_TEST_THREADS=64 CARGO_BUILD_JOBS=99 \
  run "$D" "$NEW_SCRIPT" "$D/desk" goat2_rsm "rsm"
expect "budget: a Rust squash gates with fake cargo and merges (dry run)" 0 "^MERGED goat2_rsm -> goat2 .*\[DRY RUN\]"
WANT_THREADS=4; [ "$CORES" -lt 4 ] && WANT_THREADS=$CORES
expect "budget: the gate prints its budget" 0 "^gate budget: CARGO_BUILD_JOBS=[0-9]+ RUST_TEST_THREADS=$WANT_THREADS "
for sub in clippy test; do
  line=$(grep "^$sub .*-p k" "$CARGO_LOG" | head -1 || true)
  jobs=$(sed -n 's/.*CARGO_BUILD_JOBS=\([0-9]*\) .*/\1/p' <<<"$line")
  if grep -q "RUST_TEST_THREADS=$WANT_THREADS\$" <<<"$line" && [ -n "$jobs" ] && [ "$jobs" -ge 1 ] && [ "$jobs" -le "$CORES" ]; then
    ok "budget: cargo $sub -p k ran with RUST_TEST_THREADS=$WANT_THREADS and CARGO_BUILD_JOBS=$jobs (<= $CORES cores), not the caller's 64/99"
  else
    fail "budget: cargo $sub -p k ran without the budget: '${line:-not run}'"
  fi
done
: > "$CARGO_LOG"
PATH="$FAKE:$PATH" GOAT2_MERGE_DRY=1 GOAT2_MERGE_JOBS=1 GOAT2_MERGE_TEST_THREADS=2 \
  run "$D" "$NEW_SCRIPT" "$D/desk" goat2_rsm "rsm"
expect "budget: overrides still merge (dry run)" 0 "^MERGED goat2_rsm -> goat2 "
grep -q '^test .*-p k.*| CARGO_BUILD_JOBS=1 RUST_TEST_THREADS=2$' "$CARGO_LOG" &&
  ok "budget: GOAT2_MERGE_JOBS / GOAT2_MERGE_TEST_THREADS override the budget" ||
  { fail "budget: overrides not applied:"; sed 's/^/    /' "$CARGO_LOG"; }
PATH="$FAKE:$PATH" GOAT2_MERGE_DRY=1 GOAT2_MERGE_GB_PER_JOB=0 \
  run "$D" "$NEW_SCRIPT" "$D/desk" goat2_rsm "rsm"
expect "budget: a bad GOAT2_MERGE_GB_PER_JOB stops the gate with a message" 1 "^gate budget: GOAT2_MERGE_GB_PER_JOB"
unset CARGO_LOG

# ---- cheap combined stage and train precheck (owner 2026-12-05) -------------------------------------------------
# A fake cargo and pnpm log every call. goat2 gets a goat2-contracts crate that crate k depends on. goat2_ca adds a
# contracts method (m.txt) and goat2_cb a k fixture (f.txt): each is green alone, but cargo test -p goat2-contracts
# goes red when both are in the tree (train 29's fixture inventory missing identity_read). The combination must be
# caught by the cheap stage before clippy and the long cargo test, the bisect must run the cheap stage only, and the
# precheck must name goat2_cb, drop it and pass the rest without taking the lock or pushing.
D=$WORK/cheap; mkdir -p "$D"; fixture "$D"
(
  cd "$D/seed"
  git checkout -q goat2; mkdir -p crates/goat2-contracts; echo '[package]' > crates/goat2-contracts/Cargo.toml
  git add crates; git commit -q -m contracts; git push -q origin goat2
  lane() { git checkout -q -b "$1" goat2; shift; "$@"; git push -q origin HEAD; }
  lane goat2_ca sh -c 'echo m > crates/goat2-contracts/m.txt && git add crates && git commit -q -m ca'
  lane goat2_cb sh -c 'echo f > crates/k/f.txt && git add crates && git commit -q -m cb'
  lane goat2_cc sh -c 'echo cc > cc.txt && git add cc.txt && git commit -q -m cc'
  # Not a lane: a later goat2 (pushed as a branch), for "goat2 moves between precheck iterations".
  git checkout -q -b goat2_moved goat2; echo moved > moved.txt; git add moved.txt; git commit -q -m moved; git push -q origin HEAD
)
git -C "$D/desk" fetch -q origin
FAKE="$D/fakebin"; mkdir -p "$FAKE"
cat > "$FAKE/cargo" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = metadata ]; then
  printf '{"workspace_root":"%s","packages":[{"name":"goat2-contracts","manifest_path":"%s/crates/goat2-contracts/Cargo.toml","dependencies":[]},{"name":"k","manifest_path":"%s/crates/k/Cargo.toml","dependencies":[{"name":"goat2-contracts","kind":null}]}]}\n' "$PWD" "$PWD" "$PWD"; exit 0
fi
echo "cargo $*" >> "$CARGO_LOG"
if [ "$1 $2 $3" = "test -p goat2-contracts" ] && [ -f crates/goat2-contracts/m.txt ] && [ -f crates/k/f.txt ]; then
  # FAKE_MOVE_ONCE: on the first red, another desk lands (goat2 moves to FAKE_MOVED).
  if [ -n "${FAKE_MOVE_ONCE:-}" ] && [ -f "$FAKE_MOVE_ONCE" ]; then rm -f "$FAKE_MOVE_ONCE"; git -C "$FAKE_ORIGIN" update-ref refs/heads/goat2 "$FAKE_MOVED"; fi
  echo "fixture inventory: m has no fixture"; exit 101
fi
exit 0
EOF
printf '#!/bin/sh\necho "pnpm $*" >> "$CARGO_LOG"\nexit 0\n' > "$FAKE/pnpm"
chmod +x "$FAKE/cargo" "$FAKE/pnpm"
export CARGO_LOG="$D/cargo.log"
CA=$(sha "$D" goat2_ca); CB=$(sha "$D" goat2_cb); CC=$(sha "$D" goat2_cc); RSM=$(sha "$D" goat2_rsm); G0=$(sha "$D" goat2)
# This section checks the stage order with the plain serial cargo test (the fake cargo has no test binaries).
export GOAT2_MERGE_SERIAL_TESTS=1
# Green order: compile, then the cheap stage (contracts tests, typecheck, ratchets), then clippy and the long tests.
: > "$CARGO_LOG"
PATH="$FAKE:$PATH" GOAT2_MERGE_DRY=1 run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_ca@$CA" "ca" "goat2_rsm@$RSM" "rsm"
expect "cheap: green train with fake cargo merges (dry run)" 0 "^MERGED train of 2 squashes .*\[DRY RUN\]"
ORDER=$(grep -E '^(cargo (fmt|check|clippy|test)|pnpm (-r typecheck|check:ratchets))' "$CARGO_LOG" | sed 's/ --.*//; s/ -p goat2-contracts -p k/ -p both/' | tr '\n' ',')
[ "$ORDER" = "cargo fmt,cargo check,cargo test -p goat2-contracts,pnpm -r typecheck,pnpm check:ratchets,cargo clippy -p both,cargo test -p both," ] &&
  ok "cheap: compile, then contracts tests + typecheck + ratchets, then clippy and the long tests" ||
  { fail "cheap: gate order is '$ORDER'"; sed 's/^/    /' "$CARGO_LOG"; }
# Red combination in a real train: found by the cheap stage, bisected with the cheap stage only.
: > "$CARGO_LOG"
PATH="$FAKE:$PATH" run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_ca@$CA" "ca" "goat2_cc@$CC" "cc" "goat2_cb@$CB" "cb"
expect "cheap: combined contracts failure stops the train" 1 "^cheap check red: cargo test -p goat2-contracts$"
expect "cheap: exit 4 makes the bisect run the cheap stage only" 1 "^cheap combined checks failed: the bisect runs the compile and the cheap checks only$"
expect "cheap: the bisect names the later squash of the pair" 1 "^BROKEN BY squash 3 of 3: goat2_cb@$CB "
grep -Eq '^cargo (clippy|test -p k|test -p goat2-contracts -p k)' "$CARGO_LOG" &&
  { fail "cheap: clippy or the long tests ran on a cheap-stage red:"; sed 's/^/    /' "$CARGO_LOG"; } ||
  ok "cheap: clippy and the long tests never ran (train or bisect)"
[ "$(sha "$D" goat2)" = "$G0" ] && ok "cheap: red train leaves goat2 untouched" || fail "cheap: goat2 moved"
# Precheck: names the offender, drops it, checks the rest; no lock, no push, no long stage.
: > "$CARGO_LOG"
PATH="$FAKE:$PATH" GOAT2_PRECHECK_LANE_MERGE="$NEW_SCRIPT" \
  run "$D" "$ROOT/scripts/train-precheck.sh" "$D/desk" "goat2_ca@$CA" "goat2_cb@$CB" "goat2_cc@$CC"
expect "precheck: offender found, exit 4" 4 "^  drop: goat2_cb@$CB: breaks the combination with the squashes before it$"
expect "precheck: the rest of the train is green" 4 "^  train: goat2_ca@$CA goat2_cc@$CC \(green\)$"
expect "precheck: summary names the goat2 it checked" 4 "^PRECHECK SUMMARY on goat2 $G0 "
grep -Eq '^cargo (clippy|test -p k)' "$CARGO_LOG" && fail "precheck: ran clippy or the long tests" || ok "precheck: compile and cheap stage only"
[ "$(sha "$D" goat2)" = "$G0" ] && [ -z "$(git -C "$D/origin.git" for-each-ref refs/locks)" ] &&
  ok "precheck: goat2 untouched, no lock ref" || fail "precheck: pushed or left a lock"
[ ! -e /tmp/goat2-merge.lock/owner ] || [ "$(cut -d' ' -f1 /tmp/goat2-merge.lock/owner)" != "batch(goat2_ca" ] &&
  ok "precheck: no machine lock left behind" || fail "precheck: machine lock left behind"
[ "$(git -C "$D/desk" symbolic-ref -q --short HEAD)" = goat2 ] && [ -z "$(git -C "$D/desk" status --porcelain)" ] &&
  ok "precheck: worktree back on its branch and clean" || fail "precheck: worktree left dirty or detached"
# Precheck: a conflicting squash is dropped too, and a green train exits 0.
X=$(sha "$D" goat2_x); Y=$(sha "$D" goat2_y)
PATH="$FAKE:$PATH" GOAT2_PRECHECK_LANE_MERGE="$NEW_SCRIPT" \
  run "$D" "$ROOT/scripts/train-precheck.sh" "$D/desk" "goat2_x@$X" "goat2_y@$Y" "goat2_cc@$CC"
expect "precheck: conflicting squash is dropped" 4 "^  drop: goat2_y@$Y: does not apply on goat2 plus the squashes before it$"
expect "precheck: train without the conflict" 4 "^  train: goat2_x@$X goat2_cc@$CC \(green\)$"
expect "precheck: a conflict outcome still names the goat2 it built on" 4 "^precheck base: goat2 $G0$"
PATH="$FAKE:$PATH" GOAT2_PRECHECK_LANE_MERGE="$NEW_SCRIPT" \
  run "$D" "$ROOT/scripts/train-precheck.sh" "$D/desk" "goat2_ca@$CA" "goat2_cc@$CC"
expect "precheck: green train exits 0" 0 "^  train: goat2_ca@$CA goat2_cc@$CC \(green\)$"
run "$D" "$ROOT/scripts/train-precheck.sh" "$D/desk" "goat2_ca"
expect "precheck: entry without @sha is refused" 2 "^bad train entry 'goat2_ca'"
run "$D" "$NEW_SCRIPT" "$D/desk" --precheck goat2_ca "ca"
expect "precheck: --precheck without --batch is a usage error" 2 "^usage: --precheck goes with --batch"
# goat2 moves while the precheck runs: drops found on the old goat2 are not trusted; it starts over on the new one.
MOVED=$(sha "$D" goat2_moved); touch "$D/move_once"
PATH="$FAKE:$PATH" GOAT2_PRECHECK_LANE_MERGE="$NEW_SCRIPT" \
  FAKE_MOVE_ONCE="$D/move_once" FAKE_ORIGIN="$D/origin.git" FAKE_MOVED="$MOVED" \
  run "$D" "$ROOT/scripts/train-precheck.sh" "$D/desk" "goat2_ca@$CA" "goat2_cb@$CB" "goat2_cc@$CC"
expect "precheck: goat2 moved between iterations -> start over" 4 "^== goat2 moved from ${G0:0:11} to ${MOVED:0:11} between iterations: starting over with the whole train$"
expect "precheck: the summary is for the new goat2 only" 4 "^PRECHECK SUMMARY on goat2 $MOVED "
[ "$(grep -c '^  drop: ' <<<"$OUT")" = 1 ] && grep -q "^  train: goat2_ca@$CA goat2_cc@$CC (green)$" <<<"$OUT" &&
  ok "precheck: one drop and the green rest, all on the new goat2" || { fail "precheck: summary after the move"; sed 's/^/    /' <<<"$OUT"; }
unset CARGO_LOG

# ---- speculative pre-gate: Desk A publishes its candidate, Desk B gates on it (owner 2026-12-05) -----------------
unset GOAT2_MERGE_SERIAL_TESTS
# cand_case <name>: fresh fixture in $D; Desk A's in-flight candidate CT = goat2_a's tip (two commits on goat2),
# published as refs/goat2-candidates/deskA; G0 = goat2.
cand_case() {
  D=$WORK/cand_$1; mkdir -p "$D"; fixture "$D"
  git -C "$D/seed" push -q origin goat2_other   # a goat2 Desk A did not gate (the "moved elsewhere" case)
  G0=$(sha "$D" goat2); CT=$(sha "$D" goat2_a); B=$(sha "$D" goat2_b); C=$(sha "$D" goat2_c); OTHER=$(sha "$D" goat2_other)
  git -C "$D/origin.git" update-ref refs/goat2-candidates/deskA "$CT"
}
deskb() { run "$D" "$NEW_SCRIPT" "$D/desk" --batch --on-candidate "$@"; }
land_cand() { echo "git -C '$D/origin.git' update-ref refs/heads/goat2 $CT && git -C '$D/origin.git' update-ref -d refs/goat2-candidates/deskA"; }

cand_case land
FAKE_ON_INSTALL=$(land_cand) deskb deskA "goat2_b@$B" "b"
expect "candidate: goat2 became the candidate -> Desk B lands without re-gating" 0 "^MERGED train of 1 squashes \(goat2_b@$B\) -> goat2 .*gated on candidate ${CT:0:11}, which goat2 became: fast-forward, not re-gated"
expect "candidate: gated on top of the candidate" 0 "^round 1: gating 1 squashes \(tip [0-9a-f]+\) on candidate $CT "
[ "$(sha "$D" goat2~1)" = "$CT" ] && git -C "$D/origin.git" cat-file -e goat2:b.txt && git -C "$D/origin.git" cat-file -e goat2:a.txt &&
  ok "candidate: Desk B's squash sits on the candidate" || fail "candidate: landed tree"
grep -Eq "re-gating on the new goat2|^round 2" <<<"$OUT" && fail "candidate: re-gated" || ok "candidate: no re-gate round"
[ -z "$(git -C "$D/origin.git" for-each-ref refs/locks)" ] && ok "candidate: lock released" || fail "candidate: lock left"

cand_case moved
FAKE_ON_INSTALL="git -C '$D/origin.git' update-ref refs/heads/goat2 $OTHER && git -C '$D/origin.git' update-ref -d refs/goat2-candidates/deskA" \
  deskb deskA "goat2_b@$B" "b"
expect "candidate: goat2 moved elsewhere -> DISCARDED, exit 5" 5 "^DISCARDED: goat2 moved to ${OTHER:0:11}, which is not the candidate"
[ "$(sha "$D" goat2)" = "$OTHER" ] && [ -z "$(git -C "$D/origin.git" for-each-ref refs/locks)" ] &&
  ok "candidate: discard pushes nothing and leaves no lock" || fail "candidate: discard pushed or left a lock"
[ "$(git -C "$D/desk" symbolic-ref -q --short HEAD)" = goat2 ] && [ -z "$(git -C "$D/desk" status --porcelain)" ] &&
  ok "candidate: worktree back on its branch after a discard" || fail "candidate: worktree left dirty or detached"

cand_case withdrawn
FAKE_ON_INSTALL="git -C '$D/origin.git' update-ref -d refs/goat2-candidates/deskA" deskb deskA "goat2_b@$B" "b"
expect "candidate: withdrawn while goat2 stayed -> DISCARDED" 5 "^DISCARDED: refs/goat2-candidates/deskA was withdrawn and goat2 is still ${G0:0:11}"
[ "$(sha "$D" goat2)" = "$G0" ] && ok "candidate: goat2 untouched after a withdrawn candidate" || fail "candidate: goat2 moved"

cand_case replaced
FAKE_ON_INSTALL="git -C '$D/origin.git' update-ref refs/goat2-candidates/deskA $C" deskb deskA "goat2_b@$B" "b"
expect "candidate: replaced by a new round -> DISCARDED" 5 "^DISCARDED: refs/goat2-candidates/deskA now names ${C:0:11}: Desk A replaced the candidate"

cand_case wait
FAKE_ON_INSTALL="( sleep 2; $(land_cand) ) &" GOAT2_MERGE_CANDIDATE_POLL=1 GOAT2_MERGE_CANDIDATE_WAIT=60 deskb deskA "goat2_b@$B" "b"
expect "candidate: waits while Desk A is in flight" 0 "^gate green on the candidate; waiting for Desk A to land ${CT:0:11}"
expect "candidate: lands after Desk A lands" 0 "^MERGED train of 1 squashes \(goat2_b@$B\)"

cand_case timeout
GOAT2_MERGE_CANDIDATE_WAIT=0 deskb deskA "goat2_b@$B" "b"
expect "candidate: wait runs out -> DISCARDED" 5 "^DISCARDED: waited 0s and goat2 is still ${G0:0:11}, behind the candidate"

cand_case sha
FAKE_ON_INSTALL="git -C '$D/origin.git' update-ref refs/heads/goat2 $CT" deskb "$CT" "goat2_b@$B" "b"
expect "candidate: a raw sha works when goat2 becomes it" 0 "^MERGED train of 1 squashes .*gated on candidate"

cand_case missing
git -C "$D/origin.git" update-ref -d refs/goat2-candidates/deskA
deskb deskA "goat2_b@$B" "b"
expect "candidate: no published ref -> exit 5 before any gate" 5 "^DISCARDED: origin has no refs/goat2-candidates/deskA: no round in flight"
grep -q '^round 1' <<<"$OUT" && fail "candidate: gated without a candidate" || ok "candidate: nothing gated without a candidate"
run "$D" "$NEW_SCRIPT" "$D/desk" --on-candidate deskA goat2_b "b"
expect "candidate: --on-candidate without --batch is a usage error" 2 "^usage: --on-candidate and --publish-candidate go with --batch"
run "$D" "$NEW_SCRIPT" "$D/desk" --batch --precheck --publish-candidate deskA "goat2_b@$B" "b"
expect "candidate: --precheck never publishes" 2 "^usage: --precheck never publishes a candidate"

# Desk A: the candidate is published while the round gates and withdrawn when the round ends (pushed or red).
cand_case publish
git -C "$D/origin.git" update-ref -d refs/goat2-candidates/deskA
FAKE_ON_INSTALL="git -C '$D/origin.git' rev-parse refs/goat2-candidates/deskA > '$D/seen'" \
  run "$D" "$NEW_SCRIPT" "$D/desk" --batch --publish-candidate deskA "goat2_c@$C" "c"
expect "publish: green train merges" 0 "^MERGED train of 1 squashes \(goat2_c@$C\)"
expect "publish: the round's tip is published" 0 "^candidate published: refs/goat2-candidates/deskA = "
[ "$(cat "$D/seen" 2>/dev/null)" = "$(sha "$D" goat2)" ] && ok "publish: the ref named the gated tip during the gate (= the pushed goat2)" ||
  fail "publish: ref during the gate was '$(cat "$D/seen" 2>/dev/null)', goat2 is $(sha "$D" goat2)"
[ -z "$(git -C "$D/origin.git" for-each-ref refs/goat2-candidates)" ] && ok "publish: withdrawn after the push" || fail "publish: candidate ref left behind"
BAD=$(sha "$D" goat2_bad)
run "$D" "$NEW_SCRIPT" "$D/desk" --batch --publish-candidate deskA "goat2_a@$CT" "a" "goat2_bad@$BAD" "bad"
expect "publish: red train withdraws before the bisect" 1 "^candidate withdrawn: refs/goat2-candidates/deskA"
[ -z "$(git -C "$D/origin.git" for-each-ref refs/goat2-candidates)" ] && ok "publish: no candidate ref after a red train" || fail "publish: candidate ref left after red"
# The withdrawal is refused once (origin hook): the ref is kept in mind and withdrawn again when the script exits.
cat > "$D/origin.git/hooks/pre-receive" <<EOF
#!/bin/sh
while read -r old new ref; do
  case "\$ref" in refs/goat2-candidates/*)
    if [ "\$new" = 0000000000000000000000000000000000000000 ] && [ -f '$D/refuse_once' ]; then rm -f '$D/refuse_once'; echo refused; exit 1; fi ;;
  esac
done
exit 0
EOF
chmod +x "$D/origin.git/hooks/pre-receive"; touch "$D/refuse_once"
run "$D" "$NEW_SCRIPT" "$D/desk" --batch --publish-candidate deskA "goat2_b@$B" "b"
expect "publish: a refused withdrawal is retried at exit" 0 "^note: could not withdraw refs/goat2-candidates/deskA now; retrying when the script exits$"
expect "publish: the exit retry withdraws it" 0 "^candidate withdrawn: refs/goat2-candidates/deskA$"
[ -z "$(git -C "$D/origin.git" for-each-ref refs/goat2-candidates)" ] && ok "publish: no candidate ref after the retry" || fail "publish: candidate ref left after a refused withdrawal"

# ---- a failing web flat check blocks and identifies the offending squash ----------------------------------------
D=$WORK/webflat; mkdir -p "$D"; fixture "$D"
(
  cd "$D/seed"
  git checkout -q goat2; mkdir -p apps/web/scripts
  printf 'console.log("fixture graph check failed"); process.exit(1);\n' > apps/web/scripts/check-web-flat.mjs
  git add apps/web/scripts; git commit -q -m graph-check; git push -q origin goat2
  git checkout -q -b goat2_v1 goat2; mkdir -p apps/web/src; echo x > apps/web/src/x.ts; git add apps; git commit -q -m v1; git push -q origin HEAD
)
git -C "$D/desk" fetch -q origin
C=$(sha "$D" goat2_c); V1=$(sha "$D" goat2_v1); G0=$(sha "$D" goat2)
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_c@$C" "c" "goat2_v1@$V1" "v1"
expect "graph: checker ran" 1 "^fixture graph check failed$"
expect "graph: failure blocks the cheap gate" 1 "^cheap check red: web flat check$"
expect "graph: bisect identifies the changed graph" 1 "^BROKEN BY squash 2 of 2: goat2_v1@$V1 "
[ "$(sha "$D" goat2)" = "$G0" ] && ok "graph: goat2 untouched" || fail "graph: goat2 moved"

 # Trailer preservation on both entry points, with duplicate branch and WHAT credit.
D=$WORK/trailers; mkdir -p "$D"; fixture "$D"
TRAILER='Co-authored-by: Example <example@example.invalid>'
(
  cd "$D/seed"
  git checkout -q goat2_b
  echo credit >> b.txt; git add b.txt; git commit -q -m 'credit' -m "$TRAILER"; git push -q origin HEAD
)
git -C "$D/desk" fetch -q origin
run "$D" "$NEW_SCRIPT" "$D/desk" goat2_a "description\n\n$TRAILER"
expect "trailers: single WHAT merges" 0 '^MERGED goat2_a'
[ "$(git -C "$D/origin.git" log -1 --format=%B goat2 | git interpret-trailers --parse)" = "$TRAILER" ] &&
  ok "trailers: WHAT trailer is last" || fail "trailers: WHAT trailer is last"
run "$D" "$NEW_SCRIPT" "$D/desk" goat2_b 'plain description'
expect "trailers: single branch merges" 0 '^MERGED goat2_b'
[ "$(git -C "$D/origin.git" log -1 --format=%B goat2 | git interpret-trailers --parse)" = "$TRAILER" ] &&
  ok "trailers: branch trailer is last" || fail "trailers: branch trailer is last"
D=$WORK/trailers_batch; mkdir -p "$D"; fixture "$D"
(
  cd "$D/seed"
  git checkout -q goat2_b
  echo credit >> b.txt; git add b.txt; git commit -q -m credit -m "$TRAILER"; git push -q origin HEAD
)
git -C "$D/desk" fetch -q origin
A=$(sha "$D" goat2_a); B=$(sha "$D" goat2_b)
run "$D" "$NEW_SCRIPT" "$D/desk" --batch "goat2_a@$A" "description\n\n$TRAILER" "goat2_b@$B" "description\n\n$TRAILER"
expect "trailers: batch merges" 0 '^MERGED train of 2'
for ref in goat2 goat2~1; do
  [ "$(git -C "$D/origin.git" log -1 --format=%B "$ref" | git interpret-trailers --parse)" = "$TRAILER" ] &&
    ok "trailers: batch $ref preserves and deduplicates" || fail "trailers: batch $ref preserves and deduplicates"
done

D=$WORK/trailers_crlf; mkdir -p "$D"; fixture "$D"
run "$D" "$NEW_SCRIPT" "$D/desk" goat2_a "$(printf 'description\r\n\r\n%s' "$TRAILER")"
expect "trailers: CRLF WHAT merges" 0 '^MERGED goat2_a'
[ "$(git -C "$D/origin.git" log -1 --format=%B goat2 | git interpret-trailers --parse)" = "$TRAILER" ] &&
  ok "trailers: CRLF trailer is last" || fail "trailers: CRLF trailer is last"
run "$D" "$NEW_SCRIPT" "$D/desk" goat2_c 'description\n\nNote: keep in body'
expect "trailers: note description merges" 0 '^MERGED goat2_c'
NOTE_SHA=$(sha "$D" goat2_c)
[ "$(git -C "$D/origin.git" log -1 --format=%B goat2)" = "$(printf 'goat2_c: description\n\nNote: keep in body (squash of goat2_c@%s)' "${NOTE_SHA:0:11}")" ] &&
  ok "trailers: plain note retains original message" || fail "trailers: plain note retains original message"

# ---- resumable rounds (owner 2026-12-05: a round never starts over for what does not invalidate what passed) ----
# The real gate with --shard local:1 against a fake cargo whose test build hands two fake test binaries of crate k
# (ka, kb; each with a <name>_ok and a <name>_red test) to the shard tool's recording runner. FAKE_RED_DIR/<b> makes
# <b>_red fail every time, FAKE_FLAKY_DIR/<b> once. Every cargo call and every test binary run is logged.
D=$WORK/resume; mkdir -p "$D"; fixture "$D"
(
  cd "$D/seed"
  lane() { git checkout -q -b "$1" goat2; shift; "$@"; git push -q origin HEAD; }
  lane goat2_rflk sh -c "sed -i.bak 's/^3\$/three/' crates/k/src/lib.rs && rm crates/k/src/lib.rs.bak && git commit -qam rflk"
  git checkout -q -b goat2_tsr goat2; echo r > apps/web/r.ts; git add apps/web/r.ts; git commit -q -m tsr
)
git -C "$D/desk" fetch -q origin
FAKE="$D/fakebin"; mkdir -p "$FAKE"
cat > "$FAKE/cargo" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = metadata ]; then
  printf '{"workspace_root":"%s","workspace_members":["k-id"],"packages":[{"id":"k-id","name":"k","manifest_path":"%s/crates/k/Cargo.toml","dependencies":[],"targets":[{"kind":["lib"],"name":"k","doctest":false}]}]}\n' "$PWD" "$PWD"
  exit 0
fi
echo "cargo $*" >> "$CARGO_LOG"
if [ "$1" = test ] && [[ " $* " == *" --message-format=json-render-diagnostics "* ]]; then
  targs=(); after=""
  for x in "$@"; do [ -n "$after" ] && targs+=("$x"); [ "$x" = -- ] && after=1; done
  mkdir -p target/fake
  for b in ka kb; do
    exe="$PWD/target/fake/$b"; cp "$FAKE_EXE" "$exe"; chmod +x "$exe"
    printf '{"reason":"compiler-artifact","manifest_path":"%s/crates/k/Cargo.toml","target":{"kind":["test"],"name":"%s"},"profile":{"test":true},"executable":"%s"}\n' "$PWD" "$b" "$exe"
    # shellcheck disable=SC2086 # the runner is a command line, as cargo splits it
    (cd crates/k && $CARGO_TARGET_FAKE_HOST_RUNNER "$exe" "${targs[@]}")
  done
fi
exit 0
EOF
printf '#!/bin/sh\necho "host: fake-host"\n' > "$FAKE/rustc"
printf '#!/bin/sh\necho "pnpm $*" >> "$CARGO_LOG"\nexit 0\n' > "$FAKE/pnpm"
cat > "$D/fake_exe" <<'EOF'
#!/usr/bin/env bash
name=$(basename "$0")
echo "run $name $*" >> "$CARGO_LOG"
skips=(); filters=(); exact=""; prev=""
for x in "$@"; do
  if [ "$prev" = --skip ]; then skips+=("$x"); prev=""; continue; fi
  case "$x" in --skip) prev=--skip ;; --exact) exact=1 ;; *) filters+=("$x") ;; esac
done
pass=0; fail=0; failed=(); picked=()
for t in "${name}_ok" "${name}_red"; do
  for s in "${skips[@]}"; do [[ "$t" == *"$s"* ]] && continue 2; done
  if [ "${#filters[@]}" -gt 0 ]; then
    hit=""; for f in "${filters[@]}"; do { [ -n "$exact" ] && [ "$t" = "$f" ]; } || { [ -z "$exact" ] && [[ "$t" == *"$f"* ]]; } && hit=1; done
    [ -n "$hit" ] || continue
  fi
  picked+=("$t")
done
echo "running ${#picked[@]} tests"
for t in "${picked[@]}"; do
  bad=""
  if [ "$t" = "${name}_red" ]; then
    [ -f "$FAKE_RED_DIR/$name" ] && bad=1
    [ -f "$FAKE_FLAKY_DIR/$name" ] && { rm -f "$FAKE_FLAKY_DIR/$name"; bad=1; }
  fi
  if [ -n "$bad" ]; then echo "test $t ... FAILED"; fail=$((fail + 1)); failed+=("$t"); else echo "test $t ... ok"; pass=$((pass + 1)); fi
done
echo
if [ "$fail" -gt 0 ]; then
  printf 'failures:\n'; printf '    %s\n' "${failed[@]}"
  echo "test result: FAILED. $pass passed; $fail failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"; exit 101
fi
echo "test result: ok. $pass passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
EOF
chmod +x "$FAKE/cargo" "$FAKE/rustc" "$FAKE/pnpm" "$D/fake_exe"
mkdir -p "$D/red" "$D/flaky"
export CARGO_LOG="$D/cargo.log" FAKE_EXE="$D/fake_exe" FAKE_RED_DIR="$D/red" FAKE_FLAKY_DIR="$D/flaky"
resume_run() {  # resume_run <train...>: the desk's --batch call, dry run, results in $D/cache (RESUME_CACHE)
  PATH="$FAKE:$PATH" GOAT2_MERGE_DRY=1 GOAT2_MERGE_SHARD_ALLOW_THIS_HOST=1 \
    GOAT2_SHARD_ALLOW_THIS_HOST=1 GOAT2_MERGE_CACHE_DIR="${RESUME_CACHE:-$D/cache}" run "$D" "$NEW_SCRIPT" "$D/desk" --batch "$@"
}
log_has() { grep -Eq -- "$1" "$CARGO_LOG"; }
RSM=$(sha "$D" goat2_rsm); RFLK=$(sha "$D" goat2_rflk)
# A real red: kb_red fails every time. Each red binary is rerun alone 3x before the train is called broken.
: > "$CARGO_LOG"; touch "$D/red/kb"
resume_run "goat2_rsm@$RSM" "rsm"
expect "resume: a deterministic red binary fails the train" 1 "RED k:test:kb on local"
expect "resume: the red binary was rerun alone 3 times first" 1 "isolated reruns of k:test:kb: 0 of 3 green"
# (1) The desk adds kb_red to the skip list and reruns the train: nothing passed before runs again, and kb (red only
# in kb_red) counts green without running.
: > "$CARGO_LOG"
GOAT2_MERGE_SKIP_TESTS="kb_red" resume_run "goat2_rsm@$RSM" "rsm"
expect "resume: skip-list rerun lands the train" 0 "^MERGED train of 1 squashes \(goat2_rsm@$RSM\)"
expect "resume: skip-list rerun keeps every test binary" 0 "resume: all 2 test binaries passed before on the same Rust inputs"
expect "resume: skip-list rerun skips the compile stage" 0 "^compile: passed before on the same Rust inputs"
expect "resume: skip-list rerun skips clippy" 0 "^clippy: passed before on the same Rust inputs"
log_has '^run k[ab]|^cargo (fmt|check|clippy|test)' && { fail "resume: the skip-list rerun ran cargo or a test binary:"; sed 's/^/    /' "$CARGO_LOG"; } ||
  ok "resume: the skip-list rerun ran no cargo stage and no test binary"
# (2) goat2 moves by a TS-only squash and the desk reruns the train on the new goat2: only the cheap stage reruns.
land_on_goat2 goat2_tsr
: > "$CARGO_LOG"
GOAT2_MERGE_SKIP_TESTS="kb_red" resume_run "goat2_rsm@$RSM" "rsm"
expect "resume: after a TS-only goat2 move the train lands" 0 "^MERGED train of 1 squashes \(goat2_rsm@$RSM\)"
expect "resume: after a TS-only goat2 move the test binaries are kept" 0 "resume: all 2 test binaries passed before on the same Rust inputs"
log_has '^run k[ab]|^cargo (fmt|check|clippy|test)' && { fail "resume: a TS-only goat2 move reran Rust:"; sed 's/^/    /' "$CARGO_LOG"; } ||
  ok "resume: a TS-only goat2 move reran no Rust stage and no test binary"
log_has '^pnpm check:ratchets' && ok "resume: the cheap stage ran again on the new tree" || fail "resume: cheap stage not rerun after the move"
# (3) + (4) New Rust inputs: every binary runs; two fail once each and pass alone 3 times: flakes, the round stays
# green, no bisect and no second round.
rm -f "$D/red/kb"; touch "$D/flaky/ka" "$D/flaky/kb"; : > "$CARGO_LOG"
resume_run "goat2_rflk@$RFLK" "rflk"   # no --shard: a --batch train runs per test binary on its own
expect "resume: two binaries failing once each still land the train" 0 "^MERGED train of 1 squashes \(goat2_rflk@$RFLK\)"
expect "resume: ka is a flake" 0 "FLAKE \(not blamed\): k:test:ka \(ka_red\)"
expect "resume: kb is a flake" 0 "FLAKE \(not blamed\): k:test:kb \(kb_red\)"
grep -Eq "^(bisect|round 2|BROKEN BY)" <<<"$OUT" && fail "resume: flakes restarted or bisected the round" || ok "resume: flakes neither restart nor bisect"
log_has '^run ka $' && log_has '^run kb $' && ok "resume: new Rust inputs run every test binary" || fail "resume: binaries not rerun on new Rust inputs"
# A record that cannot be written is no record: the next run on the same inputs runs the stage again.
mkdir -p "$D/rocache"; chmod 500 "$D/rocache"; : > "$CARGO_LOG"
RESUME_CACHE="$D/rocache/c" resume_run "goat2_rflk@$RFLK" "rflk"
RESUME_CACHE="$D/rocache/c" resume_run "goat2_rflk@$RFLK" "rflk"
expect "resume: an unwritable record folder still lands the train" 0 "^MERGED train of 1 squashes"
grep -q "passed before" <<<"$OUT" && fail "resume: a stage counted as passed without a written record" ||
  ok "resume: nothing counts as passed when its record could not be written"
chmod 700 "$D/rocache"
unset CARGO_LOG FAKE_EXE FAKE_RED_DIR FAKE_FLAKY_DIR

# ---- checkout lock: one landing owns its checkout for the whole run (mac-studio 2026-12-07) ----------------------
# Hold installation until the test drops the go file. A second run in the same checkout must not touch it.
D=$WORK/colock; mkdir -p "$D"; fixture "$D"
DESK=$D/desk; HOLD=$D/hold; mkdir -p "$HOLD"
COL="$(git -C "$DESK" rev-parse --absolute-git-dir)/goat2-lane-merge.lock"
export GOAT2_MERGE_CHECKOUT_POLL=1
HOOK="echo \$\$ > '$HOLD/child'; : > '$HOLD/started'; while [ ! -e '$HOLD/go' ]; do sleep 0.1; done"
wait_file() { local i=0; until [ -e "$1" ]; do sleep 0.1; i=$((i + 1)); [ "$i" -lt 600 ] || return 1; done; }
desk_state() { git -C "$DESK" rev-parse HEAD; git -C "$DESK" reflog | wc -l; git -C "$DESK" status --porcelain; }
gone() { local i=0; while ps -p "$1" -o pid= >/dev/null 2>&1; do sleep 0.1; i=$((i + 1)); [ "$i" -lt 50 ] || return 1; done; }

(cd "$DESK" && FAKE_ON_INSTALL="$HOOK" exec bash "$NEW_SCRIPT" goat2_a "a") > "$D/first.out" 2>&1 &
P1=$!
wait_file "$HOLD/started" && ok "lock: first landing is inside its gate" || fail "lock: first landing never reached its gate"
[ -d "$COL" ] && grep -q "^pid=$P1\$" "$COL/owner" && ok "lock: the owner file names the gating run" ||
  fail "lock: no owner file naming pid $P1 while it gates"
BEFORE=$(desk_state)
run "$D" "$NEW_SCRIPT" "$DESK" --no-wait goat2_b "b"
expect "lock: --no-wait exits 7 while another landing owns the checkout" 7 "^BUSY: another landing owns this checkout .*goat2_a"
(cd "$DESK" && exec bash "$NEW_SCRIPT" goat2_b "b") > "$D/second.out" 2>&1 &
P2=$!
sleep 4   # four lock polls
grep -q '^waiting: another landing owns this checkout .*goat2_a' "$D/second.out" &&
  ok "lock: a second run says it waits and for whom" || { fail "lock: second run did not report waiting:"; sed 's/^/    /' "$D/second.out"; }
[ "$(desk_state)" = "$BEFORE" ] && ok "lock: HEAD, reflog and files untouched while the first run gates" ||
  fail "lock: the checkout changed while another landing held it"
: > "$HOLD/go"
set +e; wait "$P1"; R1=$?; wait "$P2"; R2=$?; set -e
[ "$R1" = 0 ] && grep -q '^MERGED goat2_a' "$D/first.out" && ok "lock: the first run lands" ||
  { fail "lock: first run rc=$R1:"; sed 's/^/    /' "$D/first.out"; }
[ "$R2" = 0 ] && grep -q '^MERGED goat2_b' "$D/second.out" && ok "lock: the waiting run lands after it" ||
  { fail "lock: second run rc=$R2:"; sed 's/^/    /' "$D/second.out"; }
[ "$(git -C "$D/origin.git" log --format=%s -2 goat2 | cut -d: -f1 | tr '\n' ' ')" = "goat2_b goat2_a " ] &&
  ok "lock: goat2 got a, then b on top" || fail "lock: goat2 order: $(git -C "$D/origin.git" log --format=%s -2 goat2)"
[ ! -e "$COL" ] && ok "lock: released after success" || fail "lock: still held after both runs succeeded"

# Failure (red gate) releases it.
run "$D" "$NEW_SCRIPT" "$DESK" goat2_bad "bad"
expect "lock: a red gate fails the run" 1 "GATE FAILED"
[ ! -e "$COL" ] && ok "lock: released after a red gate" || fail "lock: still held after a red gate"

# SIGINT (Ctrl-C to the run's process group) inside the gate's wait: the child is reaped, no "unbound variable", no
# red-gate handling, the lock is released and the checkout is back on its branch, nothing pushed.
rm -f "$HOLD"/*; G0=$(sha "$D" goat2)
set -m
(cd "$DESK" && GOAT2_MERGE_DRY=1 GOAT2_MERGE_SKIP_GATES=1 GOAT2_MERGE_TEST_GATE_HOOK="$HOOK" exec bash "$NEW_SCRIPT" goat2_c "c") > "$D/int.out" 2>&1 &
P3=$!
set +m
wait_file "$HOLD/started" || fail "lock: interrupted run never reached its gate"
CHILD=$(cat "$HOLD/child")
kill -INT -- "-$P3"
set +e; wait "$P3"; R3=$?; set -e
[ "$R3" = 130 ] && ok "lock: SIGINT ends the run with 130" || { fail "lock: SIGINT rc=$R3, want 130:"; sed 's/^/    /' "$D/int.out"; }
grep -Eq 'unbound variable|GATE FAILED|bisect' "$D/int.out" && { fail "lock: SIGINT output:"; sed 's/^/    /' "$D/int.out"; } ||
  ok "lock: SIGINT shows no unbound variable and no red-gate handling"
gone "$CHILD" && ok "lock: SIGINT reaps the gate's child" || { fail "lock: gate child $CHILD survived SIGINT"; kill "$CHILD" 2>/dev/null || true; }
[ ! -e "$COL" ] && ok "lock: released after SIGINT" || fail "lock: still held after SIGINT"
[ "$(git -C "$DESK" symbolic-ref -q --short HEAD)" = goat2 ] && [ -z "$(git -C "$DESK" status --porcelain)" ] &&
  ok "lock: SIGINT puts the checkout back on its branch, clean" || fail "lock: checkout not restored after SIGINT"
[ "$(sha "$D" goat2)" = "$G0" ] && ok "lock: SIGINT pushed nothing" || fail "lock: goat2 moved after SIGINT"

# A lock left by a run that died (its pid is gone) is taken over.
sleep 0 & DEAD=$!; wait "$DEAD" || true
mkdir "$COL"; printf 'pid=%s\nhost=%s\nstart=x\nwhat=goat2_dead\n' "$DEAD" "$(hostname -s)" > "$COL/owner"
run "$D" "$NEW_SCRIPT" "$DESK" goat2_c "c"
expect "lock: a dead holder's lock is taken over" 0 "checkout lock: goat2_dead .* no longer runs; taking over"
expect "lock: the run after the takeover lands" 0 "^MERGED goat2_c"
[ ! -e "$COL" ] && ok "lock: released after the takeover run" || fail "lock: still held after the takeover run"

# Something outside the landing moves HEAD under the gate (here: back to goat2, the squash's parent): the run stops, pushes nothing, leaves the checkout alone.
G0=$(sha "$D" goat2); git -C "$DESK" checkout -q goat2; git -C "$DESK" reset -q --hard origin/goat2
FAKE_ON_INSTALL="git checkout -q --detach HEAD~1" run "$D" "$NEW_SCRIPT" "$DESK" goat2_late "late"
expect "lock: HEAD moved under the gate stops the run" 1 "^CHECKOUT CHANGED UNDER THE GATE"
[ "$(sha "$D" goat2)" = "$G0" ] && ok "lock: nothing pushed after HEAD moved" || fail "lock: goat2 moved after a foreign HEAD move"
[ "$(git -C "$DESK" rev-parse HEAD)" = "$G0" ] && ok "lock: the moved checkout is left as found" ||
  fail "lock: the run changed the checkout after a foreign HEAD move"
[ ! -e "$COL" ] && ok "lock: released after a foreign HEAD move" || fail "lock: still held after a foreign HEAD move"
unset GOAT2_MERGE_CHECKOUT_POLL


echo
if [ "$FAILS" -gt 0 ]; then echo "test-lane-merge: $FAILS failure(s)"; exit 1; fi
echo "test-lane-merge: all passed"

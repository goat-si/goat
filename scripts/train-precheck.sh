#!/usr/bin/env bash
# Train precheck (owner 2026-12-05, docs/operations/landing-speed.md section 4): before a desk starts the long macOS
# gate, build the exact combined squash candidate of a train on the current origin/goat2 and run only the fast stage
# of the gate: cargo fmt --check, cargo check --workspace --all-targets --locked, then the cheap combined checks
# (cargo test -p goat2-contracts when goat2-contracts or a crate using it changed, pnpm -r typecheck, pnpm
# check:ratchets, the v1 lift check, conflict markers). A red combination is bisected by squash; the offender is
# dropped and the rest is checked again, so one run names every branch to drop or bounce and the train that is left.
#
# It runs origin/goat2's lane-merge.sh with --batch --precheck: the same squash builder (one squash per branch, in
# order, on origin/goat2) and the same gate code as the real train. It never takes the merge lock and never pushes.
#
# usage (from a clean checkout of the repository; desks run it on an idle Linux machine, cc-12/13/14, via a GOAT task):
#   scripts/train-precheck.sh goat2_<a>@<sha> [goat2_<b>@<sha> ...]     (the train, in landing order)
# exit: 0 every branch combines; 4 offenders found (listed with the train that is left); 1 error; 2 usage.
# Env: GOAT2_PRECHECK_LANE_MERGE=<path> runs that lane-merge.sh instead of origin/goat2's (fixture test only).
# Whole script in one brace group (see lane-merge.sh): bash parses it before the checkouts below can change it.
{
set -uo pipefail
usage() { echo "usage: scripts/train-precheck.sh goat2_<a>@<sha> [goat2_<b>@<sha> ...]"; exit 2; }
[ $# -ge 1 ] || usage
for e in "$@"; do
  [[ "$e" =~ ^[A-Za-z0-9._/-]+@[0-9a-f]{7,40}$ ]] || { echo "bad train entry '$e': want <branch>@<sha, 7-40 hex>"; exit 2; }
done
TMPS=()
cleanup() { [ ${#TMPS[@]} -eq 0 ] || rm -f "${TMPS[@]}"; }
trap cleanup EXIT
LM=${GOAT2_PRECHECK_LANE_MERGE:-}
if [ -z "$LM" ]; then
  git fetch -q origin goat2 || { echo "fetch of origin goat2 failed"; exit 1; }
  LM=$(mktemp "${TMPDIR:-/tmp}/goat2-precheck-lane-merge.XXXXXX") || exit 1; TMPS+=("$LM")
  git show origin/goat2:scripts/lane-merge.sh > "$LM" || { echo "origin/goat2 has no scripts/lane-merge.sh"; exit 1; }
fi
LOG=$(mktemp "${TMPDIR:-/tmp}/goat2-precheck.XXXXXX") || exit 1; TMPS+=("$LOG")

# Every iteration builds on the goat2 of that moment. If goat2 moves between iterations, drops found on the older
# goat2 may no longer hold: start over with the whole train on the new goat2 (at most 3 times).
LEFT=("$@"); DROPS=(); BASE=""; RESULT=""; RESTARTS=0
while [ ${#LEFT[@]} -gt 0 ]; do
  args=(); for e in "${LEFT[@]}"; do args+=("$e" "precheck"); done
  echo "== precheck of ${#LEFT[@]} branches: ${LEFT[*]}"
  bash "$LM" --batch --precheck "${args[@]}" 2>&1 | tee "$LOG"; rc=${PIPESTATUS[0]}
  # lane-merge.sh prints the goat2 it built on before any outcome (green, red, conflict, nothing to merge).
  b=$(sed -n 's/^precheck base: goat2 \([0-9a-f]\{40\}\)$/\1/p' "$LOG" | head -1)
  [ -n "$b" ] || { echo "PRECHECK ERROR: lane-merge.sh --precheck exited $rc before building on a goat2 (see its output above)"; exit 1; }
  if [ -n "$BASE" ] && [ "$b" != "$BASE" ] && [ ${#DROPS[@]} -gt 0 ]; then
    RESTARTS=$((RESTARTS + 1))
    [ "$RESTARTS" -le 3 ] || { echo "PRECHECK ERROR: goat2 kept moving (4 bases in one precheck); rerun later"; exit 1; }
    echo "== goat2 moved from ${BASE:0:11} to ${b:0:11} between iterations: starting over with the whole train"
    LEFT=("$@"); DROPS=(); BASE=""; RESULT=""
    continue
  fi
  BASE=$b
  if [ "$rc" -eq 0 ] && grep -q '^PRECHECK GREEN' "$LOG"; then RESULT=green; break; fi
  if [ "$rc" -eq 0 ] && grep -q '^nothing to merge' "$LOG"; then RESULT=nothing; break; fi
  # The offender is named by its spec (squash numbers skip branches that add nothing).
  why="breaks the combination with the squashes before it"
  off=$(sed -n 's/^BROKEN BY squash \([0-9]*\) of [0-9]*: \([A-Za-z0-9._\/-]*@[0-9a-f]*\).*/\2 \1/p' "$LOG" | head -1)
  if [ -z "$off" ]; then
    why="does not apply on goat2 plus the squashes before it"
    off=$(sed -n 's/^CONFLICT: squash \([0-9]*\) of [0-9]* (\([A-Za-z0-9._\/-]*@[0-9a-f]*\)).*/\2 \1/p' "$LOG" | head -1)
  fi
  [ -n "$off" ] || { echo "PRECHECK ERROR: lane-merge.sh --precheck exited $rc without naming a squash (see its output above)"; exit 1; }
  spec=${off% *}; k=${off##* }
  [ "$k" = 1 ] && [ "$why" != "${why#breaks}" ] && why="breaks on goat2 alone as squash 1 (or goat2 itself is red: check the base, landing-speed.md section 6)"
  KEEP=(); found=""
  for e in "${LEFT[@]}"; do
    if [ -z "$found" ] && [ "$e" = "$spec" ]; then found=1; else KEEP+=("$e"); fi
  done
  [ -n "$found" ] || { echo "PRECHECK ERROR: lane-merge.sh named $spec, which is not in the train"; exit 1; }
  DROPS+=("$spec: $why")
  LEFT=(${KEEP[@]+"${KEEP[@]}"})
done

echo
echo "PRECHECK SUMMARY on goat2 ${BASE:-?} (compile and cheap combined checks; nothing pushed, no lock taken)"
for d in ${DROPS[@]+"${DROPS[@]}"}; do echo "  drop: $d"; done
if [ ${#LEFT[@]} -gt 0 ]; then echo "  train: ${LEFT[*]}${RESULT:+ ($RESULT)}"; else echo "  train: (empty)"; fi
[ ${#DROPS[@]} -eq 0 ] && exit 0
exit 4
}

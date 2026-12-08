#!/usr/bin/env bash
# Fast lane merge into goat2 (owner rule 2026-11-29 ~21:00 KST): squash, gates OUTSIDE the push lock, push lock only to
# push; one landing owns its checkout for the whole run (checkout lock, 2026-12-07).
#
# usage (from your lane worktree, clean, branch pushed):
#   scripts/lane-merge.sh [--full-tests] [--no-wait] goat2_<lane> "<what, one line; name the review PASS sha>"
#   --full-tests (or GOAT2_MERGE_FULL=1): whole-workspace gate (fmt, clippy, cargo test --workspace); for the
#   coordinator's periodic batch runs on lidge (Linux) and mac-studio (macOS), or when a lane wants it.
#   --no-wait (or GOAT2_MERGE_NO_WAIT=1): when another landing owns this checkout, exit 7 at once (touching nothing)
#   instead of waiting for it. Every mode (single, --batch, --precheck, --on-candidate) takes the checkout lock.
# batch train (the desk, from any clean worktree; owner 2026-12-04):
#   scripts/lane-merge.sh [--full-tests] --batch goat2_<a>@<sha> "<what a>" goat2_<b>@<sha> "<what b>" ...
#   Squashes each approved commit, in the order given, as its own commit on top of origin/goat2, gates the combined
#   tip once and pushes once (same lock and fast path as below). Gate red: it bisects by squash (gates on prefixes of
#   the train) and names the first squash whose prefix is red; goat2 is left untouched (exit 1). A squash that does
#   not apply stops the train the same way. Lane branches are not replanted: each lane resets onto goat2 itself.
# train precheck (owner 2026-12-05; scripts/train-precheck.sh wraps it):
#   scripts/lane-merge.sh --batch --precheck goat2_<a>@<sha> "<what a>" ...
#   Builds the same squashes on origin/goat2 and runs only the fast stage of the gate (cargo fmt --check, cargo check,
#   the cheap combined checks of step 2 below); red: bisects with that stage only. Exits before the lock: it never
#   takes the merge lock and never pushes (0 green, 1 red or conflict).
# speculative pre-gate on another desk's in-flight train (owner 2026-12-05; landing-speed.md section 4):
#   Desk A: scripts/lane-merge.sh --batch --publish-candidate deskA <train>
#     Every round publishes the tip it gates as refs/goat2-candidates/deskA on origin (never goat2) and withdraws it
#     when the round ends: after the push, on a red gate (before the bisect), on exit. A re-gate round republishes.
#   Desk B: scripts/lane-merge.sh --batch --on-candidate deskA <train>   (or --on-candidate <sha>)
#     Builds and gates its train on top of that candidate instead of origin/goat2. Gate green: it waits (no lock,
#     GOAT2_MERGE_CANDIDATE_WAIT seconds, default 5400, polling every GOAT2_MERGE_CANDIDATE_POLL, default 30) while
#     the candidate is still in flight (the ref still names it and goat2 is behind it), then lands only if origin/goat2
#     now equals the candidate exactly: it pushes the gated train as a plain fast-forward without re-gating. Anything
#     else (goat2 moved elsewhere, the candidate was withdrawn or replaced, the wait ran out, the ref is missing) prints
#     DISCARDED, pushes nothing and exits 5: rerun the train as a normal --batch train on the new goat2.
# sharded long stage (opt-in, owner 2026-12-05; landing-speed.md section 7 row 10):
#   scripts/lane-merge.sh --batch --shard local[:<slots>][,<ssh host>...] <train>   (or GOAT2_MERGE_SHARD=<hosts>)
#   Stage 3's "cargo test -p ..." runs through scripts/lib/shard_gate.py: this machine and each idle shard host (an
#   ssh destination, e.g. jun@macbookpro2) build the test binaries of the exact candidate (shard hosts in their fixed
#   ~/Developer/goat2_shard, starting right away, while this machine compiles and runs clippy), then one queue hands
#   the test binaries out, heaviest first, to every free slot. Same verdict rules: exit code plus the final
#   "test result:" lines per binary; a shard host's red is rerun here and only this machine's result counts; every
#   red binary (up to 6) is rerun alone 3 times here (3 green = FLAKE, named, not blamed). A shard host that is busy,
#   low on disk, unreachable or of another OS is skipped and its binaries run elsewhere. Logs: /tmp/goat2-shard-<sha12>/.
#   Per-binary results are kept per Rust-input hash (see "Resumable desk rounds" below). Without --shard a --batch
#   train runs the same per-binary stage with one slot on this machine (local:1).
#
# What it does:
#  0. Checkout lock (mac-studio 2026-12-07): before anything reads or moves this checkout, the run takes
#     <git dir of this checkout>/goat2-lane-merge.lock and keeps it through squash, gates, push, post-push checks and
#     replant, until its EXIT trap has put the checkout back. A second run in the same checkout waits (message every
#     minute) or, with --no-wait, exits 7; other worktrees are not affected, so lanes still gate in parallel.
#  1. Squash candidate: detached origin/goat2 + `git merge --squash origin/goat2_<lane>` -> one commit
#     "goat2_<lane>: <what>". Conflict with goat2 -> stop (rebase/merge goat2 into your branch first).
#  2. Smart gate on that candidate (owner 2026-12-01, Option A), in YOUR worktree, with no push lock held (only the
#     checkout lock of step 0):
#     - no Rust change (nothing under crates/, no Cargo.toml/Cargo.lock): no cargo at all; pnpm -r typecheck when
#       TS changed, pnpm check:ratchets, the v1 lift check when apps/web/src/v1/ or the lift lists changed, conflict markers;
#     - Rust changed: cargo fmt --check, cargo check --workspace --all-targets --locked, then clippy + cargo test
#       -p <crate> for the touched crates only (root manifests alone: the workspace check, no crate tests);
#       plus the TS checks above when TS changed too.
#     Order, cheapest first (owner 2026-12-05): compile (fmt + check; red = gates() exit 3), then the cheap combined
#     checks (cargo test -p goat2-contracts when goat2-contracts or a crate using it changed, pnpm -r typecheck,
#     pnpm check:ratchets, the v1 lift check, conflict markers; red = exit 4), then clippy and the long cargo test,
#     then the Pen and mobile gates (red = exit 1). A red bisect gates prefixes only up to the stage that went red.
#     Lanes on every machine gate in parallel.
#  3. Takes the machine lock + the cross-machine ref lock only to push (seconds, not minutes).
#     - origin/goat2 unchanged since the gates -> push the gated commit.
#     - origin moved, and the new commits and yours touch no common path, no manifest of the same class on both sides
#       (Rust: Cargo.toml/Cargo.lock/rust-toolchain.toml; Node: package.json/pnpm-lock.yaml/pnpm-workspace.yaml) and
#       not both crates/goat2-contracts
#       -> cherry-pick onto the new origin cleanly and push WITHOUT re-gating, then a post-push compile check.
#     - otherwise -> release, re-gate on the new origin outside the lock, try again (max 4 rounds).
#  4. Resets/replants your lane branch on the new goat2 (squash leaves your old commits behind) and pushes it.
#
# Post-push check red (only after a fast path) = goat2 is broken by YOUR merge: fix forward at once, first thing.
# Env: GOAT2_MERGE_DRY=1 -> everything except the goat2 push and lock (uses refs/locks/goat2-merge-dry, push --dry-run).
#      GOAT2_MERGE_SKIP_TESTS="<test names>" -> owner-waived tests only (named in the commit message).
#      GOAT2_MERGE_JOBS=<n>, GOAT2_MERGE_TEST_THREADS=<n> -> replace the gate's memory budget (see gate_budget below).
#      GOAT2_MERGE_SKIP_GATES=1, GOAT2_MERGE_TEST_BASE=<rev> -> testing this script only; never for a real merge.
# The whole script is one brace group that ends in exit (lane C, P5-M report 2026-12-01): bash then parses all of
# it before running anything and never reads this file again. Lanes run the script from the worktree it checks out
# (detached origin/goat2, then the replanted branch); when goat2 changed this file meanwhile, bash went on reading the
# new file at its old byte offset, and two good merges exited 1. Keep every line inside the braces.
{
set -uo pipefail
G() { git -c user.name=JUN -c user.email=jun@lidgeai.com "$@"; }   # author/committer JUN on every machine
# Self-hosting safety: scrub ambient GOAT 2 host/agent runtime vars before running gate build/test
# commands so tests never inherit the running GOAT 2 app's data dir, port, owner id, or helpers.
# Preserves GOAT2_MERGE_*, disk-preflight threshold variables and GOAT_V1_LIFT_SOURCE (the GOAT 1 checkout the v1 lift
# check reads; the check's own error message asks for it). Never prints variable values.
scrub_self_hosting_env() {
  local name
  while IFS= read -r name; do
    case "$name" in
      GOAT2_MERGE_*|GOAT2_MIN_FREE_GB|GOAT2_WARN_FREE_GB|GOAT_V1_LIFT_SOURCE) ;;
      GOAT2_*|GOAT_*|T3CODE_*|T3_ACP_MCP_*|ELECTRON_RUN_AS_NODE) unset "$name" ;;
    esac
  done < <(compgen -e)
}
if [ -n "${GOAT2_MERGE_SELF_HOST_ENV_CHECK:-}" ]; then
  # Test hook: print only surviving GOAT*/T3*/ELECTRON_RUN_AS_NODE variable names (never values).
  ( scrub_self_hosting_env; compgen -e | grep -E '^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_|ELECTRON_RUN_AS_NODE)' | sort || true )
  exit 0
fi
FULL=${GOAT2_MERGE_FULL:-}
BATCH=""
PRECHECK=""
ON_CAND=""; ON_CAND_SET=""; PUBLISH=""; PUBLISH_SET=""
SHARD=${GOAT2_MERGE_SHARD:-}
NO_WAIT=${GOAT2_MERGE_NO_WAIT:-}
ARGS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --full-tests) FULL=1 ;;
    --no-wait) NO_WAIT=1 ;;
    --batch) BATCH=1 ;;
    --precheck) PRECHECK=1 ;;
    --on-candidate) ON_CAND_SET=1; ON_CAND=${2:-}; [ $# -gt 1 ] && shift ;;
    --publish-candidate) PUBLISH_SET=1; PUBLISH=${2:-}; [ $# -gt 1 ] && shift ;;
    --shard) SHARD=${2:-}; [ $# -gt 1 ] && shift; [ -n "$SHARD" ] || SHARD=" " ;;
    *) ARGS+=("$1") ;;
  esac
  shift
done
[ -z "$PRECHECK" ] || [ -n "$BATCH" ] || { echo "usage: --precheck goes with --batch (scripts/train-precheck.sh wraps it)"; exit 2; }
[ -z "$ON_CAND_SET$PUBLISH_SET" ] || [ -n "$BATCH" ] || { echo "usage: --on-candidate and --publish-candidate go with --batch"; exit 2; }
[ -z "$SHARD" ] || [ -n "$BATCH" ] || { echo "usage: --shard goes with --batch"; exit 2; }
# A desk train's long tests always run per test binary (resumable, isolated reruns of a red binary; owner
# 2026-12-05): one binary at a time on this machine unless --shard says more. GOAT2_MERGE_SERIAL_TESTS=1 keeps the
# plain serial cargo test (fixture tests of the gate order only).
[ -n "$BATCH" ] && [ -z "$SHARD" ] && [ -z "${GOAT2_MERGE_SERIAL_TESTS:-}" ] && SHARD=local:1
[ -z "$SHARD" ] || [[ "$SHARD" =~ ^[A-Za-z0-9@._:-]+(,[A-Za-z0-9@._:-]+)*$ ]] ||
  { echo "usage: --shard local[:<slots>][,<ssh host>...], e.g. --shard local:2,jun@macbookpro2"; exit 2; }
[ -z "$PRECHECK" ] || [ -z "$PUBLISH_SET" ] || { echo "usage: --precheck never publishes a candidate (drop --publish-candidate)"; exit 2; }
[ -z "$ON_CAND_SET" ] || [[ "$ON_CAND" =~ ^[A-Za-z0-9._-]+$ ]] ||
  { echo "usage: --on-candidate <name of refs/goat2-candidates/<name>, e.g. deskA | commit sha>"; exit 2; }
[ -z "$PUBLISH_SET" ] || [[ "$PUBLISH" =~ ^[A-Za-z0-9._-]+$ ]] ||
  { echo "usage: --publish-candidate <name> (letters, digits, . _ -), e.g. deskA"; exit 2; }
# The train: SRCS[i] is what squash i merges, SQBR[i] its branch, SPECS[i] its "<branch>@<sha>" (batch only).
SRCS=(); SQBR=(); SPECS=(); WHATS=()
if [ -n "$BATCH" ]; then
  BR=""; WHAT=""
  [ "${#ARGS[@]}" -ge 2 ] && [ $(( ${#ARGS[@]} % 2 )) -eq 0 ] ||
    { echo "usage: scripts/lane-merge.sh [--full-tests] --batch [--precheck] [--publish-candidate <name>] [--on-candidate <name|sha>] goat2_<a>@<sha> \"<what a>\" [goat2_<b>@<sha> \"<what b>\" ...]"; exit 2; }
  for ((i = 0; i < ${#ARGS[@]}; i += 2)); do
    [[ "${ARGS[$i]}" =~ ^([A-Za-z0-9._/-]+)@([0-9a-f]{7,40})$ ]] && [ -n "${ARGS[$((i + 1))]}" ] ||
      { echo "bad train entry '${ARGS[$i]}' \"${ARGS[$((i + 1))]}\": want <branch>@<sha, 7-40 hex> \"<what>\""; exit 2; }
    SQBR+=("${BASH_REMATCH[1]}"); SPECS+=("${ARGS[$i]}"); WHATS+=("${ARGS[$((i + 1))]}")
  done
else
BR=${ARGS[0]:-}; WHAT=${ARGS[1]:-}
[ -n "$BR" ] && [ -n "$WHAT" ] || { echo "usage: scripts/lane-merge.sh [--full-tests] goat2_<lane> \"<what>\""; exit 2; }
fi
DRY=${GOAT2_MERGE_DRY:-}; SKIP=${GOAT2_MERGE_SKIP_GATES:-}
# Owner test waivers only (named tests, space-separated): GOAT2_MERGE_SKIP_TESTS="mod::tests::a mod::tests::b".
# Each is passed as `-- --skip <name>` (substring match, so use full paths) and written into the merge commit message.
WAIVED=${GOAT2_MERGE_SKIP_TESTS:-}
SKIPARGS=()
if [ -n "$WAIVED" ]; then SKIPARGS=(--); for t in $WAIVED; do SKIPARGS+=(--skip "$t"); done; fi
ROOT=$(git rev-parse --show-toplevel) || exit 1
cd "$ROOT" || exit 1
ME="$BR $$ $(hostname -s)"; [ -n "$BATCH" ] && ME="batch(${SQBR[*]}) $$ $(hostname -s)"
# Interrupts end the run through the EXIT trap (locks released, checkout put back). Bash also defers these until a
# foreground gate returns, so a Ctrl-C during a gate ends the landing instead of reading as a red gate.
trap 'exit 130' INT; trap 'exit 143' TERM; trap 'exit 129' HUP
# Checkout lock (step 0 above; mac-studio 2026-12-07). The machine lock $L and the ref lock below cover only the push,
# so a free $L never meant the checkout was idle: two landings in ~/Developer/goat2 at once moved HEAD under each
# other's gate and left unresolved paths. This lock lives in this checkout's own git dir (one per worktree) and holds
# an owner file: pid, host, the pid's start time and what it lands. A holder on this host whose pid is gone, or now
# names a process started at another time (pid reuse), is stale and taken over; an owner file still missing a minute
# after the directory appeared (a run killed between mkdir and write) is stale too.
CO_LOCK="$(git rev-parse --absolute-git-dir)/goat2-lane-merge.lock"; CO_ME=""
pid_start() { ps -o lstart= -p "$1" 2>/dev/null | tr -s ' ' | sed 's/^ //; s/ $//'; }
co_gone() {  # $1 = owner file text: true when the landing that wrote it no longer runs
  local pid host start
  pid=$(sed -n 's/^pid=//p' <<<"$1"); host=$(sed -n 's/^host=//p' <<<"$1"); start=$(sed -n 's/^start=//p' <<<"$1")
  [ "$host" = "$(hostname -s)" ] || return 1   # another machine's run (a shared disk): never judged from here
  [[ "$pid" =~ ^[0-9]+$ ]] || return 0
  ps -p "$pid" -o pid= >/dev/null 2>&1 || return 0
  [ -z "$start" ] || [ "$(pid_start "$pid")" = "$start" ] || return 0
  return 1
}
co_lock() {
  local owner said waited=0 next=0 poll=${GOAT2_MERGE_CHECKOUT_POLL:-5} stale
  [[ "$poll" =~ ^[1-9][0-9]*$ ]] || poll=5
  CO_ME=$(printf 'pid=%s\nhost=%s\nstart=%s\nwhat=%s' "$$" "$(hostname -s)" "$(pid_start $$)" "$ME")
  until mkdir "$CO_LOCK" 2>/dev/null; do
    owner=$(cat "$CO_LOCK/owner" 2>/dev/null)
    said=$(sed -n 's/^what=//p' <<<"$owner"); said="${said:-a landing} (pid $(sed -n 's/^pid=//p' <<<"$owner") on $(sed -n 's/^host=//p' <<<"$owner"))"
    if { [ -n "$owner" ] && co_gone "$owner"; } ||
       { [ -z "$owner" ] && [ -n "$(find "$CO_LOCK" -maxdepth 0 -mmin +1 2>/dev/null)" ]; }; then
      # Take it by rename (atomic: one waiter wins), then make sure the renamed lock is the stale one we judged.
      stale="$CO_LOCK.stale.$$"
      if mv "$CO_LOCK" "$stale" 2>/dev/null; then
        if [ "$(cat "$stale/owner" 2>/dev/null)" = "$owner" ]; then
          echo "checkout lock: $said no longer runs; taking over its lock on $ROOT"
          rm -rf "$stale"
        elif [ ! -e "$CO_LOCK" ]; then mv "$stale" "$CO_LOCK" 2>/dev/null || true   # a live holder's: put it back
        fi
      fi
      continue
    fi
    if [ -n "$NO_WAIT" ]; then
      echo "BUSY: another landing owns this checkout $ROOT: $said. Nothing was touched (--no-wait); rerun when it ends, or rerun without --no-wait to wait."
      exit 7
    fi
    if [ "$waited" -ge "$next" ]; then
      echo "waiting: another landing owns this checkout $ROOT: $said. This run touches nothing until it ends (${waited}s so far; Ctrl-C stops waiting)."
      next=$((next + 60))
    fi
    sleep "$poll"; waited=$((waited + poll))
  done
  printf '%s\n' "$CO_ME" > "$CO_LOCK/owner.tmp" && mv "$CO_LOCK/owner.tmp" "$CO_LOCK/owner"
  [ "$waited" = 0 ] || echo "checkout lock: $ROOT is free after ${waited}s; going on"
}
co_unlock() {  # only our own lock, never one taken over from us
  [ -n "$CO_ME" ] && [ "$(cat "$CO_LOCK/owner" 2>/dev/null)" = "$CO_ME" ] && rm -rf "$CO_LOCK"
  CO_ME=""
}
co_lock
trap 'co_unlock' EXIT
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "worktree not clean: commit or stash first"; exit 1; }
ORIG_REF=$(git symbolic-ref -q --short HEAD || git rev-parse HEAD)
[ -x scripts/disk-preflight.sh ] && { scripts/disk-preflight.sh || exit 1; }
# --shard: the shard tool next to this script when it runs from a checkout, else origin/goat2's (the desk runs
# bash <(git show origin/goat2:scripts/lane-merge.sh)); copied once, before any checkout changes the worktree.
SHARD_TMP=""; SHARD_TOOL=""
if [ -n "$SHARD" ]; then
  SHARD_TMP=$(mktemp -d "${TMPDIR:-/tmp}/goat2-shard-tool.XXXXXX") || exit 1
  here="$(dirname "${BASH_SOURCE[0]}")/lib"
  if [ -f "$here/shard_gate.py" ]; then cp "$here/shard_gate.py" "$here/shard-weights.json" "$SHARD_TMP/" 2>/dev/null
  else
    git fetch -q origin goat2 && git show origin/goat2:scripts/lib/shard_gate.py > "$SHARD_TMP/shard_gate.py" 2>/dev/null &&
      { git show origin/goat2:scripts/lib/shard-weights.json > "$SHARD_TMP/shard-weights.json" 2>/dev/null || true; } ||
      { echo "--shard: scripts/lib/shard_gate.py is not on origin/goat2; run lane-merge.sh from a checkout that has it"; rm -rf "$SHARD_TMP"; exit 2; }
  fi
  [ -f "$SHARD_TMP/shard_gate.py" ] || { echo "--shard: scripts/lib/shard_gate.py missing next to this script"; rm -rf "$SHARD_TMP"; exit 2; }
  SHARD_TOOL="$SHARD_TMP/shard_gate.py"
  echo "sharded long stage: hosts '$SHARD' (this machine always takes part)"
fi

L=/tmp/goat2-merge.lock; [ -n "${GOAT2_MERGE_DRY:-}" ] && L=/tmp/goat2-merge-dry.lock
RL=refs/locks/goat2-merge; [ -n "$DRY" ] && RL=refs/locks/goat2-merge-dry
RLV=""
# The shared manifests fall in two classes (Desk B 2026-12-05): the fast path is refused only when both sides touch
# the same class. The Node manifests that Rust tests read count in both: pnpm-lock.yaml, pnpm-workspace.yaml and the
# helpers' package.json (goat2-engine-sdk tests/support and goat2-host tests/forge_helper run a filtered frozen pnpm
# install from them; goat2-contracts tests/generated.rs checks the workspace file; goat2-host-service packs the
# helpers), and packages/secret-redaction/package.json (goat2-secret-redaction asserts its name). Any other
# package.json moving during a Rust train (or the reverse) changes nothing the other side
# builds or tests, and the post-push compile check (cargo check + pnpm -r typecheck) still runs after a fast path.
RUST_MANIFEST='^(Cargo\.toml|Cargo\.lock|rust-toolchain\.toml|[^/]+/[^/]+/Cargo\.toml|pnpm-lock\.yaml|pnpm-workspace\.yaml|apps/[^/]+-helper/package\.json|packages/secret-redaction/package\.json)$'
NODE_MANIFEST='^(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|[^/]+/[^/]+/package\.json)$'

# Paths no Rust build or test reads (crates include files from pen/, scripts/, packages/secret-redaction/,
# apps/server/, run apps/*-helper and embed their own *.md, so none of those are here). A goat2 move inside these
# keeps a cargo pass valid. From scripts/ only data no crate reads (checked with rg over crates/): the v1 lift lists
# and their checker, the Paper board parts and renderer.
# The TS packages, the desktop app (src, Electron scripts, the Swift helpers it builds), the bundled skill, the
# workflows and the root *.md files were checked the same way (owner 2026-12-05: TS-only and docs-only goat2 moves must
# not restart Rust tests); crates mention some of them only in comments.
RUST_FREE='^(apps/web/|apps/mobile/|apps/desktop/|packages/v1/|packages/agent-cursor/|packages/bot-face/|packages/provider-icons/|packages/runtime-stamp/|packages/usage-model/|packages/goat2-client/|packages/contracts/|\.agents/skills/|\.github/|[^/]+\.md$|docs/|design/|scripts/v1-lift\.d/|scripts/v1-lift\.py$|scripts/paper/|scripts/paper-parts\.d/|scripts/paper-parts\.py$)'
NO_CARGO=""; CARGO_BASE=""; CHECK_ONLY=""; CHEAP_ONLY=${PRECHECK:+1}
# Resumable desk rounds (owner 2026-12-05: a round never starts over for what does not invalidate what passed). With
# --batch, every stage that passes is recorded on this machine under GOAT2_MERGE_CACHE_DIR, keyed by what it read:
# the compile and clippy stages by rust_key (the hash of every path outside RUST_FREE), the cheap stage by the tree
# and base trees, the long tests per test binary (--shard, scripts/lib/shard_gate.py) or as a whole (serial) by
# rust_key and the crates. A rerun of the same train (say, with one more GOAT2_MERGE_SKIP_TESTS entry) or a re-gate
# after goat2 moved only in RUST_FREE paths reruns only what those inputs changed. GOAT2_MERGE_NO_CACHE=1 turns it off.
CACHE_DIR=${GOAT2_MERGE_CACHE_DIR:-$HOME/.cache/goat2/gate-cache}
CACHE_ON=""; [ -n "$BATCH" ] && [ -z "${GOAT2_MERGE_NO_CACHE:-}" ] && CACHE_ON=1
[ -n "$CACHE_ON" ] && [ -d "$CACHE_DIR" ] && find "$CACHE_DIR" -type f -mtime +7 -delete 2>/dev/null
rust_key() {  # hash of HEAD's paths outside RUST_FREE (blob ids and names): the same key means the same Rust inputs
  git ls-tree -r -z HEAD | RF="$RUST_FREE" python3 -c '
import hashlib, os, re, sys
rx = re.compile(os.environ["RF"]); h = hashlib.sha256()
for ent in sys.stdin.buffer.read().split(b"\0"):
    if not ent:
        continue
    meta, path = ent.split(b"\t", 1)
    if not rx.match(path.decode("utf-8", "surrogateescape")):
        h.update(meta.split()[2] + b" " + path + b"\n")
print(h.hexdigest()[:24])'
}
skips_now() { local t; for t in $WAIVED; do echo "$t"; done | sort -u; }
# stage_cached <stage> <key>: the stage passed before on these inputs with a skip list that today's list contains
# (skipping more tests never turns a pass red).
stage_cached() {
  [ -n "$CACHE_ON" ] && [ -n "$2" ] && [ -f "$CACHE_DIR/stage-$1-$2" ] || return 1
  [ -z "$(comm -23 <(sort -u "$CACHE_DIR/stage-$1-$2") <(skips_now))" ]
}
# stage_pass <stage> <key> [any]: record a pass; "any" for a stage the skip list does not reach (compile, clippy).
# Written to a temporary file in the same folder and renamed: a stop or a failed write never leaves a marker.
stage_pass() {
  [ -n "$CACHE_ON" ] && [ -n "$2" ] && mkdir -p "$CACHE_DIR" 2>/dev/null || return 0
  local f="$CACHE_DIR/stage-$1-$2" tmp="$CACHE_DIR/.stage-$1-$2.$$"
  if [ "${3:-}" = any ]; then : > "$tmp"; else skips_now > "$tmp"; fi && mv -f "$tmp" "$f" 2>/dev/null || rm -f "$tmp"
  return 0
}
FOREIGN=""   # set when something outside this run moved HEAD: the checkout is then left exactly as found
back() { [ -n "$FOREIGN" ] && return 0; git checkout -q "$ORIG_REF" 2>/dev/null || true; }
# The gate's background child (the --shard run). GATE_CHILD is a plain variable of the gate subshell, never `local`:
# when SIGINT interrupts the `wait` builtin, bash (3.2 and 5) unwinds the function frames before the subshell's EXIT
# trap runs, so a trap reading a local died with "shard_pid: unbound variable", left the shard run (which ignores
# SIGINT, as every background job of a script does) running, and returned 129 to a main script that took it for a red
# gate (mac-studio 2026-12-07). Now INT/TERM reap the child and exit 130/143, and the main script's traps end the run.
GATE_CHILD=""
reap_gate_child() { [ -n "${GATE_CHILD:-}" ] || return 0; kill -TERM "$GATE_CHILD" 2>/dev/null; wait "$GATE_CHILD" 2>/dev/null; GATE_CHILD=""; }
gate_child_start() {  # gate_child_start <command...>: runs it in the background as the gate's child
  "$@" & GATE_CHILD=$!
  trap 'reap_gate_child' EXIT; trap 'reap_gate_child; exit 130' INT; trap 'reap_gate_child; exit 143' TERM
}
gate_child_wait() { local r=0; wait "$GATE_CHILD" || r=$?; GATE_CHILD=""; return "$r"; }
markers() { git grep -n -E '^(<<<<<<<|\|\|\|\|\|\|\||=======|>>>>>>>)( |$)' -- . ':!design' && return 1; return 0; }
# pen/ (Pen 2, Go, own go.mod): gofmt + vet + test, only when the candidate changes pen/ (R-D, ~40 s).
pen_gate() {
  grep -q '^pen/' <<<"$(git diff --name-only "${BASE:-HEAD~1}" HEAD)" || return 0
  command -v go >/dev/null || { echo "pen/ changed but go is not installed on this machine"; return 1; }
  ( cd pen && [ -z "$(gofmt -l .)" ] && go vet ./... && go test ./... ) || return 1
  # The phone's Pen client (owner 2026-11-30, PRD part9/stack §5) must build for both phones: gomobile binds pen/mobile;
  # until gomobile is on every gate machine, a cross-build of the package stands in for it.
  ( cd pen && GOOS=android GOARCH=arm64 go build ./mobile && GOOS=ios GOARCH=arm64 go build ./mobile ) ||
    { echo "pen/mobile does not build for android/arm64 or ios/arm64"; return 1; }
}
# apps/mobile (Part 9, Expo/RN, v1 toolchain package-local) and packages/v1/* (the v1 closure only mobile imports):
# pnpm -r typecheck below already covers them; this adds the mobile unit tests (vite-plus, ~1 min) when the
# candidate changes them or the shared pnpm manifests (M-0, 2026-11-30). Native iOS/Android builds stay in
# the mobile lanes and EAS, not here.
# apps/mobile/modules/goat-pen/go (M-A, the phone's Pen + WebSocket bridge, its own go.mod over pen/mobile):
# gofmt + vet + test when it changes. Capped like the other mobile runs (owner 2026-11-30, macbookpro2 load).
goat_pen_gate() {
  grep -q '^apps/mobile/modules/goat-pen/go/' <<<"$(git diff --name-only "${BASE:-HEAD~1}" HEAD)" || return 0
  command -v go >/dev/null || { echo "apps/mobile/modules/goat-pen/go changed but go is not installed on this machine"; return 1; }
  ( cd apps/mobile/modules/goat-pen/go && [ -z "$(gofmt -l .)" ] && go vet ./... && go test -p 4 -parallel 4 ./... )
}
mobile_gate() {
  # Inputs the mobile tests read besides the two trees (pen-cc-01 r1 finding 5): node-runtime.ts (vitest globalSetup) and
  # the other scripts/lib helpers, root package.json (engines.node), the tsconfig bases, license and brand inputs.
  grep -Eq '^(apps/mobile/|packages/v1/|packages/goat2-client/|pnpm-lock\.yaml|pnpm-workspace\.yaml|patches/|scripts/lib/|package\.json$|tsconfig\.base\.json$|packages/tsconfig\.base\.json$|third-party-licenses|assets/(dev|nightly|prod)/)' <<<"$(git diff --name-only "${BASE:-HEAD~1}" HEAD)" || return 0
  [ -d apps/mobile ] || return 0
  # @goat2/client (packages/goat2-client) is shared by the phone and the web; its own suite takes about a second.
  pnpm --filter @goat2/client test && pnpm --filter @goat/mobile test --maxWorkers=6
}
# The lifted v1 files must stay GOAT 1's bytes at V1_REF or their recorded adaptation (scripts/v1-lift.py --check, CI
# Repo Hygiene "v1 lift check"). 475aaf1945c landed a change to a lifted file because this gate did not run it. Runs
# when the candidate changes the lifted tree, the seam, the lift lists or a workspace package the lift uses in place
# (packages/v1/contracts, shared, provider-*, source-control-*); GOAT 1 comes from ~/Developer/goat (the
# script's default) or, when that lacks V1_REF, from this repository after fetching the pinned commit as CI does.
# Returns 2 when GOAT 1 at V1_REF is on neither: the machine cannot run the check, which is not a squash's fault.
v1_lift_gate() {
  [ -f scripts/v1-lift.py ] || return 0
  grep -Eq '^(apps/web/src/v1/|scripts/v1-lift|packages/v1/(contracts/|shared/|provider-|source-control-))' <<<"$(git diff --name-only "${BASE:-HEAD~1}" HEAD)" || return 0
  local ref full tried src="${GOAT_V1_LIFT_SOURCE:-$HOME/Developer/goat}"
  tried="$src"
  ref="$(sed -n 's/^V1_REF = "\([0-9a-f]*\)"$/\1/p' scripts/v1-lift.py)"
  if ! git -C "$src" cat-file -e "$ref^{commit}" 2>/dev/null; then
    full="$(sed -n 's/^ *V1_LIFT_REF_FULL: *\([0-9a-f]*\)$/\1/p' .github/workflows/ci.yml | head -1)"
    src="$(git rev-parse --show-toplevel)"
    git cat-file -e "$ref^{commit}" 2>/dev/null || { [ -n "$full" ] && git fetch -q --no-tags --depth=1 origin "$full"; } ||
      { echo "v1 lift check: GOAT 1 at $ref is neither in $tried nor fetchable from origin; set GOAT_V1_LIFT_SOURCE to a GOAT 1 checkout that has it"; return 2; }
  fi
  GOAT_V1_LIFT_SOURCE="$src" python3 scripts/v1-lift.py --check
}
# goat2-contracts generates the wire fixtures and TS bindings; its tests (generated drift, roundtrip, fixture
# inventory) fail when two squashes that are each fine meet (train 29: a fixture inventory missing identity_read).
# Needed when goat2-contracts, its generated package, a root manifest or any workspace crate that depends on it
# (directly or through another crate) changed. $1 = changed paths. If cargo metadata or the scan fails, the answer is
# "needed": the contracts test then runs (and reports a broken cargo itself) instead of being skipped silently.
contracts_affected() {
  [ -f crates/goat2-contracts/Cargo.toml ] || return 1
  grep -Eq '^(crates/goat2-contracts/|packages/contracts-rs/|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|\.cargo/)' <<<"$1" && return 0
  local verdict
  verdict=$(cargo metadata --format-version 1 --no-deps | CHANGED="$1" python3 -c '
import json, os, sys
meta = json.load(sys.stdin); root = meta["workspace_root"]
pk = {p["name"]: p for p in meta["packages"]}
if "goat2-contracts" not in pk: print("no"); sys.exit(0)
users = {"goat2-contracts"}; grew = True
while grew:
    grew = False
    for n, p in pk.items():
        if n not in users and any(d.get("name") in users for d in p.get("dependencies", [])):
            users.add(n); grew = True
dirs = [os.path.relpath(os.path.dirname(pk[n]["manifest_path"]), root) for n in users]
changed = [c for c in os.environ["CHANGED"].split("\n") if c]
print("yes" if any(c == d or c.startswith(d + "/") for c in changed for d in dirs) else "no")
')
  [ "$verdict" = no ] && return 1
  [ "$verdict" = yes ] || echo "contracts scan failed (cargo metadata or python): running the contracts test anyway"
  return 0
}
# The cheap combined checks (owner 2026-12-05): seconds to a few minutes, run right after the compile and before
# clippy and the long cargo test, so a failure that only shows when branches combine is found in minutes, not after
# a 50-minute test run. $1 = Rust mode after the no-cargo decision, $2 = scope mode, $3 = changed paths.
cheap_stage() {
  echo "cheap combined checks (before clippy and the long tests)"
  case "$1" in FULL | SHARED | SCOPED)
    if contracts_affected "$3"; then
      cargo test -p goat2-contracts ${SKIPARGS[@]+"${SKIPARGS[@]}"} || { echo "cheap check red: cargo test -p goat2-contracts"; return 1; }
    fi ;;
  esac
  # crates/goat2-contracts generates the TS contracts, so a contracts change typechecks the TS side too.
  if grep -Eq '^(apps/|packages/|crates/goat2-contracts/|package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|tsconfig)' <<<"$3" || [ "$2" = FULL ]; then
    pnpm -r typecheck || { echo "cheap check red: pnpm -r typecheck"; return 1; }
  fi
  local squash
  for squash in $(git rev-list --reverse "${BASE:-HEAD~1}..HEAD"); do
    node scripts/check-discipline.ts "${squash}^1" "$squash" || { echo "cheap check red: discipline on $squash"; return 1; }
  done
  pnpm check:ratchets || { echo "cheap check red: pnpm check:ratchets"; return 1; }
  local v=0; v1_lift_gate || v=$?
  [ "$v" = 2 ] && { echo "cheap check could not run on this machine: v1 lift check"; return 2; }
  [ "$v" = 0 ] || { echo "cheap check red: v1 lift check"; return 1; }
  markers || { echo "cheap check red: conflict markers"; return 1; }
}
# Smart scope (owner 2026-12-01, Option A, docs/lanes/PART1.md): prints "<MODE> <crates...>".
#   FULL   --full-tests / GOAT2_MERGE_FULL=1: whole workspace (fmt, clippy, cargo test --workspace).
#   SHARED root Cargo.toml/Cargo.lock/rust-toolchain.toml/.cargo or an unowned crates/ path: cargo check of the
#          workspace, plus tests of any touched crates.
#   SCOPED touched crates only (dependents are compile-checked by cargo check --workspace, not tested).
#   NONE   no Rust change: no cargo.
# The coordinator's periodic full batches (lidge + mac-studio) catch what the scoped tests miss.
rust_scope() {
  local changed crates; changed=$(git diff --name-only "${BASE:-HEAD~1}" HEAD)
  if [ -n "$FULL" ]; then echo FULL; return; fi
  crates=$(cargo metadata --format-version 1 --no-deps | CHANGED="$changed" python3 -c '
import json, os, sys
meta = json.load(sys.stdin); root = meta["workspace_root"]
pk = {p["name"]: os.path.relpath(os.path.dirname(p["manifest_path"]), root) for p in meta["packages"]}
changed = [c for c in os.environ["CHANGED"].split("\n") if c]
hit = set()
unowned = False
for c in changed:
    owned = False
    for n, d in pk.items():
        if c == d or c.startswith(d + "/"): hit.add(n); owned = True
    if c.startswith("apps/engine-helper/") and "goat2-engine-sdk" in pk: hit.add("goat2-engine-sdk")
    if c.startswith("packages/contracts-rs/") and "goat2-contracts" in pk: hit.add("goat2-contracts")
    if c.startswith("crates/") and not owned: unowned = True
# PART_HOT split (2026-12-03): the goat2-host-* crates hold code moved out of goat2-host and goat2-host re-exports
# them, so a change in one also tests goat2-host (and so parity, below) until Wave 2 is done.
if any(n.startswith("goat2-host-") for n in hit) and "goat2-host" in pk: hit.add("goat2-host")
# goat2-parity drives the built goat2-host binary over the wire (no cargo dependency), so anything goat2-host
# changes can break it without a compile error: add it whenever goat2-host is touched (owner 2026-11-30, b99b3a1).
if "goat2-host" in hit and "goat2-parity" in pk: hit.add("goat2-parity")
print(("+" if unowned else "") + " ".join(sorted(hit)))
') || return 1
  if [ "${crates#+}" != "$crates" ] || grep -Eq '^(Cargo\.toml|Cargo\.lock|rust-toolchain\.toml|\.cargo/)' <<<"$changed"; then
    echo "SHARED ${crates#+}"
  elif [ -n "$crates" ]; then echo "SCOPED $crates"
  else echo NONE; fi
}
# Memory budget for the gate's cargo (P1 backlog 2026-12-03: four host-test OOM kills, N9/N8/N4/N5, on 48 and 64 GB
# Macs). cargo builds one job per core and every test binary runs one test thread per core unless told otherwise, and
# goat2-host's tests start hosts, stores and fake engines per test. The gate builds with one job per
# GOAT2_MERGE_GB_PER_JOB (4) GB of RAM, at most one per core, and runs RUST_TEST_THREADS=4, the setting every Dev and
# train gate already uses (AGENTS.md "Tests with a fake child", PART_HOT section 5). The caller's CARGO_BUILD_JOBS and
# RUST_TEST_THREADS are replaced; GOAT2_MERGE_JOBS / GOAT2_MERGE_TEST_THREADS set the budget by hand.
gate_budget() {
  local cores mem_gb jobs threads per=${GOAT2_MERGE_GB_PER_JOB:-4}
  [[ "$per" =~ ^[1-9][0-9]*$ ]] || { echo "gate budget: GOAT2_MERGE_GB_PER_JOB must be a positive integer"; return 1; }
  cores=$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
  if [ -r /proc/meminfo ]; then mem_gb=$(awk '/^MemTotal:/ { print int($2 / 1048576) }' /proc/meminfo)
  else mem_gb=$(( $(sysctl -n hw.memsize 2>/dev/null || echo 17179869184) / 1073741824 )); fi
  jobs=$(( mem_gb / per ))
  [ "$jobs" -gt "$cores" ] && jobs=$cores
  [ "$jobs" -lt 1 ] && jobs=1
  threads=4; [ "$cores" -lt 4 ] && threads=$cores
  jobs=${GOAT2_MERGE_JOBS:-$jobs}; threads=${GOAT2_MERGE_TEST_THREADS:-$threads}
  [[ "$jobs" =~ ^[1-9][0-9]*$ && "$threads" =~ ^[1-9][0-9]*$ ]] ||
    { echo "gate budget: GOAT2_MERGE_JOBS / GOAT2_MERGE_TEST_THREADS must be positive integers"; return 1; }
  export CARGO_BUILD_JOBS=$jobs RUST_TEST_THREADS=$threads
  echo "gate budget: CARGO_BUILD_JOBS=$jobs RUST_TEST_THREADS=$threads ($cores cores, $mem_gb GB RAM)"
}
gates() {
  if [ -n "$SKIP" ]; then
    echo "(gates skipped: GOAT2_MERGE_SKIP_GATES)"
    # GOAT2_MERGE_TEST_GATE_HOOK (fixture tests only): a command run as the gate's background child, held and reaped
    # like the --shard run, so a test can keep a landing inside its gate, interrupt it there or move HEAD under it.
    if [ -n "${GOAT2_MERGE_TEST_GATE_HOOK:-}" ]; then
      ( gate_child_start bash -c "$GOAT2_MERGE_TEST_GATE_HOOK"; gate_child_wait ) || return
    fi
    markers; return
  fi
  (
  scrub_self_hosting_env
  local scope mode crates pkgs=() changed
  changed=$(git diff --name-only "${BASE:-HEAD~1}" HEAD)
  scope=$(rust_scope) || return 1
  mode=${scope%% *}; crates=""; [ "$mode" = "$scope" ] || crates=${scope#* }
  # goat2 moved only in paths no Rust build or test reads (RUST_FREE) since cargo passed on CARGO_BASE: the Rust
  # inputs of this tip are byte-identical to the ones that passed, so cargo is not run again (owner 2026-12-04).
  local scope_mode=$mode
  if [ -n "$NO_CARGO" ] && [ "$mode" != NONE ]; then
    echo "gate scope: $mode, cargo skipped (goat2 moved only in TS/docs paths since cargo passed on ${CARGO_BASE:0:11})"
    mode=HELD
  fi
  pnpm install --frozen-lockfile >/dev/null || return 1
  case "$mode" in FULL | SHARED | SCOPED) gate_budget || return 1 ;; esac
  if [ "$mode" = FULL ]; then echo "gate scope: whole workspace"
  elif [ "$mode" = SHARED ] || [ "$mode" = SCOPED ]; then echo "gate scope: $mode (workspace compile check; tests for: ${crates:-no crate})"
  elif [ "$mode" != HELD ]; then echo "gate scope: no Rust crate touched (cargo skipped)"; fi
  # Resume keys (CACHE_ON): rk = Rust inputs, ck = this tree on this base (the cheap stage reads TS and the changed
  # paths), lk = Rust inputs + the crates whose clippy and tests the gate runs.
  local rk="" ck="" lk="" cache_args=()
  if [ -n "$CACHE_ON" ]; then
    rk=$(rust_key) || rk=""
    # the v1 lift check reads the pinned GOAT 1 commit (V1_REF) from a checkout outside this repository: whether that
    # checkout has it, and its tree, are part of the key
    local v1src="${GOAT_V1_LIFT_SOURCE:-$HOME/Developer/goat}" v1ref
    v1ref=$(sed -n 's/^V1_REF = "\([0-9a-f]*\)"$/\1/p' scripts/v1-lift.py 2>/dev/null)
    ck=$(printf '%s %s %s %s %s %s\n' "$(git rev-parse 'HEAD^{tree}')" "$(git rev-parse "${BASE:-HEAD~1}^{tree}")" "$mode" "$scope_mode" \
      "$v1src" "$(git -C "$v1src" rev-parse -q --verify "${v1ref:-none}^{tree}" 2>/dev/null || echo none)" | git hash-object --stdin)
    [ -n "$rk" ] && lk=$(printf '%s %s %s\n' "$rk" "$mode" "$crates" | git hash-object --stdin) && cache_args=(--cache-dir "$CACHE_DIR" --cache-key "$rk")
  fi
  # --shard: stage 3's tests run through scripts/lib/shard_gate.py. It starts now, so the shard hosts build and run
  # test binaries while this machine is in stages 1-2 and clippy; this machine's own slots start after clippy (the go
  # file). A red stage before that, or an interrupt, stops it (gate_child_start's traps reap it and every worker).
  local shard_dir="" shard_sel=()
  if [ -n "$SHARD" ] && [ -z "$CHECK_ONLY$CHEAP_ONLY" ]; then
    if [ "$mode" = FULL ]; then shard_sel=(--workspace)
    elif { [ "$mode" = SHARED ] || [ "$mode" = SCOPED ]; } && [ -n "$crates" ]; then
      for c in $crates; do shard_sel+=(--crate "$c"); done
    fi
  fi
  if [ "${#shard_sel[@]}" -gt 0 ]; then
    shard_dir="/tmp/goat2-shard-$(git rev-parse --short=12 HEAD)"
    rm -rf "$shard_dir" && mkdir -p "$shard_dir" || return 6
    gate_child_start python3 "$SHARD_TOOL" run --sha "$(git rev-parse HEAD)" --root "$PWD" --hosts "$SHARD" --out "$shard_dir" \
      --go-file "$shard_dir/go" "${shard_sel[@]}" ${cache_args[@]+"${cache_args[@]}"} -- ${SKIPARGS[@]+"${SKIPARGS[@]:1}"} > "$shard_dir/run.log" 2>&1
    echo "shard: long stage across '$SHARD' starts now (live log: $shard_dir/run.log)"
  fi
  # Stage 1, compile: a squash that does not build fails here in minutes (exit 3), and the bisect then compiles only.
  case "$mode" in FULL | SHARED | SCOPED)
    if stage_cached compile "$rk"; then echo "compile: passed before on the same Rust inputs (key ${rk:0:12}): skipped"
    else cargo fmt --check && cargo check --workspace --all-targets --locked || return 3; stage_pass compile "$rk" any; fi ;;
  esac
  [ -n "$CHECK_ONLY" ] && return 0
  # Stage 2, the cheap combined checks (exit 4: the bisect and the train precheck run stages 1-2 only; exit 6: this
  # machine could not run one of them, which blames no squash).
  if stage_cached cheap "$ck"; then echo "cheap combined checks: passed before on this tree and base: skipped"
  else
    local cs=0; cheap_stage "$mode" "$scope_mode" "$changed" || cs=$?
    [ "$cs" = 2 ] && return 6
    [ "$cs" = 0 ] || return 4
    stage_pass cheap "$ck"
  fi
  [ -n "$CHEAP_ONLY" ] && return 0
  clippy() {  # clippy <cargo selection...>: once per Rust inputs and crates
    if stage_cached clippy "$lk"; then echo "clippy: passed before on the same Rust inputs (key ${rk:0:12}): skipped"; return 0; fi
    cargo clippy "$@" --all-targets -- -D warnings || return 1
    stage_pass clippy "$lk" any
  }
  # Stage 3, clippy and the long tests; then the Pen and mobile gates (exit 1).
  if [ -n "$GATE_CHILD" ]; then
    if [ "$mode" = FULL ]; then clippy --workspace || return 1
    else
      for c in $crates; do pkgs+=(-p "$c"); done
      clippy "${pkgs[@]}" || return 1
    fi
    : > "$shard_dir/go"
    local sr=0; gate_child_wait || sr=$?
    cat "$shard_dir/run.log"
    # 1 = a red test binary (or the test binaries do not build here); 6 = this machine could not run the stage.
    [ "$sr" = 0 ] || { [ "$sr" = 6 ] && return 6; return 1; }
  elif [ "$mode" = FULL ]; then
    clippy --workspace || return 1
    if stage_cached tests "$lk"; then echo "long tests: passed before on the same Rust inputs (key ${rk:0:12}): skipped"
    else cargo test --workspace ${SKIPARGS[@]+"${SKIPARGS[@]}"} || return 1; stage_pass tests "$lk"; fi
  elif { [ "$mode" = SHARED ] || [ "$mode" = SCOPED ]; } && [ -n "$crates" ]; then
      for c in $crates; do pkgs+=(-p "$c"); done
      # goat2-host's screen supervisor tests spawn target/debug/goat2-screen-cell (another crate's binary), which a
      # scoped `cargo test -p goat2-host` does not build; build it first (owner 2026-11-30, P2-B gate failure).
      case " $crates " in *" goat2-host "*) cargo build -q -p goat2-screen-cell || return 1 ;; esac
      # goat2-parity's runner tests spawn target/debug/goat2-host and refuse to run without it (goat2_runner.rs), which a
      # scoped `cargo test -p goat2-parity` does not build; build it first (lane D 2026-12-01, R-G merge gate failure).
      case " $crates " in *" goat2-parity "*) cargo build -q -p goat2-host --bins || return 1 ;; esac
      clippy "${pkgs[@]}" || return 1
      if stage_cached tests "$lk"; then echo "long tests: passed before on the same Rust inputs (key ${rk:0:12}): skipped"
      else cargo test "${pkgs[@]}" ${SKIPARGS[@]+"${SKIPARGS[@]}"} || return 1; stage_pass tests "$lk"; fi
  fi
  pen_gate && goat_pen_gate && mobile_gate
  )
}
lock() {
  until mkdir "$L" 2>/dev/null; do sleep 3; done; echo "$ME" > "$L/owner"
  git fetch -q origin goat2
  RLV=$(git commit-tree "$(git rev-parse 'origin/goat2^{tree}')" -m "goat2-merge-lock owner=$ME at=$(date +%s)")
  until git push -q --force-with-lease="$RL:" origin "$RLV:$RL" 2>/dev/null; do
    OLD=$(git ls-remote origin "$RL" | cut -f1)
    if [ -n "$OLD" ] && git fetch -q origin "$RL" 2>/dev/null \
       && [ $(( $(date +%s) - $(git log -1 --format=%ct FETCH_HEAD) )) -gt 3600 ]; then
      git push -q --force-with-lease="$RL:$OLD" origin "$RLV:$RL" 2>/dev/null && break
    fi
    sleep 5
  done
  git fetch -q origin goat2   # the wait above can take minutes: read goat2 AFTER holding the lock (P3-D/E2 report)
}
release() {
  [ -n "$RLV" ] && git push -q --force-with-lease="$RL:$RLV" origin ":$RL" 2>/dev/null
  RLV=""
  if [ "$(cat "$L/owner" 2>/dev/null)" = "$ME" ]; then rm -rf "$L"; fi
}
# Desk A (--publish-candidate <name>): the tip this round gates, as refs/goat2-candidates/<name> on origin, so Desk B
# can gate its next train on top of it. Replaced by the next round, withdrawn when a round ends; never goat2.
PUB_REF=""; PUBLISHED=""
if [ -n "$PUBLISH" ]; then PUB_REF="refs/goat2-candidates/$PUBLISH"; [ -n "$DRY" ] && PUB_REF="$PUB_REF-dry"; fi
publish_cand() {
  [ -n "$PUB_REF" ] || return 0
  if git push -q --force origin "$CAND:$PUB_REF" 2>/dev/null; then
    PUBLISHED=$CAND; echo "candidate published: $PUB_REF = ${CAND:0:11}"
  else echo "note: could not publish $PUB_REF; Desk B cannot pre-gate on this round"; fi
}
unpublish_cand() {
  [ -n "$PUBLISHED" ] || return 0
  if git push -q --force-with-lease="$PUB_REF:$PUBLISHED" origin ":$PUB_REF" 2>/dev/null; then
    echo "candidate withdrawn: $PUB_REF"; PUBLISHED=""
  elif [ "${1:-}" = final ]; then
    echo "WARNING: could not withdraw $PUB_REF: if 'git ls-remote origin $PUB_REF' still shows $PUBLISHED, delete it with that lease (git push --force-with-lease=$PUB_REF:$PUBLISHED origin :$PUB_REF); if it shows another sha, another round owns it now, leave it"
    PUBLISHED=""
  else
    echo "note: could not withdraw $PUB_REF now; retrying when the script exits"   # PUBLISHED kept for the EXIT retry
  fi
}
# Desk B (--on-candidate): the gated result counts only if goat2 becomes exactly the candidate it was gated on.
discard() {
  echo "DISCARDED: $1. The train gated on candidate ${CAND_TIP:0:11} is dropped; nothing was pushed. Rerun it as a normal --batch train on the current goat2."
  exit 5
}
# Wait while the candidate is still in flight; return when origin/goat2 equals it, discard (exit 5) otherwise. The
# ref is read before goat2: Desk A pushes goat2 before it withdraws the ref, so a withdrawn ref plus an old goat2
# means Desk A's round ended without landing this candidate.
cand_wait() {
  local waited=0 now ref_now limit=${GOAT2_MERGE_CANDIDATE_WAIT:-5400} poll=${GOAT2_MERGE_CANDIDATE_POLL:-30}
  [[ "$limit" =~ ^[0-9]+$ && "$poll" =~ ^[1-9][0-9]*$ ]] ||
    discard "GOAT2_MERGE_CANDIDATE_WAIT / GOAT2_MERGE_CANDIDATE_POLL must be whole seconds"
  while :; do
    ref_now=""; [ -n "$CAND_REF" ] && ref_now=$(git ls-remote origin "$CAND_REF" | cut -f1)
    git fetch -q origin goat2 || discard "could not fetch goat2"
    now=$(git rev-parse origin/goat2)
    [ "$now" = "$CAND_TIP" ] && return 0
    git merge-base --is-ancestor "$now" "$CAND_TIP" ||
      discard "goat2 moved to ${now:0:11}, which is not the candidate (Desk A landed something else or another push came first)"
    if [ -n "$CAND_REF" ] && [ "$ref_now" != "$CAND_TIP" ]; then
      if [ -n "$ref_now" ]; then discard "$CAND_REF now names ${ref_now:0:11}: Desk A replaced the candidate (a new round) and goat2 is still ${now:0:11}"
      else discard "$CAND_REF was withdrawn and goat2 is still ${now:0:11}: Desk A's round ended without landing the candidate"; fi
    fi
    [ "$waited" -ge "$limit" ] && discard "waited ${waited}s and goat2 is still ${now:0:11}, behind the candidate"
    [ "$waited" = 0 ] && echo "gate green on the candidate; waiting for Desk A to land ${CAND_TIP:0:11} (goat2 is ${now:0:11}; up to ${limit}s, no lock held)"
    sleep "$poll"; waited=$((waited + poll))
  done
}
# The checkout lock goes last: it covers putting the checkout back.
trap 'release; unpublish_cand final; back; [ -n "$SHARD_TMP" ] && rm -rf "$SHARD_TMP"; co_unlock' EXIT
push_goat2() { if [ -n "$DRY" ]; then git push --dry-run origin HEAD:goat2; else git push -q origin HEAD:goat2; fi; }

WAIVER=""
[ -n "$WAIVED" ] && WAIVER="

Owner test waiver: skipped $WAIVED"
MSGS=()
if [ -z "$BATCH" ]; then
git fetch -q origin goat2 "$BR" || { echo "fetch failed (is $BR pushed?)"; exit 1; }
HEAD_SHA=$(git rev-parse "origin/$BR")
MSG="$BR: $WHAT (squash of $BR@${HEAD_SHA:0:11})$WAIVER"
SRCS=("origin/$BR"); SQBR=("$BR"); MSGS=("$MSG")
else
  git fetch -q origin goat2 "${SQBR[@]}" || { echo "fetch failed (are ${SQBR[*]} pushed?)"; exit 1; }
  for i in "${!SPECS[@]}"; do
    b=${SQBR[$i]}; s=${SPECS[$i]##*@}
    full=$(git rev-parse -q --verify "$s^{commit}") && git merge-base --is-ancestor "$full" "origin/$b" ||
      { echo "${SPECS[$i]}: $s is not a commit on origin/$b (approve and name a pushed sha)"; exit 1; }
    [ "$full" = "$(git rev-parse "origin/$b")" ] ||
      echo "note: origin/$b moved past the approved ${full:0:11}; the train squashes ${full:0:11}"
    SRCS+=("$full"); MSGS+=("$b: ${WHATS[$i]} (squash of $b@${full:0:11})$WAIVER")
  done
fi
# --on-candidate: resolve Desk A's in-flight tip (a published ref name, or a commit sha) and check it is still ahead
# of goat2; otherwise there is nothing to pre-gate on (exit 5, like a discard: run a normal train).
CAND_REF=""; CAND_TIP=""
if [ -n "$ON_CAND_SET" ]; then
  if [[ "$ON_CAND" =~ ^[0-9a-f]{7,40}$ ]]; then
    CAND_TIP=$(git rev-parse -q --verify "$ON_CAND^{commit}" 2>/dev/null) ||
      { git fetch -q origin "$ON_CAND" 2>/dev/null && CAND_TIP=$(git rev-parse -q --verify "$ON_CAND^{commit}" 2>/dev/null); } ||
      discard "candidate $ON_CAND is not a commit here or on origin"
  else
    CAND_REF="refs/goat2-candidates/$ON_CAND"; [ -n "$DRY" ] && CAND_REF="$CAND_REF-dry"
    git fetch -q origin "$CAND_REF" 2>/dev/null && CAND_TIP=$(git rev-parse FETCH_HEAD) ||
      discard "origin has no $CAND_REF: no round in flight to pre-gate on"
  fi
  git fetch -q origin goat2 || exit 1
  git merge-base --is-ancestor origin/goat2 "$CAND_TIP" ||
    discard "candidate ${CAND_TIP:0:11} is not ahead of goat2 $(git rev-parse --short=11 origin/goat2) (stale: Desk A's round already ended)"
  echo "pre-gating on candidate ${CAND_TIP:0:11}${CAND_REF:+ ($CAND_REF)}, goat2 is $(git rev-parse --short=11 origin/goat2)"
fi

# Gates went red on the train tip: binary search over prefixes of the train (squashes 1..k) for a k whose prefix is
# red while 1..k-1 gated green. That is the first red squash when a breakage stays broken; if a later squash repairs
# an earlier one, it is still a real green-to-red step, just not necessarily the earliest.
# goat2 itself (k = 0) passed CI or was gated when it landed, so k = 0 counts as green.
bisect_train() {
  local lo=0 hi=${#SQUASHES[@]} mid
  while [ $((hi - lo)) -gt 1 ]; do
    mid=$(( (lo + hi) / 2 ))
    git checkout -q --detach "${SQUASHES[$((mid - 1))]}" || return 1
    echo "bisect: gating squashes 1..$mid (tip ${SQUASHES[$((mid - 1))]})"
    local r=0; gates || r=$?
    [ "$r" = 6 ] && { echo "bisect stopped: this machine could not run a check on squashes 1..$mid (see above), so no squash is named"; return 1; }
    if [ "$r" = 0 ]; then lo=$mid; else hi=$mid; fi
  done
  echo "BROKEN BY squash $hi of ${#SQUASHES[@]}: ${SQSPEC[$((hi - 1))]} (squashes 1..$((hi - 1)) gate green; 1..$hi is red, so it breaks alone or together with the squashes before it). goat2 untouched: drop or fix it and rerun the train."
}

for round in 1 2 3 4 5 6 7 8; do
  git fetch -q origin goat2 || exit 1   # every round starts from the current goat2
  # GOAT2_MERGE_TEST_BASE (fixture test only) pins the first round's base; later rounds take the current goat2.
  ROUND_BASE=origin/goat2; [ "$round" = 1 ] && ROUND_BASE=${GOAT2_MERGE_TEST_BASE:-origin/goat2}
  [ -n "$CAND_TIP" ] && ROUND_BASE=$CAND_TIP   # Desk B: the train goes on top of Desk A's candidate (one round only)
  git checkout -q --detach "$ROUND_BASE" || exit 1
  BASE=$(git rev-parse HEAD)
  [ -n "$PRECHECK" ] && echo "precheck base: goat2 $BASE"   # train-precheck.sh compares it across its iterations
  SQUASHES=(); SQSPEC=()
  for i in "${!SRCS[@]}"; do
    if ! git merge --squash -q "${SRCS[$i]}" >/dev/null 2>&1; then
      git reset -q --hard
      if [ -z "$BATCH" ]; then echo "CONFLICT: $BR does not merge cleanly into goat2 $BASE. Merge origin/goat2 into your branch, fix, push, rerun."
      else echo "CONFLICT: squash $((i + 1)) of ${#SRCS[@]} (${SPECS[$i]}) does not apply on goat2 $BASE${SQUASHES[0]:+ plus squashes 1..${#SQUASHES[@]}}. goat2 untouched: that lane merges origin/goat2 (and the branches before it) into its branch, gets re-approved, then rerun the train."; fi
      exit 1
    fi
    if git diff --cached --quiet; then
      if [ -z "$BATCH" ]; then echo "nothing to merge: $BR is already in goat2"; exit 0; fi
      echo "skip: ${SPECS[$i]} adds nothing on top of goat2 and the squashes before it"; continue
    fi
    # Only commits not already reachable from the current train tip are being squashed.
    credits=$(git log --format='%(trailers:key=Co-authored-by)' "HEAD..${SRCS[$i]}") || exit 1
    msg=$(printf '%b' "${MSGS[$i]}")
    msg=$(python3 - "$msg" "$credits" <<'PY'
import re, sys

message, credits = sys.argv[1:]
normalized = message.replace('\r\n', '\n')
# The squash suffix (and optional waiver) was appended after WHAT. Move it out
# of a final trailer paragraph, leaving the original trailer lines intact.
suffix = re.search(r' \(squash of [^\n]*\)(?:\n\nOwner test waiver: skipped [^\n]*)?$', normalized)
trailers = []
if suffix:
    before = normalized[:suffix.start()]
    body, sep, paragraph = before.rpartition('\n\n')
    if (sep and all(re.fullmatch(r'[A-Za-z-]+: .+', line) for line in paragraph.split('\n'))
            and any(re.match(r'(?i)^co-authored-by: .+', line) for line in paragraph.split('\n'))):
        trailers = paragraph.split('\n')
        message = body + suffix.group()
for line in credits.splitlines():
    if line and line.lower() not in {t.lower() for t in trailers}:
        trailers.append(line)
if trailers:
    message += '\n\n' + '\n'.join(trailers)
print(message, end='')
PY
    ) || exit 1
    G commit -q -m "$msg" || exit 1
    SQUASHES+=("$(git rev-parse HEAD)"); SQSPEC+=("${SPECS[$i]:-$BR}")
  done
  if [ "${#SQUASHES[@]}" -eq 0 ]; then echo "nothing to merge: every branch of the train is already in goat2"; exit 0; fi
  CAND=$(git rev-parse HEAD)
  # The no-cargo decision was taken against the goat2 seen at the last lock; check it again against this round's base
  # (a push that bypassed the lock, or another move since, may have changed Rust inputs).
  if [ -n "$NO_CARGO" ] && [ -n "$(git diff --no-renames --name-only "$CARGO_BASE" "$BASE" | grep -Ev "$RUST_FREE")" ]; then
    NO_CARGO=""; CARGO_BASE=""; echo "goat2 ${BASE:0:11} changed Rust inputs since the cargo pass: full gate"
  fi
  if [ -n "$PRECHECK" ]; then echo "precheck: gating ${#SQUASHES[@]} squashes (tip $CAND) on goat2 $BASE with the compile and cheap stages only (no lock, no push)"
  elif [ -n "$CAND_TIP" ]; then echo "round $round: gating ${#SQUASHES[@]} squashes (tip $CAND) on candidate $BASE (no lock held)"
  elif [ -z "$BATCH" ]; then echo "round $round: gating squash $CAND on goat2 $BASE (no lock held)"
  else echo "round $round: gating ${#SQUASHES[@]} squashes (tip $CAND) on goat2 $BASE (no lock held)"; fi
  publish_cand
  gates; rc=$?
  # Only this run moves HEAD while it holds the checkout lock. A gate whose tree changed under it proves nothing
  # (mac-studio 2026-12-07: another agent's rebase moved HEAD under a running gate): stop, push nothing, touch nothing.
  if [ "$(git rev-parse HEAD 2>/dev/null)" != "$CAND" ]; then
    FOREIGN=1
    echo "CHECKOUT CHANGED UNDER THE GATE: HEAD is now $(git rev-parse --short=11 HEAD 2>/dev/null), the gate ran on ${CAND:0:11}. Something outside this landing used $ROOT while it held the checkout lock (in a merge checkout, land only through lane-merge.sh; never git checkout/rebase there by hand). Nothing pushed; the checkout is left as it is."
    unpublish_cand; exit 1
  fi
  if [ "$rc" = 6 ]; then
    echo "GATE COULD NOT RUN on $CAND: this machine lacks what a check needs (see above). No squash is blamed and nothing is bisected; fix the machine (e.g. GOAT_V1_LIFT_SOURCE=<a GOAT 1 checkout>) or run on another one."
    unpublish_cand; git reset -q --hard "$BASE"; exit 1
  fi
  if [ "$rc" -ne 0 ]; then
    echo "GATE FAILED on $CAND"
    unpublish_cand   # this round is over: Desk B must not wait for a red tip while the bisect runs
    # A compile failure (exit 3) is bisected with cargo fmt + cargo check only: minutes, not a test run per step.
    # A cheap-stage failure (exit 4) is bisected with the compile and the cheap combined checks only.
    # The cargo pass behind a no-cargo round covered the whole tip only, so prefixes are gated with cargo again.
    NO_CARGO=""; CARGO_BASE=""
    [ "$rc" = 3 ] && { CHECK_ONLY=1; echo "compile failed: the bisect runs cargo fmt --check + cargo check only"; }
    [ "$rc" = 4 ] && [ -z "$PRECHECK" ] && { CHEAP_ONLY=1; echo "cheap combined checks failed: the bisect runs the compile and the cheap checks only"; }
    if [ -n "$BATCH" ]; then
      if [ "${#SQUASHES[@]}" -gt 1 ]; then bisect_train
      else echo "BROKEN BY squash 1 of 1: ${SQSPEC[0]}. goat2 untouched."; fi
    fi
    git reset -q --hard "$BASE"; exit 1
  fi
  if [ -n "$PRECHECK" ]; then
    echo "PRECHECK GREEN: ${#SQUASHES[@]} squashes (${SQSPEC[*]}) on goat2 ${BASE:0:11}: compile and cheap combined checks pass. No lock taken, nothing pushed."
    exit 0
  fi
  [ -z "$NO_CARGO" ] && CARGO_BASE=$BASE   # cargo ran and passed on this base (or the train has no Rust)
  if [ -n "$CAND_TIP" ]; then
    # goat2 must become exactly the candidate; then the gated train is a plain fast-forward on it, not re-gated.
    cand_wait
    lock
    NEW=$(git rev-parse origin/goat2)
    [ "$NEW" = "$BASE" ] || { release; discard "goat2 moved to ${NEW:0:11} while taking the lock"; }
    push_goat2 || { release; discard "the push was rejected (someone pushed without the lock?)"; }
    PUSHED=$CAND; FAST=""; release; break
  fi

  lock
  NEW=$(git rev-parse origin/goat2)
  if [ "$NEW" = "$BASE" ]; then
    push_goat2 || { release; echo "push rejected (someone pushed without the lock?), retrying"; continue; }
    PUSHED=$CAND; FAST=""; release; unpublish_cand; break
  fi
  THEIRS=$(git diff --name-only "$BASE" "$NEW" | sort -u)
  MINE=$(git diff --name-only "$BASE" "$CAND" | sort -u)
  # Docs-only overlap (PART1 docs-only rule: docs/, *.md, AGENTS.md) does not force a re-gate; the
  # cherry-pick below must still apply cleanly (PROVENANCE/structure appends merge as union via .gitattributes).
  OVER=$(comm -12 <(echo "$THEIRS") <(echo "$MINE") | grep -Ev '^docs/|\.md$|(^|/)AGENTS\.md$' || true)
  RISK=""
  grep -Eq "$RUST_MANIFEST" <<<"$THEIRS" && grep -Eq "$RUST_MANIFEST" <<<"$MINE" && RISK="both touch a Rust manifest or a Node manifest Rust tests read"
  grep -Eq "$NODE_MANIFEST" <<<"$THEIRS" && grep -Eq "$NODE_MANIFEST" <<<"$MINE" && RISK="${RISK:+$RISK; }both touch a Node manifest (package.json/pnpm-lock.yaml/pnpm-workspace.yaml)"
  grep -Eq '^crates/goat2-contracts/' <<<"$THEIRS" && grep -Eq '^crates/goat2-contracts/' <<<"$MINE" && RISK="both touch goat2-contracts"
  # BASE..CAND is the whole train (one commit for a single branch); each squash keeps its own commit.
  if [ -z "$OVER" ] && [ -z "$RISK" ] && git checkout -q --detach "$NEW" && G cherry-pick "$BASE..$CAND" >/dev/null && markers; then
    if push_goat2; then PUSHED=$(git rev-parse HEAD); FAST=1; release; unpublish_cand; break; fi
  fi
  git cherry-pick --abort 2>/dev/null; git reset -q --hard
  release
  # goat2 moved only in RUST_FREE paths since cargo passed: the next round re-gates without cargo (TS, ratchets,
  # Pen/mobile gates, markers). Any other path (crates/, manifests, contracts, pen/, scripts/ ...) re-gates in full.
  if [ -n "$CARGO_BASE" ] && [ -z "$(git diff --no-renames --name-only "$CARGO_BASE" "$NEW" | grep -Ev "$RUST_FREE")" ]; then
    NO_CARGO=1
    echo "origin moved to ${NEW:0:11} with overlap (${OVER:+paths: $(echo $OVER | head -c 200)} ${RISK}): re-gating on the new goat2 without cargo (goat2 moved only in TS/docs paths since cargo passed on ${CARGO_BASE:0:11})"
  else
    NO_CARGO=""; CARGO_BASE=""
    echo "origin moved to ${NEW:0:11} with overlap (${OVER:+paths: $(echo $OVER | head -c 200)} ${RISK}): re-gating on the new goat2"
  fi
done
[ -n "${PUSHED:-}" ] || { echo "gave up after 8 rounds; rerun"; exit 1; }
# Owner rule 2026-11-30: host changes get a post-merge run on the other OS.
# HEAD~N..HEAD is this merge's N squashes alone (N = 1 for a single branch): on the fast path $BASE is the old goat2,
# and BASE..HEAD would also count the commits other lanes landed meanwhile (M-A 5c40cbd96a got a goat2-host reminder
# for 6 files it never touched).
# The goat2-host-* crates split out of goat2-host (PART_HOT) count as host code; the cargo glob 'goat2-host*' tests
# goat2-host and all of them, so a new split crate needs no change here.
if grep -Eq '^crates/goat2-host(-[^/]+)?/' <<<"$(git diff --name-only "HEAD~${#SQUASHES[@]}" HEAD 2>/dev/null)"; then
  if [ "$(uname)" = Linux ]; then echo "REMINDER: this merge touched goat2-host or a goat2-host-* crate from Linux: run 'cargo build -p goat2-screen-cell && cargo test -p \"goat2-host*\"' on macbookpro2 at $(git rev-parse --short HEAD) within the hour (PART1 Fast merge item 5)."
  else echo "REMINDER: this merge touched goat2-host or a goat2-host-* crate from macOS: run 'cargo build -p goat2-screen-cell && cargo test -p \"goat2-host*\"' on lidge at $(git rev-parse --short HEAD) within the hour (PART1 Fast merge item 5)."; fi
fi
if [ -z "$BATCH" ]; then echo "MERGED $BR -> goat2 ${PUSHED:0:11}${FAST:+ (fast path: origin moved without overlap, not re-gated)}${DRY:+ [DRY RUN]}"
else echo "MERGED train of ${#SQUASHES[@]} squashes (${SQSPEC[*]}) -> goat2 ${PUSHED:0:11}${FAST:+ (fast path: origin moved without overlap, not re-gated)}${CAND_TIP:+ (gated on candidate ${CAND_TIP:0:11}, which goat2 became: fast-forward, not re-gated)}${DRY:+ [DRY RUN]}"; fi

if [ -n "$FAST" ] && [ -z "$SKIP" ]; then
  echo "post-push compile check on ${PUSHED:0:11}"
  BASE=$NEW; post_scope=$(rust_scope)
  # A red here used to show only the log's tail, which under load can be kache's "process didn't exit
  # successfully" with the real error cut off (P5-W, cd5cdc5dd96). Keep each check's full output in a log and
  # print its first errors before the tail (owner 2026-11-30).
  POSTLOG="/tmp/goat2-postpush-${PUSHED:0:11}"
  post_red() {  # $1 = log file, the rest = grep arguments that pick its first errors
    echo "---- first errors ($1) ----"
    grep "${@:2}" "$1" || echo "(no error lines matched; see the tail)"
    echo "---- tail ($1) ----"
    tail -n 20 "$1"
  }
  POST_RED=""
  # The fast path pushed onto a newer goat2 than the gate installed for: refresh node_modules first, or a
  # file: package (apps/mobile/modules/*, copied by pnpm) changed by the commits in between reads as stale
  # and the typecheck goes falsely red (lane C, cfd4cba0d6c after M-A's 641a9e2364a). Fast with the store.
  if ! ( scrub_self_hosting_env; pnpm install --frozen-lockfile ) > "$POSTLOG.install.log" 2>&1; then
    post_red "$POSTLOG.install.log" -m 20 -i 'err'; POST_RED=1
  # tee keeps the live output; pipefail (set at the top) makes the pipeline fail when the check does.
  elif [ "${post_scope%% *}" != NONE ] && ! ( scrub_self_hosting_env; gate_budget && cargo check --workspace --all-targets ) 2>&1 | tee "$POSTLOG.cargo.log"; then
    post_red "$POSTLOG.cargo.log" -m 20 -A 8 '^error'; POST_RED=1
  elif ! ( scrub_self_hosting_env; pnpm -r typecheck ) 2>&1 | tee "$POSTLOG.typecheck.log"; then
    post_red "$POSTLOG.typecheck.log" -m 40 'error TS'; POST_RED=1
  fi
  if [ -n "$POST_RED" ]; then
    echo "POST-PUSH CHECK RED: goat2 ${PUSHED:0:11} is broken by this merge. Fix forward NOW (top priority) and tell the owner."
    exit 2
  fi
fi

# Replant the lane branch: the squash left its commits behind.
[ -n "$DRY" ] && exit 0
# A train runs from the desk's worktree: lane branches stay as they are; each lane resets onto goat2 itself.
[ -n "$BATCH" ] && { echo "lane branches not replanted: each lane resets its branch onto goat2 ${PUSHED:0:11} before its next commit"; exit 0; }
git fetch -q origin goat2
if [ "$ORIG_REF" = "$BR" ]; then
  LOCAL=$(git rev-parse "$BR")
  if [ "$LOCAL" = "$HEAD_SHA" ]; then git checkout -q -B "$BR" origin/goat2
  else git checkout -q "$BR" && G rebase -q --onto origin/goat2 "$HEAD_SHA" "$BR" || { echo "replant of newer commits conflicted: resolve, then push $BR"; exit 1; }
  fi
  git push -q --force-with-lease="$BR:$HEAD_SHA" origin "$BR" && echo "lane branch $BR now on goat2 ${PUSHED:0:11}"
fi
exit
}

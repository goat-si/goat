#!/usr/bin/env bash
# Harness for scripts/sweep-lane.sh: a scratch HOME with a main checkout (~/Developer/goat2), a classic lane worktree
# (~/Developer/goat2_<lane>) and GOAT-managed lane worktrees (~/.goat2/worktrees/goat2/goat2_<lane>-<id>), all on a
# bare fixture origin. MERGE_BACKLOG 3B.2: on headless hosts the managed ones could be removed by neither
# worktree.remove (project not registered) nor sweep-lane.sh (only ~/Developer/goat2_*).
# usage: scripts/test-sweep-lane.sh [<script under test>]
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SWEEP="${1:-$ROOT/scripts/sweep-lane.sh}"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid

H="$WORK/home"; mkdir -p "$H/Developer" "$WORK/bin"
# No kache on PATH: the sweep must not touch this machine's real kache store.
PATH_SAFE="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin"
git init -q --bare -b goat2 "$WORK/origin.git"
git clone -q "$WORK/origin.git" "$H/Developer/goat2" 2>/dev/null
(
  cd "$H/Developer/goat2"
  git checkout -q -b goat2; echo base > base.txt; git add base.txt; git commit -q -m base; git push -q origin goat2
)
MAIN="$H/Developer/goat2"
MANAGED="$H/.goat2/worktrees/goat2"
mkdir -p "$MANAGED"
lane() {  # lane <path> <branch>: a pushed worktree of the main checkout on <branch>
  git -C "$MAIN" worktree add -q -b "$2" "$1" goat2
  (cd "$1" && echo "$2" > "$2.txt" && git add "$2.txt" && git commit -q -m "$2" && git push -q -u origin "$2" 2>/dev/null)
}
lane "$MANAGED/goat2_alpha-0123456789abcdef" goat2_alpha
lane "$MANAGED/goat2_dirty-89abcdef01234567" goat2_dirty
echo wip > "$MANAGED/goat2_dirty-89abcdef01234567/wip.txt"
lane "$H/Developer/goat2_classic" goat2_classic
# Review r1: a protected name behind a managed id, a worktree of an unrelated repository in the managed folder, a
# folder whose lane name is empty, and a managed name cut short so that it reads like another lane.
lane "$MANAGED/goat2_review-fedcba9876543210" goat2_review_x
lane "$MANAGED/goat2_-0000000000000000" goat2_emptyname
lane "$H/Developer/goat2_" goat2_bare_underscore
lane "$MANAGED/goat2_beta-1111111111111111" goat2_beta_long_branch_name
# Review r2: a managed folder checked out on another lane's branch.
git -C "$MAIN" worktree add -q "$MANAGED/goat2_delta-3333333333333333" goat2_beta_long_branch_name 2>/dev/null ||
  { git -C "$MAIN" branch -q goat2_gamma goat2_beta_long_branch_name; git -C "$MAIN" worktree add -q "$MANAGED/goat2_delta-3333333333333333" goat2_gamma; git -C "$MAIN" push -q origin goat2_gamma 2>/dev/null; git -C "$MANAGED/goat2_delta-3333333333333333" branch -q -u origin/goat2_gamma; }
git init -q -b main "$H/Developer/other"
(cd "$H/Developer/other" && echo o > o.txt && git add o.txt && git commit -q -m o)
git -C "$H/Developer/other" worktree add -q -b goat2_foreign "$MANAGED/goat2_foreign-2222222222222222" main
mkdir -p "$H/.cache/goat2/scratch/alpha" "$H/.cache/goat2/scratch/beta" "$H/.cache/goat2/scratch/beta_long_branch_name" \
  "$H/.cache/goat2/scratch/emptyname" "$H/.cache/goat2/scratch/gamma" "$H/elsewhere"
git -C "$MAIN" worktree add -q -b goat2_stray "$H/elsewhere/goat2_stray" goat2

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
run() {  # run <args...>: sets OUT and RC
  set +e
  OUT=$(cd "$WORK" && env -i PATH="$PATH_SAFE" HOME="$H" bash "$SWEEP" "$@" 2>&1)
  RC=$?
  set -e
}
expect() {  # expect <name> <rc> <grep -E pattern>
  if [ "$RC" -ne "$2" ]; then fail "$1: exit $RC, want $2"; sed 's/^/    /' <<<"$OUT"; return; fi
  if ! grep -Eq -- "$3" <<<"$OUT"; then fail "$1: output lacks /$3/"; sed 's/^/    /' <<<"$OUT"; return; fi
  ok "$1"
}

run "$MANAGED/goat2_alpha-0123456789abcdef"
expect "managed worktree: dry run accepts a clean, pushed GOAT-managed lane worktree" 0 "is clean and pushed"
expect "managed worktree: dry run says its scratch is left alone" 0 "scratch is not removed for a GOAT-managed worktree"
[ -d "$MANAGED/goat2_alpha-0123456789abcdef" ] && ok "managed worktree: dry run removes nothing" || fail "managed worktree: dry run removed it"

run --list
expect "--list shows GOAT-managed lane worktrees" 0 "goat2_alpha-0123456789abcdef"
expect "--list still shows ~/Developer/goat2_* worktrees" 0 "goat2_classic"

run "$MANAGED/goat2_alpha-0123456789abcdef" --yes
expect "managed worktree: --yes removes it" 0 "removed goat2_alpha-0123456789abcdef"
[ ! -e "$MANAGED/goat2_alpha-0123456789abcdef" ] && ! git -C "$MAIN" worktree list --porcelain | grep -q goat2_alpha &&
  ok "managed worktree: folder and git worktree record are gone" || fail "managed worktree: still there"
[ -d "$H/.cache/goat2/scratch/alpha" ] && ok "managed worktree: scratch folders are never removed for it" || fail "managed worktree: a scratch folder was removed"
git -C "$WORK/origin.git" rev-parse -q --verify goat2_alpha >/dev/null && ok "managed worktree: branch kept on origin" || fail "branch deleted"

run "$MANAGED/goat2_dirty-89abcdef01234567" --yes
expect "managed worktree with untracked files: refused" 1 "REFUSED .*uncommitted or untracked"
[ -d "$MANAGED/goat2_dirty-89abcdef01234567" ] && ok "refused worktree is kept" || fail "dirty worktree removed"

run "$H/elsewhere/goat2_stray"
expect "worktree outside the lane folders: refused" 1 "REFUSED"

run "$MAIN"
expect "the main checkout: refused" 1 "REFUSED"

run "$MANAGED/goat2_review-fedcba9876543210" --yes
expect "protected name behind a managed id (goat2_review-<id>): refused" 1 "REFUSED .*protected"

run "$MANAGED/goat2_foreign-2222222222222222" --yes
expect "managed-folder worktree of an unrelated repository: refused" 1 "REFUSED .*not ~/Developer/goat or ~/Developer/goat2"
[ -d "$MANAGED/goat2_foreign-2222222222222222" ] && ok "unrelated worktree is kept" || fail "unrelated worktree removed"

run "$MANAGED/goat2_-0000000000000000" --yes
expect "folder with an empty lane name: removed" 0 "removed goat2_-0000000000000000"
[ -d "$H/.cache/goat2/scratch" ] && [ -d "$H/.cache/goat2/scratch/beta" ] &&
  ok "empty lane name never removes the scratch root" || fail "scratch root removed"

run "$H/Developer/goat2_" --yes
expect "~/Developer/goat2_ (empty lane name): removed" 0 "removed goat2_ "
[ -d "$H/.cache/goat2/scratch/beta" ] && ok "~/Developer/goat2_ never removes the scratch root" || fail "scratch root removed by goat2_"
mkdir -p "$H/.cache/goat2/scratch/beta"

run "$MANAGED/goat2_beta-1111111111111111" --yes
expect "managed name cut short: removed" 0 "removed goat2_beta-1111111111111111"
[ -d "$H/.cache/goat2/scratch/beta" ] && [ -d "$H/.cache/goat2/scratch/beta_long_branch_name" ] &&
  ok "managed name cut short: no scratch folder removed" || fail "a scratch folder was removed"

run "$MANAGED/goat2_delta-3333333333333333" --yes
expect "managed folder on another lane's branch: removed" 0 "removed goat2_delta-3333333333333333"
[ -d "$H/.cache/goat2/scratch/gamma" ] && [ -d "$H/.cache/goat2/scratch/beta_long_branch_name" ] &&
  ok "managed folder on another lane's branch: that lane's scratch is kept" || fail "another lane's scratch was removed"

# Review r2: git may record the checkout path in another case than ~/Developer (a case-insensitive APFS volume:
# /Users/x/developer/goat2). Only where the filesystem folds case.
if [ -d "$H/DEVELOPER/goat2" ]; then
  git -C "$H/developer/goat2" worktree add -q -b goat2_casefold "$MANAGED/goat2_casefold-4444444444444444" goat2
  (cd "$MANAGED/goat2_casefold-4444444444444444" && git push -q -u origin goat2_casefold 2>/dev/null)
  run "$MANAGED/goat2_casefold-4444444444444444"
  expect "repository recorded as ~/developer/goat2 (case-insensitive volume): accepted" 0 "is clean and pushed"
else
  echo "skip: case-sensitive filesystem (the ~/developer case runs on macOS)"
fi

run "$H/Developer/goat2_classic" --yes
expect "classic ~/Developer/goat2_<lane> worktree of ~/Developer/goat2: removed" 0 "removed goat2_classic"

echo
if [ "$FAILS" -gt 0 ]; then echo "test-sweep-lane: $FAILS failure(s)"; exit 1; fi
echo "test-sweep-lane: all passed"

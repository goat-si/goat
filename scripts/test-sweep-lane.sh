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
WORK=$(mktemp -d) || exit 1
WORK=$(cd -- "$WORK" && pwd -P) || exit 1  # resolved: the fake lsof below prints paths, and on macOS /var is a symlink
trap 'rm -rf "$WORK"' EXIT
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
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
  (cd "$1" && f="${2//\//_}.txt" && echo "$2" > "$f" && git add "$f" && git commit -q -m "$2" && git push -q -u origin "$2" 2>/dev/null)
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
  # GOAT2_OPS_FRESH=1: test this copy, never origin/goat2's (scripts/lib/ops-fresh.sh).
  OUT=$(cd "$WORK" && env -i PATH="$PATH_SAFE" HOME="$H" GOAT2_OPS_FRESH=1 bash "$SWEEP" "$@" 2>&1)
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

# "Pushed" means on any origin branch, also when the checkout tracks only goat2 (owner 2026-12-04: the lane VMs' clones fetch
# +refs/heads/goat2 only, so a lane commit pushed on its own branch looked unpushed). A commit on no origin branch is
# still refused.
git -C "$MAIN" config remote.origin.fetch '+refs/heads/goat2:refs/remotes/origin/goat2'
git -C "$MAIN" worktree add -q -b goat2_elsewhere "$MANAGED/goat2_elsewhere-5555555555555555" goat2
(cd "$MANAGED/goat2_elsewhere-5555555555555555" && echo e > e.txt && git add e.txt && git commit -q -m e &&
  git push -q origin HEAD:refs/heads/goat2_pushed_under_another_name 2>/dev/null)
git -C "$MAIN" for-each-ref --format='%(refname)' refs/remotes/origin | grep -v '/goat2$' |
  while read -r r; do git -C "$MAIN" update-ref -d "$r"; done
run "$MANAGED/goat2_elsewhere-5555555555555555"
expect "commit pushed only on another origin branch, clone tracks only goat2: accepted" 0 "is clean and pushed"
[ -z "$(git -C "$MAIN" for-each-ref refs/goat2-sweep)" ] && ok "the private refs used for the check are gone" || fail "refs/goat2-sweep left behind"
git -C "$MAIN" worktree add -q -b goat2_local_only "$MANAGED/goat2_local-6666666666666666" goat2
(cd "$MANAGED/goat2_local-6666666666666666" && echo l > l.txt && git add l.txt && git commit -q -m l)
run "$MANAGED/goat2_local-6666666666666666" --yes
expect "commit on no origin branch: refused" 1 "REFUSED .*commits on no origin branch"
[ -d "$MANAGED/goat2_local-6666666666666666" ] && ok "unpushed worktree is kept" || fail "unpushed worktree removed"

# A checkout of the goat repository outside ~/Developer (coordinator 2026-12-04: one Linux lane machine keeps it in
# ~/goat, so a finished lane there had to remove its worktree by hand). It is accepted when its origin is the goat
# repository, under any URL form; a checkout whose origin is another repository is still refused, and every other
# rule (clean, pushed) still holds there.
mkdir -p "$WORK/remotes"
git clone -q --bare "$WORK/origin.git" "$WORK/remotes/goat.git"
git clone -q --bare "$WORK/origin.git" "$WORK/remotes/other.git"
git clone -q "$WORK/remotes/goat.git" "$H/goat" 2>/dev/null
git clone -q "$WORK/remotes/other.git" "$H/other-goat-copy" 2>/dev/null
outside() {  # outside <repo> <folder> <branch> [push]: a worktree of <repo> on a new branch with one commit
  git -C "$1" worktree add -q -b "$3" "$2" origin/goat2
  (cd "$2" && echo "$3" >"$3.txt" && git add "$3.txt" && git commit -q -m "$3")
  if [ -n "${4:-}" ]; then (cd "$2" && git push -q -u origin "$3" 2>/dev/null); fi
}
outside "$H/goat" "$MANAGED/goat2_home_goat-9999999999999999" goat2_home_goat push
run "$MANAGED/goat2_home_goat-9999999999999999"
expect "repository ~/goat whose origin is the goat repository: accepted" 0 "is clean and pushed"
run "$MANAGED/goat2_home_goat-9999999999999999" --yes
expect "repository ~/goat whose origin is the goat repository: removed" 0 "removed goat2_home_goat-9999999999999999"
[ ! -e "$MANAGED/goat2_home_goat-9999999999999999" ] && ! git -C "$H/goat" worktree list --porcelain | grep -q goat2_home_goat &&
  ok "repository ~/goat: folder and git worktree record are gone" || fail "repository ~/goat: worktree still there"
outside "$H/goat" "$MANAGED/goat2_home_unpushed-aaaaaaaaaaaaaaaa" goat2_home_unpushed
run "$MANAGED/goat2_home_unpushed-aaaaaaaaaaaaaaaa" --yes
expect "repository ~/goat, commit on no origin branch: refused" 1 "REFUSED .*commits on no origin branch"
outside "$H/goat" "$MANAGED/goat2_home_dirty-bbbbbbbbbbbbbbbb" goat2_home_dirty push
echo wip >"$MANAGED/goat2_home_dirty-bbbbbbbbbbbbbbbb/wip.txt"
run "$MANAGED/goat2_home_dirty-bbbbbbbbbbbbbbbb" --yes
expect "repository ~/goat, untracked files: refused" 1 "REFUSED .*uncommitted or untracked"
outside "$H/goat" "$MANAGED/goat2_review-cccccccccccccccc" goat2_home_review push
run "$MANAGED/goat2_review-cccccccccccccccc" --yes
expect "repository ~/goat, protected name: refused" 1 "REFUSED .*protected"
# The GitHub SSH form of the goat repository's URL (insteadOf maps it to the fixture, so ls-remote still works).
git -C "$H/goat" config url."$WORK/remotes/goat.git".insteadOf git@github.com:goat-si/goat.git
git -C "$H/goat" config remote.origin.url git@github.com:goat-si/goat.git
outside "$H/goat" "$MANAGED/goat2_home_ssh-dddddddddddddddd" goat2_home_ssh push
run "$MANAGED/goat2_home_ssh-dddddddddddddddd"
expect "repository ~/goat with origin git@github.com:goat-si/goat.git: accepted" 0 "is clean and pushed"
outside "$H/other-goat-copy" "$MANAGED/goat2_other-eeeeeeeeeeeeeeee" goat2_other push
run "$MANAGED/goat2_other-eeeeeeeeeeeeeeee" --yes
expect "repository whose origin is another repository (other.git): refused" 1 "REFUSED .*origin is not the goat repository"
[ -d "$MANAGED/goat2_other-eeeeeeeeeeeeeeee" ] && ok "other repository's worktree is kept" || fail "other repository's worktree removed"

# Mobile build output and loop state (owner 2026-12-23): SwiftPM and Gradle folders piled up in every worktree, and
# .codexclaw/ or devlog/ left by a finished loop kept merged worktrees "dirty" forever.
IOS=apps/mobile-ios/.build; APK=apps/mobile-android/app/build; GRADLE=apps/mobile-android/.gradle
git -C "$MAIN" checkout -q goat2
printf '%s\n' "/$IOS/" "/$APK/" "/$GRADLE/" >"$MAIN/.gitignore"
mkdir -p "$MAIN/apps/mobile-ios" "$MAIN/apps/mobile-android/app"
echo src >"$MAIN/apps/mobile-ios/App.swift"; echo src >"$MAIN/apps/mobile-android/app/App.kt"
git -C "$MAIN" add .gitignore apps; git -C "$MAIN" commit -q -m apps; git -C "$MAIN" push -q origin goat2 2>/dev/null
age() { find "$1" -exec touch -h -t 202001010000 {} +; touch -t 202001010000 "$(git -C "$1" rev-parse --absolute-git-dir)/logs/HEAD"; }
built() {  # built <path> <branch>: a pushed lane with all three build folders, untouched for years
  lane "$1" "$2"
  mkdir -p "$1/$IOS/debug" "$1/$APK/outputs" "$1/$GRADLE/8.0"
  echo o >"$1/$IOS/debug/a.o"; echo a >"$1/$APK/outputs/a.apk"; echo g >"$1/$GRADLE/8.0/g.bin"
  age "$1"
}
kept() { [ -f "$1/$IOS/debug/a.o" ] && [ -f "$1/$APK/outputs/a.apk" ] && [ -f "$1/$GRADLE/8.0/g.bin" ]; }

B="$MANAGED/goat2_built-a000000000000001"; built "$B" goat2_built
dd if=/dev/zero of="$B/$IOS/big.o" bs=1048576 count=200 2>/dev/null; echo wip >"$B/apps/mobile-ios/App.swift"; echo new >"$B/New.swift"; age "$B"
run --list
expect "--list has a mobile build output column" 0 "^WORKTREE +TARGET_GB +MOBILE_GB "
expect "--list reports the mobile build output size" 0 "goat2_built-a000000000000001 +[0-9.]+ +0\.2 "
run "$B" --build-output
expect "--build-output: dry run reports the size of apps/mobile-ios/.build" 0 "apps/mobile-ios/\.build +\(0\.2 GB\)"
expect "--build-output: dry run reports apps/mobile-android/app/build" 0 "apps/mobile-android/app/build +\([0-9.]+ GB\)"
expect "--build-output: dry run reports apps/mobile-android/.gradle" 0 "apps/mobile-android/\.gradle +\([0-9.]+ GB\)"
kept "$B" && ok "--build-output: dry run removes nothing" || fail "--build-output: dry run removed build output"
run "$B" --build-output --yes
expect "--build-output --yes: reclaims in an idle worktree" 0 "removed build output"
[ ! -e "$B/$IOS" ] && [ ! -e "$B/$APK" ] && [ ! -e "$B/$GRADLE" ] && ok "the three build folders are gone" || fail "a build folder is left"
[ "$(cat "$B/apps/mobile-ios/App.swift")" = wip ] && [ -f "$B/New.swift" ] && [ -f "$B/apps/mobile-android/app/App.kt" ] &&
  ok "the worktree, uncommitted edits and untracked source are kept" || fail "source was lost"

C="$MANAGED/goat2_full-a000000000000002"; built "$C" goat2_full
run "$C"
expect "whole-worktree dry run reports mobile build output too" 0 "mobile build output [0-9.]+ GB"

# refused <name> <pattern> <worktree>: --build-output --yes is refused and all three folders stay.
refused() { run "$3" --build-output --yes; expect "$1: refused" 1 "REFUSED .*$2"; kept "$3" && ok "$1: build output kept" || fail "$1: build output removed"; }

# In use: a process with its cwd inside, one that only holds a build file open, a recent edit, a git worktree lock.
U="$MANAGED/goat2_used-a000000000000003"; built "$U" goat2_used
holding() { local i=0; until lsof -p "$1" -Fn 2>/dev/null | grep -F "goat2_used" >/dev/null; do i=$((i + 1)); [ "$i" -lt 100 ] || return 1; sleep 0.1; done; }
(cd "$U" && exec sleep 300) & HOLDER=$!
trap 'kill "$HOLDER" 2>/dev/null || true; rm -rf "$WORK"' EXIT
holding "$HOLDER" || fail "the cwd holder did not start"
refused "a process with its cwd inside" "in use" "$U"
kill "$HOLDER"; wait "$HOLDER" 2>/dev/null || true
(exec 3<"$U/$IOS/debug/a.o"; exec sleep 300) & HOLDER=$!
holding "$HOLDER" || fail "the open-file holder did not start"
refused "a process elsewhere with a build file open" "in use" "$U"
kill "$HOLDER"; wait "$HOLDER" 2>/dev/null || true
mkdir -p "$WORK/nolsof"; printf '#!/bin/sh\nexit 1\n' >"$WORK/nolsof/lsof"; chmod +x "$WORK/nolsof/lsof"
PATH_SAFE="$WORK/nolsof:$PATH_SAFE" refused "open files cannot be listed" "cannot tell" "$U"
printf '#!/bin/sh\necho p1; echo n/\n' >"$WORK/nolsof/lsof"
PATH_SAFE="$WORK/nolsof:$PATH_SAFE" refused "an open files list without this process in it" "cannot tell" "$U"
touch "$U/apps/mobile-ios/App.swift"
refused "a file changed in the last two hours" "active" "$U"
age "$U"; touch "$(git -C "$U" rev-parse --absolute-git-dir)/logs/HEAD"
refused "a commit or checkout in the last two hours" "active" "$U"
age "$U"; git -C "$MAIN" worktree lock "$U"
refused "a locked worktree" "locked" "$U"
git -C "$MAIN" worktree unlock "$U"

# Symlinks: the build folder itself, or a folder above it, points out of the worktree.
S="$MANAGED/goat2_link-a000000000000004"; built "$S" goat2_link
mkdir -p "$WORK/outside/app/build"; echo precious >"$WORK/outside/app/build/keep"; echo precious >"$WORK/outside/keep"
rm -rf "${S:?}/$IOS"; ln -s "$WORK/outside" "$S/$IOS"; age "$S"
run "$S" --build-output --yes
expect "a build folder that is a symlink: refused" 1 "REFUSED .*symlink"
[ -f "$S/$APK/outputs/a.apk" ] && ok "a symlink refuses before anything is removed" || fail "removed a folder before refusing"
rm "$S/$IOS"; rm -rf "$S/apps/mobile-android"; ln -s "$WORK/outside" "$S/apps/mobile-android"; age "$S"
run "$S" --build-output --yes
expect "a symlinked folder above a build folder: refused" 1 "REFUSED .*symlink"
[ -f "$WORK/outside/keep" ] && [ -f "$WORK/outside/app/build/keep" ] && ok "nothing outside the worktree is removed" || fail "followed a symlink out of the worktree"
# A symlink inside a build folder is removed as a link; what it points at stays.
L="$MANAGED/goat2_inner-a000000000000005"; built "$L" goat2_inner; ln -s "$WORK/outside" "$L/$IOS/out"; age "$L"
run "$L" --build-output --yes
expect "a symlink inside a build folder: reclaimed" 0 "removed build output"
[ ! -e "$L/$IOS" ] && [ -f "$WORK/outside/keep" ] && ok "the target of an inner symlink is kept" || fail "an inner symlink was followed or left"

# Tracked files, and files git does not ignore, are never build output.
T="$MANAGED/goat2_tracked-a000000000000006"; built "$T" goat2_tracked; git -C "$T" add -f "$APK/outputs/a.apk"; age "$T"
refused "a tracked file in a build folder" "tracked or not ignored" "$T"
N="$MANAGED/goat2_noignore-a000000000000007"; built "$N" goat2_noignore; : >"$N/.gitignore"; age "$N"
refused "files git does not ignore in a build folder" "tracked or not ignored" "$N"

# A repository inside a build folder (a dependency checkout) can hold edits the outer git never lists.
G="$MANAGED/goat2_nestedrepo-a00000000000000b"; built "$G" goat2_nestedrepo
git init -q "$G/$IOS/checkouts/dep"; echo w >"$G/$IOS/checkouts/dep/work.txt"; age "$G"
refused "a git repository inside a build folder" "git repository or worktree inside" "$G"
rm -rf "${G:?}/$IOS/checkouts"; git init -q --bare "$G/$IOS/repositories/dep"; age "$G"
refused "a bare git repository inside a build folder" "git repository or worktree inside" "$G"

# A process that arrives while the first folder is being removed keeps the folders after it.
V="$MANAGED/goat2_late-a00000000000000c"; built "$V" goat2_late
mkdir -p "$WORK/latelsof"
cat >"$WORK/latelsof/lsof" <<EOF
#!/bin/sh
PATH="\${PATH#*:}" lsof "\$@"
if [ ! -e "$V/$IOS" ]; then echo "n$V/$APK/outputs/a.apk"; fi
EOF
chmod +x "$WORK/latelsof/lsof"
PATH_SAFE="$WORK/latelsof:$PATH_SAFE" run "$V" --build-output --yes
expect "a process that starts during the removal: stops" 1 "REFUSED .*in use"
[ ! -e "$V/$IOS" ] && [ -f "$V/$APK/outputs/a.apk" ] && [ -f "$V/$GRADLE/8.0/g.bin" ] &&
  ok "a process that starts during the removal: the other folders are kept" || fail "a folder in use was removed"

# Never the main checkout, a protected worktree or another repository.
mkdir -p "$MAIN/$IOS/debug" "$MAIN/$APK/outputs" "$MAIN/$GRADLE/8.0"
echo o >"$MAIN/$IOS/debug/a.o"; echo a >"$MAIN/$APK/outputs/a.apk"; echo g >"$MAIN/$GRADLE/8.0/g.bin"; age "$MAIN"
refused "the main checkout" "" "$MAIN"
P="$H/Developer/goat2_review"; built "$P" goat2_review_built
refused "a protected worktree" "protected" "$P"
F="$MANAGED/goat2_foreign-2222222222222222"
mkdir -p "$F/$IOS/debug" "$F/$APK/outputs" "$F/$GRADLE/8.0"
echo o >"$F/$IOS/debug/a.o"; echo a >"$F/$APK/outputs/a.apk"; echo g >"$F/$GRADLE/8.0/g.bin"; age "$F"
refused "a worktree of another repository" "not the goat repository" "$F"
run "$B" --build-outptu --yes
expect "an unknown option: refused" 2 "usage"

# Without a worktree: every idle one, GOAT-managed thread worktrees (goat-<id>) and those of a bare repository included.
D="$MANAGED/goat-1a2b3c4d-a000000000000008"; built "$D" goat/1a2b3c4d
mkdir -p "$H/.goat2/repos" "$H/.goat2/worktrees/goat--1"
git clone -q --bare "$WORK/remotes/goat.git" "$H/.goat2/repos/goat--1.git"
E="$H/.goat2/worktrees/goat--1/feat_x-a000000000000009"; git -C "$H/.goat2/repos/goat--1.git" worktree add -q -b feat/x "$E" goat2
printf '%s\n' "/$IOS/" >"$E/.gitignore"; mkdir -p "$E/$IOS"; echo o >"$E/$IOS/a.o"; age "$E"
built "$MANAGED/goat2_busy-a00000000000000a" goat2_busy; touch "$MANAGED/goat2_busy-a00000000000000a/goat2_busy.txt"
run --build-output
expect "--build-output alone: dry run lists idle worktrees" 0 "goat-1a2b3c4d-a000000000000008"
kept "$D" && ok "--build-output alone: dry run removes nothing" || fail "--build-output alone: dry run removed build output"
run --build-output --yes
expect "--build-output --yes alone: says how many it left alone" 0 "left alone"
[ -d "$D" ] && [ ! -e "$D/$IOS" ] && [ ! -e "$D/$APK" ] && [ -d "$E" ] && [ ! -e "$E/$IOS" ] &&
  ok "idle managed worktrees are reclaimed and kept" || fail "an idle managed worktree was not reclaimed"
kept "$MANAGED/goat2_busy-a00000000000000a" && kept "$MAIN" && kept "$P" && kept "$F" && kept "$T" &&
  ok "active, main, protected, foreign and tracked ones are left alone" || fail "--build-output --yes removed too much"

# Loop state at the root (.codexclaw/, devlog/) is not work: this branch's .gitignore does not know it, like older lanes.
state() { mkdir -p "$1/.codexclaw/run" "$1/devlog"; echo s >"$1/.codexclaw/run/state.json"; echo d >"$1/devlog/plan.md"; }
Z="$MANAGED/goat2_state-b000000000000001"; lane "$Z" goat2_state; state "$Z"
run "$Z"
expect "only .codexclaw/ and devlog/ left: clean" 0 "is clean and pushed"
expect "only .codexclaw/ and devlog/ left: the dry run names them" 0 "loop state"
[ -f "$Z/devlog/plan.md" ] && [ -f "$Z/.codexclaw/run/state.json" ] && ok "loop state: dry run removes nothing" || fail "loop state: dry run removed it"
run "$Z" --yes
expect "only .codexclaw/ and devlog/ left: removed" 0 "removed goat2_state"
[ ! -e "$Z" ] && ok "loop state: the worktree is gone" || fail "loop state: the worktree is still there"
dirty() { run "$1" --yes; expect "$2: refused" 1 "REFUSED"; [ -f "$1/$3" ] && ok "$2: kept" || fail "$2: lost"; }
Z="$MANAGED/goat2_state2-b000000000000002"; lane "$Z" goat2_state2; state "$Z"; echo w >"$Z/work.txt"
dirty "$Z" "loop state plus an untracked source file" work.txt
[ -f "$Z/devlog/plan.md" ] && ok "a refused worktree keeps its loop state" || fail "refused, but loop state was removed"
Z="$MANAGED/goat2_state3-b000000000000003"; lane "$Z" goat2_state3; mkdir -p "$Z/docs/design/devlog"; echo d >"$Z/docs/design/devlog/new.md"
dirty "$Z" "an untracked docs/design/devlog entry" docs/design/devlog/new.md
Z="$MANAGED/goat2_state4-b000000000000004"; lane "$Z" goat2_state4; state "$Z"; git -C "$Z" add devlog
dirty "$Z" "a staged file in devlog/" devlog/plan.md
Z="$MANAGED/goat2_state5-b000000000000005"; lane "$Z" goat2_state5; state "$Z"
git -C "$MAIN" worktree add -q -b goat2_nested "$Z/.codexclaw/nested" goat2; echo w >"$Z/.codexclaw/nested/work.txt"
dirty "$Z" "a git worktree nested in .codexclaw/" .codexclaw/nested/work.txt
Z="$MANAGED/goat2_state6-b000000000000006"; lane "$Z" goat2_state6; state "$Z"; git init -q --bare "$Z/devlog/bare"
dirty "$Z" "a bare git repository nested in devlog/" devlog/bare/HEAD

# Many origin branches (coordinator 2026-12-04: a dry run over 549 origin branches did not finish in 20 minutes on a
# loaded lane VM, as the check ran git twice per branch). The check reads origin once and walks history once,
# whatever the number of branches: count git calls through a shim and time the run on 500 diverged branches.
many=500
tip=$(git -C "$MAIN" rev-parse goat2)
tree=$(git -C "$MAIN" rev-parse "goat2^{tree}")
refspecs=()
for i in $(seq -w 1 "$many"); do
  tip=$(git -C "$MAIN" commit-tree -p "$tip" -m "many $i" "$tree")
  refspecs+=("$tip:refs/heads/goat2_many_$i")
done
git -C "$MAIN" push -q origin "${refspecs[@]}" 2>/dev/null
git -C "$MAIN" worktree add -q -b goat2_unpushed_many "$MANAGED/goat2_many-7777777777777777" goat2
(cd "$MANAGED/goat2_many-7777777777777777" && echo m > m.txt && git add m.txt && git commit -q -m m)
git -C "$MAIN" worktree add -q -b goat2_under_last "$MANAGED/goat2_last-8888888888888888" goat2
(cd "$MANAGED/goat2_last-8888888888888888" && echo z > z.txt && git add z.txt && git commit -q -m z &&
  git push -q origin "$(git commit-tree -p HEAD -m child "$(git rev-parse 'HEAD^{tree}')"):refs/heads/goat2_zz_contains" 2>/dev/null)
real_git="$(command -v git)"
mkdir -p "$WORK/shim"
cat >"$WORK/shim/git" <<EOF
#!/usr/bin/env bash
a=("\$@"); i=0
while [ \$i -lt \${#a[@]} ]; do case "\${a[\$i]}" in -C | -c) i=\$((i + 2)) ;; -*) i=\$((i + 1)) ;; *) break ;; esac; done
echo "\${a[\$i]:-}" >>"$WORK/git-calls.log"
exec "$real_git" "\$@"
EOF
chmod +x "$WORK/shim/git"
run_counted() {  # run_counted <args...>: run with the git shim; sets OUT, RC, SECS, CALLS, REMOTE
  : >"$WORK/git-calls.log"
  local start=$SECONDS
  PATH_SAFE="$WORK/shim:$PATH_SAFE" run "$@"
  SECS=$((SECONDS - start))
  CALLS=$(wc -l <"$WORK/git-calls.log" | tr -d ' ')
  REMOTE=$(grep -cE '^(ls-remote|fetch)$' "$WORK/git-calls.log" || true)
}
run_counted "$MANAGED/goat2_many-7777777777777777"
expect "$many origin branches, commit on none of them: refused" 1 "REFUSED .*commits on no origin branch"
[ "$REMOTE" -eq 1 ] && ok "$many origin branches: one remote call ($REMOTE)" || fail "$many origin branches: $REMOTE remote calls, want 1"
[ "$CALLS" -le 20 ] && ok "$many origin branches: $CALLS git calls in all" || fail "$many origin branches: $CALLS git calls, want <= 20"
[ "$SECS" -lt 30 ] && ok "$many origin branches: refused in ${SECS}s" || fail "$many origin branches: ${SECS}s, want < 30s"
run_counted "$MANAGED/goat2_last-8888888888888888"
expect "$many origin branches, commit under the last head only: accepted" 0 "is clean and pushed"
[ "$REMOTE" -eq 1 ] && [ "$CALLS" -le 20 ] && [ "$SECS" -lt 30 ] &&
  ok "accepted with one remote call, $CALLS git calls, ${SECS}s" || fail "accepted with $REMOTE remote calls, $CALLS git calls, ${SECS}s"

echo
if [ "$FAILS" -gt 0 ]; then echo "test-sweep-lane: $FAILS failure(s)"; exit 1; fi
echo "test-sweep-lane: all passed"

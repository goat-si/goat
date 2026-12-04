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

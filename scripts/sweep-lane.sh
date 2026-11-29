#!/usr/bin/env bash
# End a GOAT 2 lane's disk footprint (AGENTS.md "Worktrees, disk and caches" §5).
#
#   scripts/sweep-lane.sh --list                       # every goat2_* worktree: target size, age, merged?
#   scripts/sweep-lane.sh ~/Developer/goat2_<lane>     # dry run: what would go, or why it refuses
#   scripts/sweep-lane.sh ~/Developer/goat2_<lane> --yes
#
# Removes only a clean, fully pushed lane worktree (its target/ and node_modules/ go with it), the
# lane's scratch folder, and kache's record of the deleted target. It never touches the merge
# checkout, the owner/review/devbuild worktrees, branches, the kache store or the pnpm store.
set -euo pipefail

main_repo="${GOAT2_MAIN_REPO:-$HOME/Developer/goat}"
protected=" goat2 goat2_owner goat2_review goat2_devbuild goat2-design "

size_gb() { [ -d "$1" ] && du -sk "$1" 2>/dev/null | awk '{printf "%.1f", $1/1000000}' || echo 0; }

if [ "${1:-}" = "--list" ]; then
  git -C "$main_repo" fetch -q origin goat2 2>/dev/null || true
  printf "%-34s %8s %8s %-6s %s\n" WORKTREE TARGET_GB AGE_D MERGED BRANCH
  for d in "$HOME"/Developer/goat2_*; do
    [ -f "$d/.git" ] || continue
    age=$(( ( $(date +%s) - $(git -C "$d" log -1 --format=%ct 2>/dev/null || date +%s) ) / 86400 ))
    br="$(git -C "$d" symbolic-ref -q --short HEAD 2>/dev/null || echo detached)"
    if git -C "$d" merge-base --is-ancestor HEAD origin/goat2 2>/dev/null; then m=yes; else m=no; fi
    printf "%-34s %8s %8s %-6s %s\n" "${d/#$HOME/~}" "$(size_gb "$d/target")" "$age" "$m" "$br"
  done
  exit 0
fi

target="${1:?usage: sweep-lane.sh --list | <worktree> [--yes]}"
apply="${2:-}"
path="$(cd "$target" 2>/dev/null && pwd -P)" || { echo "sweep-lane: no such folder: $target" >&2; exit 1; }
name="$(basename "$path")"
refuse() { echo "sweep-lane: REFUSED ($name): $*" >&2; exit 1; }

case "$path" in "$HOME"/Developer/goat2_*) ;; *) refuse "only ~/Developer/goat2_<lane> folders";; esac
case "$protected" in *" $name "*) refuse "protected folder";; esac
[ -f "$path/.git" ] || refuse "not a linked git worktree"
[ "$(git -C "$path" rev-parse --git-common-dir)" != "$(git -C "$path" rev-parse --git-dir)" ] \
  || refuse "not a linked git worktree"
[ -z "$(git -C "$path" status --porcelain)" ] || refuse "uncommitted or untracked files (git status)"
if git -C "$path" rev-parse -q --verify '@{u}' >/dev/null 2>&1; then
  [ -z "$(git -C "$path" rev-list '@{u}..HEAD')" ] || refuse "commits not pushed to its upstream"
else
  git -C "$path" fetch -q origin 2>/dev/null || true
  [ -z "$(git -C "$path" rev-list HEAD --not --remotes)" ] || refuse "commits on no remote branch"
fi
if command -v lsof >/dev/null 2>&1 && lsof -d cwd -Fn 2>/dev/null | grep -qF "n$path"; then
  refuse "a process is running inside it (lsof cwd)"
fi

lane="${name#goat2_}"
scratch="$HOME/.cache/goat2/scratch/$lane"
echo "sweep-lane: $name is clean and pushed"
echo "  worktree   ${path/#$HOME/~}  (target $(size_gb "$path/target") GB, node_modules $(size_gb "$path/node_modules") GB)"
[ -d "$scratch" ] && echo "  scratch    ${scratch/#$HOME/~}  ($(size_gb "$scratch") GB)"

if [ "$apply" != "--yes" ]; then
  echo "dry run: nothing removed. Re-run with --yes to remove the worktree and its scratch folder."
  exit 0
fi

git -C "$main_repo" worktree remove "$path"
[ -d "$scratch" ] && rm -rf "$scratch"
if command -v kache >/dev/null 2>&1 && kache clean --help 2>/dev/null | grep -q -- "--orphans"; then
  kache clean --orphans --yes >/dev/null 2>&1 || true
fi
echo "sweep-lane: removed $name (branch kept on origin)"

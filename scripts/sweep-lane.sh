#!/usr/bin/env bash
# End a GOAT 2 lane's disk footprint (AGENTS.md "Worktrees, disk and caches" §5).
#
#   scripts/sweep-lane.sh --list                       # every goat2_* worktree: target size, age, merged?
#   scripts/sweep-lane.sh ~/Developer/goat2_<lane>     # dry run: what would go, or why it refuses
#   scripts/sweep-lane.sh ~/Developer/goat2_<lane> --yes
#   scripts/sweep-lane.sh ~/.goat2/worktrees/goat2/goat2_<lane>-<id> [--yes]   # a GOAT-managed lane worktree
#
# Removes only a clean, fully pushed lane worktree (its target/ and node_modules/ go with it), the
# lane's scratch folder, and kache's record of the deleted target. It never touches the merge
# checkout, the owner/review/devbuild worktrees, branches, the kache store or the pnpm store.
# Lane worktrees live in ~/Developer/goat2_<lane> (older lanes) or in GOAT's managed worktrees folder
# (~/.goat2*/worktrees/<project>/goat2_<lane>-<id>, ~/.goat/<channel>/worktrees/...). GOAT's own worktree.remove
# refuses a managed worktree whose repository is not a registered project, as GOAT 1 does, which is the case on
# headless lane hosts (MERGE_BACKLOG 3B.2), so this script takes both. A worktree is removed through its own
# repository (~/Developer/goat on Macs, ~/Developer/goat2 on the cloud lane VMs, or any other checkout whose origin is
# the goat repository).
set -euo pipefail
# Rules come from origin/goat2, never from a stale checkout (scripts/lib/ops-fresh.sh).
if [ -f "$(dirname "$0")/lib/ops-fresh.sh" ]; then . "$(dirname "$0")/lib/ops-fresh.sh"; ops_fresh_guard "$0" "$@"; fi

protected=" goat2 goat2_owner goat2_review goat2_shard goat2_devbuild goat2-design "
# The target is resolved with pwd -P, so compare it with the physical HOME (macOS: /var is /private/var).
home_real="$(cd "$HOME" 2>/dev/null && pwd -P)" || home_real="$HOME"

size_gb() { [ -d "$1" ] && du -sk "$1" 2>/dev/null | awk '{printf "%.1f", $1/1000000}' || echo 0; }
# lane_folders: every lane worktree folder this script may sweep (existing ones only).
lane_folders() {
  local d
  for d in "$HOME"/Developer/goat2_* "$HOME"/.goat2*/worktrees/*/goat2_* "$HOME"/.goat/*/worktrees/*/goat2_*; do
    [ -f "$d/.git" ] && echo "$d"
  done
  return 0
}
# in_lane_root <path>: the path is a lane folder by location (a ~/Developer/goat2_* folder, or a goat2_* folder
# directly inside a project folder of a GOAT managed worktrees folder).
in_lane_root() {
  case "$1" in
    "$home_real"/Developer/goat2_*/*) return 1 ;;
    "$home_real"/Developer/goat2_*) return 0 ;;
  esac
  case "$(dirname "$(dirname "$1")")" in
    "$home_real"/.goat2*/worktrees | "$home_real"/.goat/*/worktrees) case "$(basename "$1")" in goat2_*) return 0 ;; esac ;;
  esac
  return 1
}

if [ "${1:-}" = "--list" ]; then
  printf "%-60s %8s %8s %-6s %s\n" WORKTREE TARGET_GB AGE_D MERGED BRANCH
  fetched=" "
  while IFS= read -r d; do
    common="$(git -C "$d" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
    case "$fetched" in *" $common "*) ;; *) git -C "$d" fetch -q origin goat2 2>/dev/null || true; fetched="$fetched$common " ;; esac
    age=$(( ( $(date +%s) - $(git -C "$d" log -1 --format=%ct 2>/dev/null || date +%s) ) / 86400 ))
    br="$(git -C "$d" symbolic-ref -q --short HEAD 2>/dev/null || echo detached)"
    if git -C "$d" merge-base --is-ancestor HEAD origin/goat2 2>/dev/null; then m=yes; else m=no; fi
    printf "%-60s %8s %8s %-6s %s\n" "${d/#$HOME/~}" "$(size_gb "$d/target")" "$age" "$m" "$br"
  done < <(lane_folders)
  exit 0
fi

target="${1:?usage: sweep-lane.sh --list | <worktree> [--yes]}"
apply="${2:-}"
path="$(cd "$target" 2>/dev/null && pwd -P)" || { echo "sweep-lane: no such folder: $target" >&2; exit 1; }
name="$(basename "$path")"
refuse() { echo "sweep-lane: REFUSED ($name): $*" >&2; exit 1; }

in_lane_root "$path" || refuse "only ~/Developer/goat2_<lane> or GOAT-managed goat2_<lane>-<id> worktree folders"
# A managed folder is the branch name, cut short, plus "-<16 hex id>": goat2_review-<id> is still goat2_review.
base="$name"; [[ "$base" =~ ^(.+)-[0-9a-f]{16}$ ]] && base="${BASH_REMATCH[1]}"
case "$protected" in *" $name "* | *" $base "*) refuse "protected folder";; esac
[ -f "$path/.git" ] || refuse "not a linked git worktree"
[ "$(git -C "$path" rev-parse --git-common-dir)" != "$(git -C "$path" rev-parse --git-dir)" ] \
  || refuse "not a linked git worktree"
common="$(git -C "$path" rev-parse --path-format=absolute --git-common-dir)"
main_repo="$(git -C "$common/.." rev-parse --show-toplevel 2>/dev/null)" || refuse "its repository ($common) has no checkout"
# Only lane worktrees of a GOAT checkout: ~/Developer/goat (Macs), ~/Developer/goat2 (cloud lane VMs), or a checkout
# anywhere else whose origin is the goat repository (one Linux lane machine keeps it in ~/goat; coordinator
# 2026-12-04). The folders are compared as the same folder (-ef), not as text: git may record the path in another
# case (/Users/x/developer/goat2 on APFS). The origin URL is read, never printed (a URL can carry credentials); its
# last path part without .git must be "goat" (git@github.com:goat-si/goat.git, https://.../goat, <relay>/goat.git).
origin_is_goat() {
  local url
  url="$(git -C "$main_repo" config --get remote.origin.url 2>/dev/null)" || return 1
  url="${url%/}"
  url="${url%.git}"
  [ "${url##*[/:]}" = goat ]
}
[ "$main_repo" -ef "$HOME/Developer/goat" ] || [ "$main_repo" -ef "$HOME/Developer/goat2" ] || origin_is_goat ||
  refuse "its repository is $main_repo, not ~/Developer/goat or ~/Developer/goat2, and its origin is not the goat repository"
[ -z "$(git -C "$path" status --porcelain)" ] || refuse "uncommitted or untracked files (git status)"
# Pushed = HEAD (so every commit under it) is on some origin branch, read from origin now. The checkout's own
# remote-tracking refs are not enough: the lane VMs' clones fetch +refs/heads/goat2 only, so a lane commit on its own
# branch looked unpushed (owner 2026-12-04). origin's heads come from ls-remote (no objects; origin has ~470 heads,
# fetching them all took minutes). HEAD is pushed when a head is HEAD, or a head already here contains it, or the
# origin branch of the same name, fetched alone into a private ref that is dropped right after, contains it.
# The heads already here are found with one cat-file and checked with one rev-list (HEAD minus every such head is
# empty), so the cost does not grow with the number of origin branches: two git calls per head took over 20 minutes
# for 549 heads on a loaded lane VM (coordinator 2026-12-04).
heads="$(git -C "$path" ls-remote --heads origin 2>/dev/null)" || refuse "cannot reach origin to check that its commits are pushed"
head_sha="$(git -C "$path" rev-parse HEAD)"
pushed=""
if grep -q "^$head_sha	" <<<"$heads"; then pushed=1; fi
if [ -z "$pushed" ]; then
  here="$(cut -f1 <<<"$heads" | git -C "$path" cat-file --batch-check='%(objectname) %(objecttype)' 2>/dev/null |
    awk '$2 == "commit" { print "^" $1 }')" || here=""
  if [ -n "$here" ] && left="$(git -C "$path" rev-list -n 1 --stdin "$head_sha" <<<"$here")" && [ -z "$left" ]; then
    pushed=1
  fi
fi
branch="$(git -C "$path" symbolic-ref -q --short HEAD 2>/dev/null || true)"
if [ -z "$pushed" ] && [ -n "$branch" ] && grep -q "	refs/heads/$branch$" <<<"$heads"; then
  ns="refs/goat2-sweep/$$"
  if git -C "$path" fetch -q --no-tags origin "+refs/heads/$branch:$ns" 2>/dev/null &&
    git -C "$path" merge-base --is-ancestor HEAD "$ns"; then
    pushed=1
  fi
  git -C "$path" update-ref -d "$ns" 2>/dev/null || true
fi
[ -n "$pushed" ] || refuse "commits on no origin branch"
if command -v lsof >/dev/null 2>&1 && lsof -d cwd -Fn 2>/dev/null | grep -qF "n$path"; then
  refuse "a process is running inside it (lsof cwd)"
fi

# The lane's scratch folder is ~/.cache/goat2/scratch/<lane>. Only a ~/Developer/goat2_<lane> folder names its lane.
# A managed folder's name is cut short and its branch may be another lane's, so its scratch is never removed here.
lane=""; managed_note=""
case "$path" in
  "$home_real"/Developer/goat2_*) lane="${name#goat2_}" ;;
  *) managed_note="scratch is not removed for a GOAT-managed worktree: remove ~/.cache/goat2/scratch/<lane> yourself if it is this lane's" ;;
esac
scratch=""
[[ "$lane" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] && scratch="$HOME/.cache/goat2/scratch/$lane"
echo "sweep-lane: $name is clean and pushed"
echo "  worktree   ${path/#$HOME/~}  (target $(size_gb "$path/target") GB, node_modules $(size_gb "$path/node_modules") GB)"
if [ -n "$scratch" ] && [ -d "$scratch" ]; then echo "  scratch    ${scratch/#$HOME/~}  ($(size_gb "$scratch") GB)"; fi
if [ -n "$managed_note" ]; then echo "  $managed_note"; fi

if [ "$apply" != "--yes" ]; then
  echo "dry run: nothing removed. Re-run with --yes to remove the worktree and its scratch folder."
  exit 0
fi

git -C "$main_repo" worktree remove "$path"
if [ -n "$scratch" ] && [ -d "$scratch" ]; then rm -rf "$scratch"; fi
if command -v kache >/dev/null 2>&1 && kache clean --help 2>/dev/null | grep -q -- "--orphans"; then
  kache clean --orphans --yes >/dev/null 2>&1 || true
fi
echo "sweep-lane: removed $name (branch kept on origin)"

#!/usr/bin/env bash
# Dispatch the full CI suite (ci.yml lane=full, or one narrower lane) on an exact goat2 commit.
#
# usage: scripts/ci-full.sh [<sha>|<ref>] [--lane full|rust|web|render|mobile|pen|login|mesh|windows[,lane...]]
#   default commit: origin/goat2 after a fetch.
#
# Push runs on goat2 carry only the fast checks; a release needs a green lane=full run on its exact SHA
# (scripts/goat2-release.ts REQUIRED_CI_JOBS, goat2-release.yml prepare; docs/RELEASE.md "Full CI before a release").
# workflow_dispatch runs a ref's head, never a bare SHA, and goat2's head moves every few minutes, so the commit gets
# its own branch ci/full-<sha12>: no push or pull_request workflow listens there, and the run's head_sha is exactly the
# commit. Delete the branch once the run has finished (the script prints the command).
set -euo pipefail

REPO=goat-si/goat
lane=full
target=""
while [ $# -gt 0 ]; do
  case "$1" in
    --lane) lane="${2:-}"; shift 2 ;;
    --lane=*) lane="${1#--lane=}"; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) [ -z "$target" ] || { echo "ci-full: one commit only" >&2; exit 2; }; target="$1"; shift ;;
  esac
done
case "$lane" in ''|,*|*,|*,,*) echo "ci-full: invalid lane list '$lane'" >&2; exit 2 ;; esac
IFS=, read -r -a lanes <<< "$lane"
for item in "${lanes[@]}"; do
  case "$item" in full|rust|web|render|mobile|pen|login|mesh|windows) ;; *) echo "ci-full: unknown lane '$item'" >&2; exit 2 ;; esac
done

git fetch -q origin goat2
sha="$(git rev-parse --verify "${target:-origin/goat2}^{commit}")"
git merge-base --is-ancestor "$sha" origin/goat2 || { echo "ci-full: $sha is not on origin/goat2" >&2; exit 1; }

branch="ci/full-${sha:0:12}"
remote_sha="$(git ls-remote origin "refs/heads/$branch" | awk '{print $1}')"
if [ -z "$remote_sha" ]; then
  git push -q origin "$sha:refs/heads/$branch"
elif [ "$remote_sha" != "$sha" ]; then
  echo "ci-full: origin/$branch exists at $remote_sha, not $sha" >&2
  exit 1
fi
# The dispatch below targets $REPO: make sure that repository (not just whatever origin points at) has the branch at
# exactly this commit, so the run can never be for another SHA.
repo_sha="$(gh api "repos/$REPO/git/ref/heads/$branch" --jq .object.sha 2>/dev/null || true)"
[ "$repo_sha" = "$sha" ] || { echo "ci-full: $REPO has $branch at '${repo_sha:-nothing}', not $sha (is origin $REPO?)" >&2; exit 1; }

# A commit from before the lanes existed has a ci.yml without the lane input, and that file runs every job anyway.
for item in "${lanes[@]}"; do
  lane_args=(-f "lane=$item")
  if ! git show "$sha:.github/workflows/ci.yml" | grep '^      lane:$' >/dev/null; then
    [ "$item" = full ] || { echo "ci-full: $sha's ci.yml has no lanes; only --lane full applies" >&2; exit 2; }
    lane_args=()
  fi
  echo "dispatching ci.yml lane=$item on $sha (branch $branch)"
  gh workflow run ci.yml -R "$REPO" --ref "$branch" "${lane_args[@]}"
done
echo "find runs: gh run list -R $REPO --workflow ci.yml --branch $branch --event workflow_dispatch"
echo "after it:  git push origin --delete $branch"

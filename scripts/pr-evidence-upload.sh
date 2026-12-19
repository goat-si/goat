#!/usr/bin/env bash
set -euo pipefail
# Runs on macOS /bin/bash 3.2: under set -u, bash < 4.4 treats an empty "${arr[@]}" as unbound,
# so every array expansion that can be empty uses ${arr[@]+"${arr[@]}"}.
# Bash 3.2 (and bash without inherit_errexit) also clears set -e inside command substitutions
# $(...), so asset_commit checks every command's exit status explicitly and main verifies both
# the return status and remote reachability before rewriting the PR description.

is_retryable_push_error() {
  case "$1" in
    *'[rejected]'*|*'non-fast-forward'*|*'fetch first'*|*'cannot lock ref'*|*'failed to lock'*|*'reference already exists'*)
      return 0 ;;
    *)
      return 1 ;;
  esac
}

# Create a descendant of the asset branch using a private index, never the caller's index.
# Retries a rejected push a bounded number of times on top of the latest remote tip.
asset_commit() {
  local remote=$1 number=$2 index=$3
  shift 3
  local max_attempts=5 attempt=1 rc parent tree commit file name blob path short push_err push_rc
  short=$(git rev-parse --short=12 HEAD) || return 1
  while [ "$attempt" -le "$max_attempts" ]; do
    parent=''
    rc=0
    git ls-remote --exit-code --heads "$remote" refs/heads/pr-assets >/dev/null || rc=$?
    if [ "$rc" -eq 0 ]; then
      git fetch -q "$remote" refs/heads/pr-assets >/dev/null || return 1
      parent=$(git rev-parse FETCH_HEAD) || return 1
      rm -f "$index"
      GIT_INDEX_FILE="$index" git read-tree "$parent^{tree}" >/dev/null || return 1
    elif [ "$rc" -eq 2 ]; then
      rm -f "$index"
      GIT_INDEX_FILE="$index" git read-tree --empty >/dev/null || return 1
    else
      echo 'Cannot read the asset branch' >&2
      return 1
    fi
    for file in "$@"; do
      name=$(basename "$file") || return 1
      name=$(printf '%s' "$name" | LC_ALL=C tr -c 'A-Za-z0-9._-' '_') || return 1
      path="pr/$number/$short-$name"
      blob=$(git hash-object -w -- "$file") || return 1
      GIT_INDEX_FILE="$index" git update-index --add --cacheinfo "100644,$blob,$path" >/dev/null || return 1
    done
    tree=$(GIT_INDEX_FILE="$index" git write-tree) || return 1
    if [ -n "$parent" ]; then
      commit=$(printf 'Add PR %s evidence\n' "$number" | git commit-tree "$tree" -p "$parent") || return 1
    else
      commit=$(printf 'Add PR %s evidence\n' "$number" | git commit-tree "$tree") || return 1
    fi
    push_rc=0
    push_err=$(LC_ALL=C git push -q "$remote" "$commit:refs/heads/pr-assets" 2>&1) || push_rc=$?
    if [ "$push_rc" -eq 0 ]; then
      printf '%s\n' "$commit"
      return 0
    fi
    if [ -n "$push_err" ]; then
      printf '%s\n' "$push_err" >&2
    fi
    if [ "$attempt" -lt "$max_attempts" ] && is_retryable_push_error "$push_err"; then
      printf 'Asset branch push rejected (attempt %s/%s); retrying on latest tip\n' "$attempt" "$max_attempts" >&2
      attempt=$((attempt + 1))
      continue
    fi
    echo "Failed to push asset commit $commit to pr-assets" >&2
    return 1
  done
  return 1
}

# Confirm that commit is reachable from refs/heads/pr-assets on remote.
verify_asset_commit() {
  local remote=$1 commit=$2 ls_out remote_tip
  [[ "$commit" =~ ^[0-9a-fA-F]{40,64}$ ]] || {
    echo "Invalid asset commit id: $commit" >&2
    return 1
  }
  if ! ls_out=$(git ls-remote --exit-code --heads "$remote" refs/heads/pr-assets); then
    echo "Asset branch pr-assets not found on $remote" >&2
    return 1
  fi
  remote_tip=$(printf '%s\n' "$ls_out" | awk '$2 == "refs/heads/pr-assets" { print $1; exit }')
  if [ -z "$remote_tip" ]; then
    echo "Asset branch pr-assets not found on $remote" >&2
    return 1
  fi
  if [ "$remote_tip" = "$commit" ]; then
    return 0
  fi
  # Another lane may have pushed a descendant commit after ours; confirm ancestry.
  if git fetch -q "$remote" refs/heads/pr-assets >/dev/null \
    && git merge-base --is-ancestor "$commit" FETCH_HEAD 2>/dev/null; then
    return 0
  fi
  echo "Asset commit $commit is not reachable from pr-assets on $remote" >&2
  return 1
}

main() (
  local repo=goat-si/goat remote number file ext size name short commit evidence_tmp
  local usage='Usage: pr-evidence-upload.sh [--repo owner/repo] <pr-number> <image-or-video>...'
  if [ "${1:-}" = --repo ]; then
    [ "$#" -ge 2 ] || { echo "$usage" >&2; return 1; }
    repo=$2; shift 2
  fi
  number=${1:-}; [ "$#" -gt 0 ] && shift
  [[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || { echo 'Invalid repository' >&2; return 1; }
  [[ "$number" =~ ^[1-9][0-9]*$ ]] && [ "$#" -gt 0 ] || { echo "$usage" >&2; return 1; }
  local -a names=()
  for file in "$@"; do
    [ -f "$file" ] && [ -r "$file" ] || { echo "Unreadable file: $file" >&2; return 1; }
    ext=${file##*.}; ext=$(printf '%s' "$ext" | tr '[:upper:]' '[:lower:]')
    case "$ext" in png|jpg|jpeg|gif|webp|mp4|mov) ;; *) echo "Unsupported file: $file" >&2; return 1 ;; esac
    size=$(wc -c < "$file")
    [ "$size" -le 10485760 ] && [ "$size" -gt 0 ] || { echo "File must be 1 byte to 10 MiB: $file" >&2; return 1; }
    # Same sanitizing as asset_commit; printf '%s' keeps basename's newline out of tr.
    name=$(basename "$file"); name=$(printf '%s' "$name" | LC_ALL=C tr -c 'A-Za-z0-9._-' '_')
    for existing in ${names[@]+"${names[@]}"}; do [ "$existing" != "$name" ] || { echo "Duplicate asset name: $name" >&2; return 1; }; done
    names+=("$name")
  done
  evidence_tmp=$(mktemp -d "${TMPDIR:-/tmp}/goat-pr-evidence.XXXXXXXX")
  trap 'rm -rf "$evidence_tmp"' EXIT
  # Obtain the PR body before publishing any assets.
  gh pr view "$number" --repo goat-si/goat --json body --jq .body > "$evidence_tmp/body"
  remote="https://github.com/$repo.git"
  short=$(git rev-parse --short=12 HEAD)
  commit=$(asset_commit "$remote" "$number" "$evidence_tmp/index" "$@") || return 1
  verify_asset_commit "$remote" "$commit" || return 1
  python3 - "$evidence_tmp/body" "$evidence_tmp/new-body" "$repo" "$commit" "$number" "$short" ${names[@]+"${names[@]}"} <<'PY'
import pathlib, re, sys
src, dst, repo, commit, number, short, *names = sys.argv[1:]
body = pathlib.Path(src).read_text()
lines = ['## Screenshots', '']
for name in names:
    url = f'https://raw.githubusercontent.com/{repo}/{commit}/pr/{number}/{short}-{name}'
    prefix = '' if name.lower().endswith(('.mp4', '.mov')) else '!'
    lines.append(f'{prefix}[{name}]({url})')
section = '\n'.join(lines) + '\n\n'
pattern = r'(?m)^## Screenshots[ \t]*\r?\n[\s\S]*?(?=^## [^#]|\Z)'
if re.search(pattern, body):
    body = re.sub(pattern, lambda _: section, body, count=1)
else:
    body = body.rstrip() + '\n\n' + section
pathlib.Path(dst).write_text(body)
PY
  gh pr edit "$number" --repo goat-si/goat --body-file "$evidence_tmp/new-body"
  printf 'Evidence commit: %s\n' "$commit"
)
if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi

#!/usr/bin/env bash
set -euo pipefail
# Runs on macOS /bin/bash 3.2: under set -u, bash < 4.4 treats an empty "${arr[@]}" as unbound,
# so every array expansion that can be empty uses ${arr[@]+"${arr[@]}"}.

# Create a descendant of the asset branch using a private index, never the caller's index.
asset_commit() {
  local remote=$1 number=$2 index=$3 parent='' tree commit file name blob path short
  shift 3
  local rc
  rc=0
  git ls-remote --exit-code --heads "$remote" refs/heads/pr-assets >/dev/null || rc=$?
  if [ "$rc" -eq 0 ]; then
    git fetch -q "$remote" refs/heads/pr-assets
    parent=$(git rev-parse FETCH_HEAD)
    GIT_INDEX_FILE="$index" git read-tree "$parent^{tree}"
  elif [ "$rc" -eq 2 ]; then
    GIT_INDEX_FILE="$index" git read-tree --empty
  else
    echo 'Cannot read the asset branch' >&2; return 1
  fi
  short=$(git rev-parse --short=12 HEAD)
  for file in "$@"; do
    name=$(basename "$file")
    name=$(printf '%s' "$name" | LC_ALL=C tr -c 'A-Za-z0-9._-' '_')
    path="pr/$number/$short-$name"
    blob=$(git hash-object -w -- "$file")
    GIT_INDEX_FILE="$index" git update-index --add --cacheinfo "100644,$blob,$path"
  done
  tree=$(GIT_INDEX_FILE="$index" git write-tree)
  if [ -n "$parent" ]; then
    commit=$(printf 'Add PR %s evidence\n' "$number" | git commit-tree "$tree" -p "$parent")
  else
    commit=$(printf 'Add PR %s evidence\n' "$number" | git commit-tree "$tree")
  fi
  git push -q "$remote" "$commit:refs/heads/pr-assets"
  printf '%s\n' "$commit"
}

main() (
  local repo=goat-si/goat number file ext size name short commit evidence_tmp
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
  short=$(git rev-parse --short=12 HEAD)
  commit=$(asset_commit "https://github.com/$repo.git" "$number" "$evidence_tmp/index" "$@")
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

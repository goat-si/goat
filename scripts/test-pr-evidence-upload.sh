#!/usr/bin/env bash
set -euo pipefail
root=$(git rev-parse --show-toplevel)
scratch=$(mktemp -d "${TMPDIR:-/tmp}/goat-pr-evidence-test.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
git init -q --bare "$scratch/remote.git"
git init -q "$scratch/work"
cd "$scratch/work"
git config user.name 'Evidence Test'
git config user.email 'evidence@example.invalid'
printf 'base\n' > base
git add base
git commit -qm base
printf 'staged\n' > staged
git add staged
before=$(git write-tree)
printf 'first\n' > one.png
printf 'second\n' > two.jpg
# shellcheck disable=SC1091
source "$root/scripts/pr-evidence-upload.sh"
a=$(asset_commit "$scratch/remote.git" 42 "$scratch/index1" one.png)
b=$(asset_commit "$scratch/remote.git" 43 "$scratch/index2" two.jpg)
[ "$(git write-tree)" = "$before" ]
[ "$(git rev-parse "$b^" )" = "$a" ]
short=$(git rev-parse --short=12 HEAD)
[ "$(git show "$b:pr/42/$short-one.png")" = first ]
[ "$(git show "$b:pr/43/$short-two.jpg")" = second ]
printf 'asset commit tests passed\n'

# Run the script's entry point (argument validation, git plumbing, body rewrite) end to end.
# A fake gh stands in for GitHub and url.insteadOf sends the asset push to a local bare repo,
# so nothing touches the network.
mkdir -p "$scratch/bin" sub
cat > "$scratch/bin/gh" <<'GH'
#!/bin/sh
case "$1 $2" in
  'pr view') printf '## Summary\nkept\n\n## Screenshots\nold\n\n## Verification\nkept\n' ;;
  'pr edit')
    while [ "$#" -gt 0 ]; do
      if [ "$1" = --body-file ]; then cp "$2" "$EVIDENCE_TEST_BODY_OUT"; fi
      shift
    done ;;
  *) echo "fake gh: unexpected $*" >&2; exit 9 ;;
esac
GH
chmod +x "$scratch/bin/gh"
printf 'dup\n' > sub/one.png
printf 'text\n' > notes.txt

expect_failure() {
  local shell=$1 want=$2 err
  shift 2
  if err=$(PATH="$scratch/bin:$PATH" "$shell" "$root/scripts/pr-evidence-upload.sh" "$@" 2>&1 >/dev/null); then
    echo "FAIL ($shell): expected failure for: $*" >&2; exit 1
  fi
  case "$err" in
    *"$want"*) ;;
    *) printf 'FAIL (%s): expected %s, got: %s\n' "$shell" "$want" "$err" >&2; exit 1 ;;
  esac
}

run_main() {
  local shell=$1 label=$2 slug remote body
  slug=test-owner/$label
  remote="$scratch/$label.git"
  body="$scratch/$label-body.md"
  git init -q --bare "$remote"
  git config "url.$remote.insteadOf" "https://github.com/$slug.git"
  expect_failure "$shell" 'Unsupported file: notes.txt' --repo "$slug" 42 notes.txt
  expect_failure "$shell" 'Duplicate asset name: one.png' --repo "$slug" 42 one.png sub/one.png
  expect_failure "$shell" 'Usage:' --repo "$slug" 42
  expect_failure "$shell" 'Usage:' --repo
  PATH="$scratch/bin:$PATH" EVIDENCE_TEST_BODY_OUT="$body" \
    "$shell" "$root/scripts/pr-evidence-upload.sh" --repo "$slug" 42 one.png two.jpg >/dev/null
  [ "$(git --git-dir="$remote" show "pr-assets:pr/42/$short-one.png")" = first ]
  [ "$(git --git-dir="$remote" show "pr-assets:pr/42/$short-two.jpg")" = second ]
  grep -q "^!\[one.png\](https://raw.githubusercontent.com/$slug/.*/pr/42/$short-one.png)$" "$body"
  grep -q "^!\[two.jpg\](https://raw.githubusercontent.com/$slug/.*/pr/42/$short-two.jpg)$" "$body"
  grep -q '^## Verification$' "$body"
  if grep -q '^old$' "$body"; then echo "FAIL ($shell): old Screenshots section kept" >&2; exit 1; fi
  # shellcheck disable=SC2016 # expands in the child shell
  printf 'entry point passed under %s (bash %s)\n' "$shell" "$("$shell" -c 'echo "$BASH_VERSION"')"
}

run_main bash path-bash
# macOS ships bash 3.2 as /bin/bash and most agents run it; prove the script works there too.
system_major=$(/bin/bash -c 'echo "${BASH_VERSINFO[0]}"' 2>/dev/null || echo none)
if [ "$system_major" = 3 ]; then
  run_main /bin/bash system-bash
else
  printf 'skip: /bin/bash is not bash 3.x (major version %s)\n' "$system_major"
fi

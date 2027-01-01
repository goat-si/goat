#!/usr/bin/env bash
set -euo pipefail
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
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
verify_asset_commit "$scratch/remote.git" "$b"
verify_asset_commit "$scratch/remote.git" "$a"
unpushed=$(printf 'Unpushed asset\n' | git commit-tree "$before")
if verify_asset_commit "$scratch/remote.git" "$unpushed" 2>/dev/null; then
  echo 'FAIL: verify_asset_commit accepted an unpushed commit' >&2; exit 1
fi
git init -q --bare "$scratch/empty-remote.git"
if verify_asset_commit "$scratch/empty-remote.git" "$b" 2>/dev/null; then
  echo 'FAIL: verify_asset_commit accepted commit on empty remote' >&2; exit 1
fi
printf 'asset commit tests passed\n'

# Run the script's entry point (argument validation, git plumbing, body rewrite) end to end.
# A fake gh stands in for GitHub and url.insteadOf sends the asset push to a local bare repo,
# so nothing touches the network.
mkdir -p "$scratch/bin" "$scratch/race-bin" sub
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

real_git=$(command -v git)
cat > "$scratch/race-bin/git" <<GITWRAP
#!/bin/sh
set -eu
real_git='$real_git'
if [ "\${1:-}" = push ]; then
  count=0
  if [ -f "\$EVIDENCE_RACE_COUNT_FILE" ]; then
    count=\$(cat "\$EVIDENCE_RACE_COUNT_FILE")
  fi
  count=\$((count + 1))
  printf '%s\n' "\$count" > "\$EVIDENCE_RACE_COUNT_FILE"
  if [ "\${EVIDENCE_DROP_PUSH:-0}" = 1 ]; then
    exit 0
  fi
  if [ "\$count" -le "\${EVIDENCE_RACE_REJECT_COUNT:-0}" ]; then
    tip=\$("\$real_git" --git-dir="\$EVIDENCE_RACE_REMOTE" rev-parse --verify -q refs/heads/pr-assets 2>/dev/null || true)
    rm -f "\$EVIDENCE_RACE_INDEX"
    if [ -n "\$tip" ]; then
      GIT_DIR="\$EVIDENCE_RACE_REMOTE" GIT_INDEX_FILE="\$EVIDENCE_RACE_INDEX" "\$real_git" read-tree "\$tip^{tree}"
    else
      GIT_DIR="\$EVIDENCE_RACE_REMOTE" GIT_INDEX_FILE="\$EVIDENCE_RACE_INDEX" "\$real_git" read-tree --empty
    fi
    blob=\$(printf 'other lane %s\n' "\$count" | GIT_DIR="\$EVIDENCE_RACE_REMOTE" "\$real_git" hash-object -w --stdin)
    GIT_DIR="\$EVIDENCE_RACE_REMOTE" GIT_INDEX_FILE="\$EVIDENCE_RACE_INDEX" "\$real_git" update-index --add --cacheinfo "100644,\$blob,pr/99/race-\$count.png"
    tree=\$(GIT_DIR="\$EVIDENCE_RACE_REMOTE" GIT_INDEX_FILE="\$EVIDENCE_RACE_INDEX" "\$real_git" write-tree)
    if [ -n "\$tip" ]; then
      next=\$(printf 'Other lane %s\n' "\$count" | GIT_DIR="\$EVIDENCE_RACE_REMOTE" "\$real_git" commit-tree "\$tree" -p "\$tip")
    else
      next=\$(printf 'Other lane %s\n' "\$count" | GIT_DIR="\$EVIDENCE_RACE_REMOTE" "\$real_git" commit-tree "\$tree")
    fi
    "\$real_git" --git-dir="\$EVIDENCE_RACE_REMOTE" update-ref refs/heads/pr-assets "\$next"
    printf '%s\n' "\$next" > "\$EVIDENCE_RACE_TIP_FILE"
  fi
fi
exec "\$real_git" "\$@"
GITWRAP
chmod +x "$scratch/race-bin/git"
printf 'dup\n' > sub/one.png
printf 'text\n' > notes.txt

init_bare_remote() {
  local remote=$1
  git init -q --bare "$remote"
  git --git-dir="$remote" config user.name 'Evidence Test'
  git --git-dir="$remote" config user.email 'evidence@example.invalid'
}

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
  init_bare_remote "$remote"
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

  # Rejected push (branch moved twice while uploading) retries on top of the new tip and succeeds.
  local retry_slug retry_remote retry_body retry_count retry_tip retry_idx race_tip final_tip
  retry_slug=test-owner/$label-retry
  retry_remote="$scratch/$label-retry.git"
  retry_body="$scratch/$label-retry-body.md"
  retry_count="$scratch/$label-retry-count"
  retry_tip="$scratch/$label-retry-tip"
  retry_idx="$scratch/$label-retry-index"
  init_bare_remote "$retry_remote"
  git config "url.$retry_remote.insteadOf" "https://github.com/$retry_slug.git"
  PATH="$scratch/race-bin:$scratch/bin:$PATH" \
    EVIDENCE_TEST_BODY_OUT="$retry_body" \
    EVIDENCE_RACE_REMOTE="$retry_remote" \
    EVIDENCE_RACE_COUNT_FILE="$retry_count" \
    EVIDENCE_RACE_TIP_FILE="$retry_tip" \
    EVIDENCE_RACE_INDEX="$retry_idx" \
    EVIDENCE_RACE_REJECT_COUNT=2 \
    "$shell" "$root/scripts/pr-evidence-upload.sh" --repo "$retry_slug" 42 one.png two.jpg >/dev/null 2>&1
  [ "$(cat "$retry_count")" -eq 3 ]
  race_tip=$(cat "$retry_tip")
  final_tip=$(git --git-dir="$retry_remote" rev-parse refs/heads/pr-assets)
  [ "$(git --git-dir="$retry_remote" rev-parse "$final_tip^")" = "$race_tip" ]
  [ "$(git --git-dir="$retry_remote" show 'pr-assets:pr/99/race-1.png')" = 'other lane 1' ]
  [ "$(git --git-dir="$retry_remote" show 'pr-assets:pr/99/race-2.png')" = 'other lane 2' ]
  [ "$(git --git-dir="$retry_remote" show "pr-assets:pr/42/$short-one.png")" = first ]
  [ "$(git --git-dir="$retry_remote" show "pr-assets:pr/42/$short-two.jpg")" = second ]
  grep -q "^!\[one.png\](https://raw.githubusercontent.com/$retry_slug/$final_tip/pr/42/$short-one.png)$" "$retry_body"
  grep -q "^!\[two.jpg\](https://raw.githubusercontent.com/$retry_slug/$final_tip/pr/42/$short-two.jpg)$" "$retry_body"

  # Persistent non-fast-forward rejections exhaust bounded retries, exit non-zero, and leave PR body untouched.
  local fail_slug fail_remote fail_body fail_count fail_tip fail_idx attempts
  fail_slug=test-owner/$label-fail
  fail_remote="$scratch/$label-fail.git"
  fail_body="$scratch/$label-fail-body.md"
  fail_count="$scratch/$label-fail-count"
  fail_tip="$scratch/$label-fail-tip"
  fail_idx="$scratch/$label-fail-index"
  init_bare_remote "$fail_remote"
  git config "url.$fail_remote.insteadOf" "https://github.com/$fail_slug.git"
  if PATH="$scratch/race-bin:$scratch/bin:$PATH" \
    EVIDENCE_TEST_BODY_OUT="$fail_body" \
    EVIDENCE_RACE_REMOTE="$fail_remote" \
    EVIDENCE_RACE_COUNT_FILE="$fail_count" \
    EVIDENCE_RACE_TIP_FILE="$fail_tip" \
    EVIDENCE_RACE_INDEX="$fail_idx" \
    EVIDENCE_RACE_REJECT_COUNT=10 \
    "$shell" "$root/scripts/pr-evidence-upload.sh" --repo "$fail_slug" 42 one.png >/dev/null 2>&1; then
    echo "FAIL ($shell): persistent rejected push succeeded" >&2; exit 1
  fi
  if [ -e "$fail_body" ]; then
    echo "FAIL ($shell): PR body was rewritten after persistent push failure" >&2; exit 1
  fi
  attempts=$(cat "$fail_count")
  [ "$attempts" -ge 2 ] && [ "$attempts" -le 5 ]

  # Remote hook rejection fails non-zero and leaves PR body untouched.
  local hook_slug hook_remote hook_body
  hook_slug=test-owner/$label-hook
  hook_remote="$scratch/$label-hook.git"
  hook_body="$scratch/$label-hook-body.md"
  init_bare_remote "$hook_remote"
  cat > "$hook_remote/hooks/pre-receive" <<'HOOK'
#!/bin/sh
echo 'rejected by hook' >&2
exit 1
HOOK
  chmod +x "$hook_remote/hooks/pre-receive"
  git config "url.$hook_remote.insteadOf" "https://github.com/$hook_slug.git"
  if PATH="$scratch/bin:$PATH" EVIDENCE_TEST_BODY_OUT="$hook_body" \
    "$shell" "$root/scripts/pr-evidence-upload.sh" --repo "$hook_slug" 42 one.png >/dev/null 2>&1; then
    echo "FAIL ($shell): hook-rejected push succeeded" >&2; exit 1
  fi
  if [ -e "$hook_body" ]; then
    echo "FAIL ($shell): PR body was rewritten after hook-rejected push" >&2; exit 1
  fi

  # If the asset commit is not reachable on the remote, exit non-zero and leave PR body untouched.
  local drop_slug drop_remote drop_body drop_count
  drop_slug=test-owner/$label-drop
  drop_remote="$scratch/$label-drop.git"
  drop_body="$scratch/$label-drop-body.md"
  drop_count="$scratch/$label-drop-count"
  init_bare_remote "$drop_remote"
  git config "url.$drop_remote.insteadOf" "https://github.com/$drop_slug.git"
  if PATH="$scratch/race-bin:$scratch/bin:$PATH" \
    EVIDENCE_TEST_BODY_OUT="$drop_body" \
    EVIDENCE_RACE_REMOTE="$drop_remote" \
    EVIDENCE_RACE_COUNT_FILE="$drop_count" \
    EVIDENCE_DROP_PUSH=1 \
    "$shell" "$root/scripts/pr-evidence-upload.sh" --repo "$drop_slug" 42 one.png >/dev/null 2>&1; then
    echo "FAIL ($shell): unreachable asset commit succeeded" >&2; exit 1
  fi
  if [ -e "$drop_body" ]; then
    echo "FAIL ($shell): PR body was rewritten for unreachable asset commit" >&2; exit 1
  fi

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

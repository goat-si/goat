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

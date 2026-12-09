#!/usr/bin/env bash
# Harness for prune_android_outputs (scripts/lib/android-outputs.sh), the cleanup scripts/android-build.sh runs after
# every build. 2026-12-09: alphabetical "ls | head -n -5" deleted the build just produced because its name sorted
# first; the newest outputs by mtime must stay, and the current run's output always stays.
# usage: scripts/test-android-outputs.sh [<library under test>]
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LIB="${1:-$ROOT/scripts/lib/android-outputs.sh}"
# shellcheck source-path=SCRIPTDIR source=lib/android-outputs.sh
. "$LIB"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
FAILS=0
ok() { echo "ok   $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }

# seed <base> <name> <touch -t stamp>: an output folder with one APK, last modified at stamp
seed() { mkdir -p "$1/$2"; : > "$1/$2/app.apk"; touch -t "$3" "$1/$2"; }
listing() { find "$1" -mindepth 1 -maxdepth 1 -exec basename {} \; | sort | tr "\n" " "; }

# 1. Seven outputs; the newest (the current run) sorts first by name and the oldest sorts last.
B="$WORK/one"
seed "$B" 0aaaaaaaaaa 202612091200   # current run, newest
seed "$B" 1bbbbbbbbbb 202612081200
seed "$B" 2cccccccccc 202612071200
seed "$B" 3dddddddddd 202612061200
seed "$B" 4eeeeeeeeee 202612051200
seed "$B" 5ffffffffff 202612011200   # oldest two go
seed "$B" fffffffffff 202611301200
prune_android_outputs "$B" 5 "$B/0aaaaaaaaaa"
got=$(listing "$B")
[ "$got" = "0aaaaaaaaaa 1bbbbbbbbbb 2cccccccccc 3dddddddddd 4eeeeeeeeee " ] && ok "keeps the newest 5 by mtime" || fail "keeps the newest 5 by mtime (left: $got)"

# 2. The current run's folder stays even when its mtime is old (a rebuild of an older commit).
B="$WORK/two"
seed "$B" zzzzzzzzzzz 202601011200   # current run, oldest mtime, last by name
for i in 1 2 3 4 5 6; do seed "$B" "n$i" "2026120${i}1200"; done
prune_android_outputs "$B" 5 "$B/zzzzzzzzzzz"
got=$(listing "$B")
[ "$got" = "n3 n4 n5 n6 zzzzzzzzzzz " ] && ok "never removes the current run's output" || fail "never removes the current run's output (left: $got)"

# 3. Five or fewer: nothing is removed; a missing base is not an error.
B="$WORK/three"
for i in 1 2 3; do seed "$B" "k$i" "2026120${i}1200"; done
prune_android_outputs "$B" 5 "$B/k1"
got=$(listing "$B")
[ "$got" = "k1 k2 k3 " ] && ok "keeps everything at or under the limit" || fail "keeps everything at or under the limit (left: $got)"
prune_android_outputs "$WORK/missing" 5 "" && ok "missing base is fine" || fail "missing base is fine"

if [ "$FAILS" -gt 0 ]; then echo "test-android-outputs: $FAILS failure(s)"; exit 1; fi
echo "test-android-outputs: all passed"

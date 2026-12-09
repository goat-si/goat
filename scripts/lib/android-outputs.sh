#!/usr/bin/env bash
# Sourced by scripts/android-build.sh (and scripts/test-android-outputs.sh).

# prune_android_outputs <base> <keep> [<current>]: keep the <keep> most recently modified entries of <base> and remove
# the rest. <current>, the folder this run just produced, always stays and counts toward <keep>. Names are commit SHAs
# or build ids, so their order says nothing about age: sort by mtime (ls -t, newest first).
prune_android_outputs() {
  local base=$1 keep=$2 current=${3-} kept=0 name
  [ -d "$base" ] || return 0
  if [ -n "$current" ] && [ -e "$current" ]; then kept=1; fi
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    if [ -n "$current" ] && [ "$base/$name" -ef "$current" ]; then continue; fi
    if [ "$kept" -lt "$keep" ]; then
      kept=$((kept + 1))
    else
      rm -rf -- "${base:?}/$name"
    fi
  done < <(ls -1t -- "$base")
}

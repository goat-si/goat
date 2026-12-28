#!/usr/bin/env bash
# Fails when goat2-host's debug symbols cannot name a source line, so a release never archives a .dSYM that gives function
# names only. build-dev-app.sh runs it when GOAT2_KEEP_HOST_DSYM=1, which the macOS release job sets.
#
#   bash scripts/release/check-host-dsym.sh <goat2-host>      (reads <goat2-host>.dSYM)
#
# It looks up goat2_host::main, because a .dSYM can hold the standard library's lines and still have none of ours. Why
# lines went missing before: crates/goat2-host/build.rs.
set -euo pipefail
bin="${1:?usage: check-host-dsym.sh <goat2-host>}"
dwarf="$(find -L "$bin.dSYM/Contents/Resources/DWARF" -type f 2>/dev/null | head -n 1)"
[ -n "$dwarf" ] || { echo "check-host-dsym: $bin.dSYM is missing or empty" >&2; exit 1; }
# The function itself in either of rustc's name manglings. main's closures and the data that tracing keeps for it
# (main::__CALLSITE, which has no line) carry longer names. awk reads all of nm's output, so nm never dies of SIGPIPE.
address="$(nm "$dwarf" | awk '$2 ~ /^[tT]$/ && $3 ~ /10goat2_host4main(17h[0-9a-f]+E)?$/ && !found { found = $1 } END { print found }')"
[ -n "$address" ] || { echo "check-host-dsym: no goat2_host::main in $dwarf" >&2; exit 1; }
place="$(atos -o "$dwarf" -arch arm64 "0x$address")"
if ! printf '%s\n' "$place" | grep -Eq '\(main\.rs:[1-9][0-9]*\)'; then
  echo "check-host-dsym: the symbols of $bin have no line numbers (goat2_host::main resolves to '$place')" >&2
  exit 1
fi
echo "check-host-dsym: ok, $place"

#!/bin/sh
# Writes a copy of pen/ for a GOAT 2 (Dev) build into <dir>: every "goat2-pen " (the command followed by a
# space, as in advice), "goat2-pen-<" and "goat2-pen-*" (ssh alias forms) in the Go sources becomes
# goat2-dev-pen, and state.TextBinary with them; nothing else changes (URLs such as goat2-pen-relay, paths,
# protocol strings and tests keep their bytes). Build that copy with
#   -ldflags "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev"
# A Dev-linked binary built from pen/ itself refuses to start (state.CheckChannel).
#   pen/scripts/devsrc.sh <dir>
set -eu
dst="${1:?usage: devsrc.sh <dir>}"
here="$(cd "$(dirname "$0")/.." && pwd)"
# Only a folder this script made (its marker), an empty one or none is replaced.
if [ -d "$dst" ] && [ -n "$(ls -A "$dst")" ] && [ ! -e "$dst/.goat2-pen-devsrc" ]; then
	echo "devsrc.sh: $dst is not empty and was not made by devsrc.sh; give it a folder of its own" >&2
	exit 2
fi
rm -rf "$dst"
mkdir -p "$dst"
: >"$dst/.goat2-pen-devsrc"
# What the build needs and nothing else (no tests, docs, scripts or stray binaries).
(cd "$here" && tar -cf - --exclude '*_test.go' go.mod go.sum ./*.go internal install) | (cd "$dst" && tar -xf -)
# The Go sources and the service templates they embed (install/: the systemd unit's ExecStart path and the
# Go pattern that fills it change together, so they still match).
find "$dst" \( -name '*.go' -o -path "$dst/install/*" \) -type f -exec perl -pi -e 's/goat2-pen /goat2-dev-pen /g; s/goat2-pen-([<*])/goat2-dev-pen-$1/g; s#\.local/bin/goat2-pen\b#.local/bin/goat2-dev-pen#g; s/^const TextBinary = "goat2-pen" \+ ""$/const TextBinary = "goat2-dev-pen"/' {} +
grep -qx 'const TextBinary = "goat2-dev-pen"' "$dst/internal/state/names.go" || { echo "devsrc.sh: TextBinary was not rewritten" >&2; exit 1; }
if grep -rn --include='*.go' 'goat2-pen ' "$dst" >/dev/null || grep -rn 'goat2-pen ' "$dst/install" >/dev/null; then
	echo "devsrc.sh: a goat2-pen text survived the rewrite:" >&2
	grep -rn 'goat2-pen ' "$dst" --include='*.go' >&2
	grep -rn 'goat2-pen ' "$dst/install" >&2
	exit 1
fi

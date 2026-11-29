#!/bin/sh
# Builds one GOAT 2 (Dev) goat2-dev-pen for this machine (or GOOS/GOARCH) into <out>, for the Dev app bundle.
#   pen/scripts/devbuild.sh <out> [version]
set -eu
out="${1:?usage: devbuild.sh <out> [version]}"
V="${2:-dev}"
here="$(cd "$(dirname "$0")/.." && pwd)"
case "$out" in /*) ;; *) out="$(pwd)/$out" ;; esac
# Its own copy per run, so two builds at once never share one (delta review of 10162b9ddf5, P2); the
# folder is reserved new before cleanup is armed, so cleanup only ever removes what this run made.
mkdir -p "$HOME/.cache/goat2/scratch/pen"
src="$(mktemp -d "$HOME/.cache/goat2/scratch/pen/devsrc.XXXXXX")"
trap 'rm -rf "$src"' EXIT
"$here/scripts/devsrc.sh" "$src"
cd "$src"
CGO_ENABLED=0 "${GO:-go}" build -trimpath -ldflags "-s -w -X main.version=$V -X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev" -o "$out" .

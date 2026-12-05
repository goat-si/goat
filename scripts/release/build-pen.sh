#!/usr/bin/env bash
# Builds the release-channel Pen 2 node (goat2-pen) that every GOAT 2 server archive and desktop bundle ships beside
# goat2-host. Same flags as pen/scripts/build.sh, without the state.Channel -X: an empty Channel is the release node.
#
#   bash scripts/release/build-pen.sh --goos <linux|darwin|windows> --goarch <amd64|arm64> --version <semver> --out <file>
#
# Run from the repository root. Static (CGO_ENABLED=0), so the Linux binary has no glibc floor.
set -euo pipefail

usage() { echo "usage: bash scripts/release/build-pen.sh --goos <linux|darwin|windows> --goarch <amd64|arm64> --version <semver> --out <file>" >&2; exit 2; }
goos='' goarch='' version='' out=''
while [ "$#" -gt 0 ]; do
	case $1 in
	--goos | --goarch | --version | --out)
		[ "$#" -ge 2 ] || usage
		case $1 in --goos) goos=$2 ;; --goarch) goarch=$2 ;; --version) version=$2 ;; --out) out=$2 ;; esac
		shift 2
		;;
	-h | --help) usage ;;
	*) echo "build-pen.sh: unknown option $1" >&2; usage ;;
	esac
done
case $goos in linux | darwin | windows) ;; *) echo "build-pen.sh: --goos must be linux, darwin or windows (got '$goos')" >&2; exit 2 ;; esac
case $goarch in amd64 | arm64) ;; *) echo "build-pen.sh: --goarch must be amd64 or arm64 (got '$goarch')" >&2; exit 2 ;; esac
case $version in '' | *[!A-Za-z0-9._+-]*) echo "build-pen.sh: --version must be a semver (got '$version')" >&2; exit 2 ;; esac
[ -n "$out" ] || { echo "build-pen.sh: --out is required" >&2; exit 2; }
[ -f pen/go.mod ] || { echo "build-pen.sh: run from the repository root (pen/go.mod not found in $PWD)" >&2; exit 2; }
go_bin=$(command -v go || true)
[ -n "$go_bin" ] || { echo "build-pen.sh: go is not installed or not on PATH (the release workflow sets it up with actions/setup-go from pen/go.mod)" >&2; exit 1; }

case $out in /*) abs_out=$out ;; *) abs_out=$PWD/$out ;; esac
mkdir -p "$(dirname "$abs_out")"
CGO_ENABLED=0 GOOS=$goos GOARCH=$goarch "$go_bin" build -C pen -trimpath -ldflags "-s -w -X main.version=$version" -o "$abs_out" .
[ -f "$abs_out" ] || { echo "build-pen.sh: go build wrote no $abs_out" >&2; exit 1; }
chmod 755 "$abs_out"
echo "build-pen.sh: built $abs_out ($goos/$goarch, pen $version, release channel)"

#!/bin/sh
# Packages the Rust pen node (goat2-pen-rust, Phase 4a-2) for standalone downloads beside build.sh's Go ones: the binaries
# go to infra/pen-relay/public/dl/<version>/goat2-pen-rust-<os>-<arch>[.exe].gz with SHA256SUMS-rust and NOTICE-rust, and
# install-rust.sh and install-rust.ps1 go to the public folder with the relays and version filled in. The Go files
# (install.sh, install.ps1, SHA256SUMS, NOTICE, goat2-pen-*) are never touched. GOAT2_PEN_PUBLIC names another folder.
#   GOAT2_PEN_RUST_BINS=<dir> pen/scripts/build-rust.sh <version> <download relay URL> [extra relay URL]...
# <dir> holds goat2-pen-rust-<os>-<arch>[.exe] for every target in GOAT2_PEN_RUST_TARGETS (default: linux/amd64
# linux/arm64 darwin/arm64 windows/amd64 windows/arm64, the GOAT 2 release targets). Take them from the release of the
# same version (each server archive goat2-host-<os>-<arch> carries goat2-pen-rust: glibc 2.28 on Linux, Developer ID
# signed on macOS), or build one with scripts/release/build-pen-rust.sh. Each must say `pen <version>` (checked by running
# it when it runs here, and by its embedded version otherwise). Release channel only: the Rust Dev node has no installer.
set -eu

usage="usage: GOAT2_PEN_RUST_BINS=<dir> build-rust.sh <version> <download relay URL> [extra relay URL]..."
V="${1:?$usage}"
RELAY="${2:?$usage}"
shift 2
RELAYS="$RELAY"
for r in "$@"; do
	RELAYS="$RELAYS $r"
done
case $V in *[!A-Za-z0-9._+-]*) echo "build-rust.sh: the version must be a semver (got '$V')" >&2; exit 2 ;; esac
BINS="${GOAT2_PEN_RUST_BINS:?$usage}"
[ -z "${GOAT2_PEN_CHANNEL:-}" ] || { echo "build-rust.sh: only the release channel has a Rust installer (GOAT2_PEN_CHANNEL must be empty)" >&2; exit 2; }
BIN=goat2-pen-rust
TARGETS="${GOAT2_PEN_RUST_TARGETS:-linux/amd64 linux/arm64 darwin/arm64 windows/amd64 windows/arm64}"
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/.." && pwd)"
public="${GOAT2_PEN_PUBLIC:-$repo/infra/pen-relay/public}"
mkdir -p "$public"
public="$(cd "$public" && pwd)"
BINS="$(cd "$BINS" && pwd)"
# The public folder belongs to one channel (build.sh claims it in .channel); the Rust node joins the release one.
if [ -f "$public/.channel" ] && [ "$(cat "$public/.channel")" != goat2-pen ]; then
	echo "build-rust.sh: $public belongs to $(cat "$public/.channel"); give this release build its own GOAT2_PEN_PUBLIC" >&2
	exit 2
fi
claim="$(mktemp "$public/.channel.XXXXXX")"
printf '%s\n' goat2-pen >"$claim"
ln "$claim" "$public/.channel" 2>/dev/null || true
rm -f "$claim"
[ "$(cat "$public/.channel")" = goat2-pen ] || { echo "build-rust.sh: $public belongs to $(cat "$public/.channel")" >&2; exit 2; }

here_target=""
case "$(uname -s)-$(uname -m)" in
Linux-x86_64) here_target=linux/amd64 ;;
Linux-aarch64) here_target=linux/arm64 ;;
Darwin-arm64) here_target=darwin/arm64 ;;
esac
out="$public/dl/$V"
mkdir -p "$out"
# Every selected target is checked and compressed in a staging folder first; only then are those archives moved in, so
# a failure leaves the folder as it was and a narrowed GOAT2_PEN_RUST_TARGETS keeps the other targets' archives.
# A fixed folder inside the output (AGENTS.md: no random build folders), emptied first and removed at the end.
stage="$out/.build-rust"
rm -rf "$stage"
mkdir "$stage"
trap 'rm -rf "$stage"' EXIT
for target in $TARGETS; do
	case $target in linux/amd64 | linux/arm64 | darwin/arm64 | windows/amd64 | windows/arm64) ;;
	*) echo "build-rust.sh: unsupported target $target" >&2; exit 2 ;; esac
	name="$BIN-${target%/*}-${target#*/}"
	[ "${target%/*}" != windows ] || name="$name.exe"
	src="$BINS/$name"
	[ -f "$src" ] && [ ! -L "$src" ] || { echo "build-rust.sh: $src is missing (a regular goat2-pen-rust for $target)" >&2; exit 1; }
	if [ "$target" = "$here_target" ]; then
		got="$("$src" version 2>&1 || true)"
		[ "$got" = "pen $V" ] || { echo "build-rust.sh: $src version printed '$got', expected 'pen $V'" >&2; exit 1; }
	elif ! LC_ALL=C grep -aqF "$V" "$src"; then
		echo "build-rust.sh: $src does not carry version $V (build it with GOAT2_PEN_VERSION=$V)" >&2
		exit 1
	fi
	cp "$src" "$stage/$name"
	gzip -9 -n -f "$stage/$name"
done
for f in "$stage/$BIN"-*.gz; do
	mv -f "$f" "$out/"
done

cd "$out"
# Lines read "<sum>  <archive>", as SHA256SUMS; install-rust.sh and install-rust.ps1 match the line ending in " <archive>".
if command -v sha256sum >/dev/null 2>&1; then
	sha256sum "$BIN"-*.gz | sed 's/^\([0-9a-f]*\) [ *]/\1  /' >"$stage/SHA256SUMS-rust"
else
	shasum -a 256 "$BIN"-*.gz >"$stage/SHA256SUMS-rust"
fi
mv -f "$stage/SHA256SUMS-rust" SHA256SUMS-rust
{
	echo "pen (Rust, goat2-pen-rust) $V, part of GOAT (https://github.com/goat-si/goat)."
	echo
	cat "$repo/LICENSE"
	echo
	cat "$repo/NOTICE"
} >NOTICE-rust

sed -e "s|__PEN_RELAYS__|$RELAYS|" -e "s|__PEN_RELAY__|$RELAY|" -e "s|__PEN_VERSION__|$V|" -e "s|__PEN_BIN__|$BIN|" "$here/install/install-rust.sh" >"$public/install-rust.sh"
chmod 0755 "$public/install-rust.sh"
sed -e "s|__PEN_RELAYS__|$RELAYS|" -e "s|__PEN_RELAY__|$RELAY|" -e "s|__PEN_VERSION__|$V|" -e "s|__PEN_BIN__|$BIN|" "$here/install/install-rust.ps1" >"$public/install-rust.ps1"

for f in "$BIN"-*.gz; do
	bytes="$(wc -c <"$f" | tr -d ' ')"
	echo "$f $bytes bytes ($((bytes / 1024)) KiB)"
	if [ "$bytes" -ge $((25 * 1024 * 1024)) ]; then
		echo "build-rust.sh: $f is over 25 MiB" >&2
		exit 1
	fi
done

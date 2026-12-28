#!/bin/sh
# Publishes a release's goat2-pen-rust for the Pen download relay: dl/<version>/ with the archives, a signed SHA256SUMS
# and NOTICE, and install.sh and install.ps1 with the relays and version filled in.
#   GOAT2_PEN_BINS=<dir> GOAT2_PEN_SIGNING_KEY_FILE=<pem> pen/scripts/build.sh <version> <download relay URL> [extra relay URL]...
# <dir> holds goat2-pen-rust-<os>-<arch>[.exe] for every target below and THIRD-PARTY-NOTICES.txt, all from the server
# archives of the same release. The key is the release Ed25519 key install.sh pins (or GOAT2_RELEASE_ED25519_PRIVATE_KEY
# holds it). GOAT2_PEN_PUBLIC names the output folder (default infra/pen-relay/public). install.sh downloads from the first
# relay and gives installed nodes all of them.
set -eu

usage="usage: GOAT2_PEN_BINS=<dir> build.sh <version> <download relay URL> [extra relay URL]..."
fail() { echo "build.sh: $*" >&2; exit 1; }
V="${1:?$usage}"
RELAY="${2:?$usage}"
shift
RELAYS="$*"
case $V in *[!A-Za-z0-9._+-]*) fail "the version must be a semver (got '$V')" ;; esac
BIN=goat2-pen-rust
bins="$(cd "${GOAT2_PEN_BINS:?$usage}" && pwd)"
here="$(cd "$(dirname "$0")/.." && pwd)"
public="${GOAT2_PEN_PUBLIC:-$here/../infra/pen-relay/public}"
mkdir -p "$public"
public="$(cd "$public" && pwd)"
[ -s "$bins/THIRD-PARTY-NOTICES.txt" ] || fail "$bins/THIRD-PARTY-NOTICES.txt is missing (take it from the release's server archive)"

# Everything is made in a private folder and moved into place at the end, so a failure publishes nothing.
umask 077
stage="$(mktemp -d "${TMPDIR:-/tmp}/pen-publish.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
key="${GOAT2_PEN_SIGNING_KEY_FILE:-}"
if [ -z "$key" ] && [ -n "${GOAT2_RELEASE_ED25519_PRIVATE_KEY:-}" ]; then
	key="$stage/key.pem"
	printf '%s\n' "$GOAT2_RELEASE_ED25519_PRIVATE_KEY" >"$key"
fi
[ -f "$key" ] || fail "Ed25519 signing key required (set GOAT2_PEN_SIGNING_KEY_FILE or GOAT2_RELEASE_ED25519_PRIVATE_KEY)"

case "$(uname -s)-$(uname -m)" in
Linux-x86_64) runs=linux-amd64 ;;
Linux-aarch64) runs=linux-arm64 ;;
Darwin-arm64) runs=darwin-arm64 ;;
*) runs='' ;;
esac
mkdir "$stage/dl"
for target in linux-amd64 linux-arm64 darwin-arm64 windows-amd64.exe windows-arm64.exe; do
	src="$bins/$BIN-$target"
	[ -f "$src" ] || fail "$src is missing"
	if [ "$target" = "$runs" ]; then
		got="$("$src" version 2>&1 || true)"
		[ "$got" = "pen $V" ] || fail "$src version printed '$got', expected 'pen $V'"
	elif ! LC_ALL=C grep -aqF "$V" "$src"; then
		fail "$src does not carry version $V"
	fi
	gzip -9 -n -c "$src" >"$stage/dl/$BIN-$target.gz"
	bytes="$(wc -c <"$stage/dl/$BIN-$target.gz" | tr -d ' ')"
	[ "$bytes" -lt $((25 * 1024 * 1024)) ] || fail "$BIN-$target.gz is over 25 MiB"
	echo "$BIN-$target.gz $bytes bytes"
done
{
	echo "pen $V, part of GOAT (https://github.com/goat-si/goat)."
	echo
	cat "$here/../LICENSE"
	echo
	cat "$here/../NOTICE"
	echo
	cat "$bins/THIRD-PARTY-NOTICES.txt"
} >"$stage/dl/NOTICE"

# "<sum>  <archive>" lines, without the binary marker of Git Bash's sha256sum: the installers match the ending " <archive>".
if command -v sha256sum >/dev/null 2>&1; then sha256="sha256sum"; else sha256="shasum -a 256"; fi
(cd "$stage/dl" && $sha256 "$BIN"-*.gz) | sed 's/^\([0-9a-f]*\) [ *]/\1  /' >"$stage/SHA256SUMS"
# macOS has LibreSSL as openssl, and Homebrew's OpenSSL 3 (Apple silicon, then Intel) may not be on PATH.
openssl=''
for candidate in openssl /opt/homebrew/bin/openssl /opt/homebrew/opt/openssl@3/bin/openssl /usr/local/bin/openssl /usr/local/opt/openssl@3/bin/openssl; do
	if command -v "$candidate" >/dev/null 2>&1 && "$candidate" version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
		openssl="$candidate"
		break
	fi
done
if [ -n "$openssl" ]; then
	"$openssl" pkeyutl -sign -rawin -inkey "$key" -in "$stage/SHA256SUMS" -out "$stage/sig.bin"
	{ "$openssl" base64 -A -in "$stage/sig.bin"; echo; } >"$stage/SHA256SUMS.sig"
else
	python3 -I - "$key" "$stage/SHA256SUMS" "$stage/SHA256SUMS.sig" <<'PYTHON' || fail "signing needs OpenSSL 3+ or Python 3 with cryptography"
import base64, pathlib, sys
from cryptography.hazmat.primitives.serialization import load_pem_private_key
key = load_pem_private_key(pathlib.Path(sys.argv[1]).read_bytes(), password=None)
sig = key.sign(pathlib.Path(sys.argv[2]).read_bytes())
pathlib.Path(sys.argv[3]).write_text(base64.b64encode(sig).decode("ascii") + "\n", encoding="ascii")
PYTHON
fi
[ -s "$stage/SHA256SUMS.sig" ] || fail "SHA256SUMS was not signed"
mv "$stage/SHA256SUMS" "$stage/SHA256SUMS.sig" "$stage/dl/"
for script in install.sh install.ps1; do
	sed -e "s|__PEN_RELAYS__|$RELAYS|" -e "s|__PEN_RELAY__|$RELAY|" -e "s|__PEN_VERSION__|$V|" "$here/install/$script" >"$stage/$script"
done

# The version folder appears whole, and the installers name it only once it is there. A published version never changes: the
# same files again only finish a publish that stopped before the installers.
umask 022
chmod 0644 "$stage/dl"/* "$stage/install.ps1"
chmod 0755 "$stage/install.sh"
mkdir -p "$public/dl"
next="$public/.publishing"
mkdir "$next" 2>/dev/null || fail "another publish runs, or one was killed (then remove $next)"
trap 'rm -rf "$stage" "$next"' EXIT
mkdir "$next/dl"
cp "$stage/dl"/* "$next/dl/"
cp -p "$stage/install.sh" "$stage/install.ps1" "$next/"
if [ -e "$public/dl/$V" ]; then
	diff -r "$next/dl" "$public/dl/$V" >/dev/null || fail "$public/dl/$V is published already with other files"
else
	mv "$next/dl" "$public/dl/$V"
fi
mv -f "$next/install.sh" "$public/install.sh"
mv -f "$next/install.ps1" "$public/install.ps1"

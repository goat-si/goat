#!/bin/sh
# Builds pen for every release target into infra/pen-relay/public/dl/<version>/ with SHA256SUMS and
# NOTICE, and writes infra/pen-relay/public/install.sh and install.ps1 with the relays and version filled in.
# GOAT2_PEN_PUBLIC names another output folder (installcheck.sh builds into its scratch folder).
#   pen/scripts/build.sh <version> <download relay URL> [extra relay URL]...
# install.sh downloads from the first relay and gives installed nodes all of them.
set -eu

usage="usage: build.sh <version> <download relay URL> [extra relay URL]..."
V="${1:?$usage}"
RELAY="${2:-${GOAT2_PEN_RELAY:?$usage}}"
shift
if [ $# -gt 0 ]; then
	shift
fi
RELAYS="$RELAY"
for r in "$@"; do
	RELAYS="$RELAYS $r"
done
GO="${GO:-go}"
# GOAT2_PEN_CHANNEL=dev builds the GOAT 2 (Dev) node (~/.goat2-dev/pen, si.goat.goat2.dev.pen).
CHANNEL="${GOAT2_PEN_CHANNEL:-}"
# The executable and archive name follow the channel (state/names.go Binary), so a Dev install never replaces
# the release goat2-pen a release service starts.
case "$CHANNEL" in
"") BIN=goat2-pen ;;
dev) BIN=goat2-dev-pen ;;
*) echo "build.sh: GOAT2_PEN_CHANNEL must be empty or dev, got $CHANNEL" >&2; exit 2 ;;
esac
# A Dev installer reads its settings as GOAT2_DEV_PEN_*, as goat2-dev-pen does (review of 6c2bf57aa10, finding 1).
ENVPREFIX=GOAT2_PEN_
[ "$CHANNEL" = dev ] && ENVPREFIX=GOAT2_DEV_PEN_
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/.." && pwd)"
public="${GOAT2_PEN_PUBLIC:-$repo/infra/pen-relay/public}"
# Canonicalize any relative signing key file before build.sh changes working directory.
sign_key_file="${GOAT2_PEN_SIGNING_KEY_FILE:-}"
if [ -n "$sign_key_file" ]; then
	if [ ! -f "$sign_key_file" ]; then
		echo "build.sh: GOAT2_PEN_SIGNING_KEY_FILE not found: $sign_key_file" >&2
		exit 1
	fi
	sign_key_file="$(CDPATH='' cd "$(dirname "$sign_key_file")" && pwd)/$(basename "$sign_key_file")"
fi
dev_src=""
sign_dir=""
cleanup() {
	[ -z "$sign_dir" ] || rm -rf "$sign_dir"
	[ -z "$dev_src" ] || rm -rf "$dev_src"
}
trap cleanup EXIT
if [ "$CHANNEL" = dev ] && [ -z "${GOAT2_PEN_PUBLIC:-}" ]; then
	echo "build.sh: a Dev build needs its own GOAT2_PEN_PUBLIC; it would replace the release install.sh and SHA256SUMS" >&2
	exit 2
fi
# One absolute path for every check and write below, whatever the working directory (review of
# c2a49ec87ac, finding 4: a relative path was checked here and written from another directory).
mkdir -p "$public"
public="$(cd "$public" && pwd)"
# A folder built before .channel existed: never write over an installer or a checksum manifest the other
# channel's build left there.
if [ -f "$public/install.sh" ] && ! grep -qxF "BIN=\"$BIN\"" "$public/install.sh" ||
	[ -f "$public/install.ps1" ] && ! grep -qxF "\$Bin = '$BIN'" "$public/install.ps1"; then
	echo "build.sh: $public holds another channel's installer; give this $BIN build its own GOAT2_PEN_PUBLIC" >&2
	exit 2
fi
# Any version's archives or manifest count (review of 3f9bd5a6305, finding 2: an earlier build that stopped
# before writing the installers still leaves its archives and SHA256SUMS under dl/<its version>/).
case "$BIN" in goat2-pen) OTHER=goat2-dev-pen ;; *) OTHER=goat2-pen ;; esac
if [ -d "$public/dl" ] && { find "$public/dl" -name "$OTHER-*" | grep -q . ||
	find "$public/dl" -name SHA256SUMS -exec grep -l "  $OTHER-" {} + 2>/dev/null | grep -q .; }; then
	echo "build.sh: $public/dl holds another channel's archives; give this $BIN build its own GOAT2_PEN_PUBLIC" >&2
	exit 2
fi
# A public folder belongs to one channel (review of e3ba01cca05, finding 2): the first build claims it in
# .channel before writing anything, written whole and linked into place so of two builds racing for one new
# folder only one wins (review of 82498b729b2, finding 3).
mkdir -p "$public"
claim="$(mktemp "$public/.channel.XXXXXX")"
printf '%s\n' "$BIN" >"$claim"
ln "$claim" "$public/.channel" 2>/dev/null || true
rm -f "$claim"
if [ "$(cat "$public/.channel")" != "$BIN" ]; then
	echo "build.sh: $public belongs to $(cat "$public/.channel"); give this $BIN build its own GOAT2_PEN_PUBLIC" >&2
	exit 2
fi
out="$public/dl/$V"
mkdir -p "$out"

targets="linux/amd64 linux/arm64 darwin/arm64 darwin/amd64 windows/amd64 windows/arm64"
# A Dev build compiles a copy whose texts name goat2-dev-pen (scripts/devsrc.sh); release builds pen/ itself.
src="$here"
if [ "$CHANNEL" = dev ]; then
	mkdir -p "$HOME/.cache/goat2/scratch/pen"
	dev_src="$(mktemp -d "$HOME/.cache/goat2/scratch/pen/devsrc.XXXXXX")"
	src="$dev_src"
	"$here/scripts/devsrc.sh" "$src"
fi
cd "$src"
for target in $targets; do
	os="${target%/*}"
	arch="${target#*/}"
	bin="$out/$BIN-$os-$arch"
	if [ "$os" = windows ]; then
		bin="$bin.exe"
	fi
	CGO_ENABLED=0 GOOS="$os" GOARCH="$arch" "$GO" build -trimpath -ldflags "-s -w -X main.version=$V -X github.com/goat-si/goat/apps/pen/internal/state.Channel=$CHANNEL" -o "$bin" .
	gzip -9 -n -f "$bin"
done

cd "$out"
# Lines read "<sum>  <archive>": install.sh, install.ps1 and check-public.ts match the line ending in
# " <archive>". Git Bash's sha256sum on Windows marks binary mode ("<sum> *<archive>"); drop the marker.
if command -v sha256sum >/dev/null 2>&1; then
	sha256sum "$BIN"-*.gz >SHA256SUMS.raw
	sed 's/^\([0-9a-f]*\) [ *]/\1  /' SHA256SUMS.raw >SHA256SUMS
	rm SHA256SUMS.raw
else
	shasum -a 256 "$BIN"-*.gz >SHA256SUMS
fi

# Sign SHA256SUMS -> SHA256SUMS.sig using a private temp dir outside $public (never write key material in $out).
sign_dir="$(mktemp -d "${TMPDIR:-/tmp}/pen-sign.XXXXXX")"
chmod 0700 "$sign_dir"
if [ -z "$sign_key_file" ] && [ -n "${GOAT2_RELEASE_ED25519_PRIVATE_KEY:-}" ]; then
	sign_key_file="$sign_dir/key.pem"
	(umask 077 && printf '%s\n' "$GOAT2_RELEASE_ED25519_PRIVATE_KEY" >"$sign_key_file")
	chmod 0600 "$sign_key_file"
fi
if [ -z "$sign_key_file" ] || [ ! -f "$sign_key_file" ]; then
	echo "build.sh: Ed25519 signing key required (set GOAT2_PEN_SIGNING_KEY_FILE or GOAT2_RELEASE_ED25519_PRIVATE_KEY)" >&2
	exit 1
fi
if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
	openssl pkeyutl -sign -rawin -inkey "$sign_key_file" -in SHA256SUMS -out "$sign_dir/sig.bin"
	openssl base64 -A -in "$sign_dir/sig.bin" >SHA256SUMS.sig
	printf '\n' >>SHA256SUMS.sig
elif command -v python3 >/dev/null 2>&1; then
	python3 -I - "$sign_key_file" SHA256SUMS SHA256SUMS.sig <<'PYTHON'
import base64, pathlib, sys
from cryptography.hazmat.primitives.serialization import load_pem_private_key
key = load_pem_private_key(pathlib.Path(sys.argv[1]).read_bytes(), password=None)
sig = key.sign(pathlib.Path(sys.argv[2]).read_bytes())
pathlib.Path(sys.argv[3]).write_text(base64.b64encode(sig).decode("ascii") + "\n", encoding="ascii")
PYTHON
else
	echo "build.sh: OpenSSL 3+ or Python 3 with cryptography is required to sign SHA256SUMS" >&2
	exit 1
fi
rm -rf "$sign_dir"
sign_dir=""

modcache="$(cd "$here" && "$GO" env GOMODCACHE)"
{
	echo "pen $V, part of GOAT (https://github.com/goat-si/goat)."
	echo
	echo "================================================================"
	echo "pen (GOAT)"
	echo "================================================================"
	cat "$repo/LICENSE"
	echo
	mods="$(for target in $targets; do
		(cd "$here" && GOOS="${target%/*}" GOARCH="${target#*/}" "$GO" list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}}@{{.Version}}{{end}}{{end}}' .)
	done | sort -u)"
	for mod in $mods; do
		dir="$modcache/$(echo "$mod" | sed 's/[A-Z]/!&/g' | tr 'A-Z' 'a-z')"
		lic="$(ls "$dir"/LICENSE* 2>/dev/null | head -n 1)"
		if [ -z "$lic" ]; then
			echo "build.sh: no license file for $mod in $dir" >&2
			exit 1
		fi
		echo "================================================================"
		echo "$mod"
		echo "================================================================"
		cat "$lic"
		echo
	done
} >NOTICE

sed -e "s|__PEN_RELAYS__|$RELAYS|" -e "s|__PEN_RELAY__|$RELAY|" -e "s|__PEN_VERSION__|$V|" -e "s|__PEN_BIN__|$BIN|" -e "s/GOAT2_PEN_/$ENVPREFIX/g" "$here/install/install.sh" >"$public/install.sh"
chmod 0755 "$public/install.sh"
sed -e "s|__PEN_RELAYS__|$RELAYS|" -e "s|__PEN_RELAY__|$RELAY|" -e "s|__PEN_VERSION__|$V|" -e "s|__PEN_BIN__|$BIN|" -e "s/GOAT2_PEN_/$ENVPREFIX/g" "$here/install/install.ps1" >"$public/install.ps1"

for f in "$BIN"-*.gz; do
	bytes="$(wc -c <"$f" | tr -d ' ')"
	echo "$f $bytes bytes ($((bytes / 1024)) KiB)"
	if [ "$bytes" -ge $((25 * 1024 * 1024)) ]; then
		echo "build.sh: $f is over 25 MiB" >&2
		exit 1
	fi
done


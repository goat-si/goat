#!/bin/sh
# pen installer: downloads the pen binary for this machine from the relay and verifies it.
#   curl -fsSL <relay>/install.sh | sh                        (install only; prints what to run next)
#   curl -fsSL <relay>/install.sh | sh -s -- --join <token>   (then join the mesh the token invites to)
#   curl -fsSL <relay>/install.sh | sh -s -- --login          (then sign in with Google; add --yes for scripts)
#   curl -fsSL <relay>/install.sh | sh -s -- --up             (then start a new mesh on this machine)
# --name N names this machine for --join, --login or --up. The node uses every relay in GOAT2_PEN_RELAYS; one or more
# --relay URL replace that list. pen downloads from GOAT2_PEN_RELAY, which invites name in their install line.
set -eu

GOAT2_PEN_RELAY="${GOAT2_PEN_RELAY:-__PEN_RELAY__}"
GOAT2_PEN_RELAYS="${GOAT2_PEN_RELAYS:-__PEN_RELAYS__}"
VERSION="${GOAT2_PEN_VERSION:-__PEN_VERSION__}"
# goat2-pen, or goat2-dev-pen for a GOAT 2 (Dev) build: the two never share an executable.
BIN="__PEN_BIN__"
JOIN=""
LOGIN=""
UP=""
NAME=""
NO_SERVICE=""
YES=""
RELAYS=""

while [ $# -gt 0 ]; do
	case "$1" in
	--join) JOIN="$2"; shift 2 ;;
	--login) LOGIN=1; shift ;;
	--name) NAME="$2"; shift 2 ;;
	--no-service) NO_SERVICE="--no-service"; shift ;;
	--relay) RELAYS="$RELAYS $2"; shift 2 ;;
	--up) UP=1; shift ;;
	--yes) YES="--yes"; shift ;;
	*) echo "install.sh: unknown argument $1" >&2; exit 2 ;;
	esac
done
if [ -n "$RELAYS" ]; then
	GOAT2_PEN_RELAYS="$RELAYS"
fi
# The relay lists split on spaces below and where $relay_flags expands; never as file globs.
set -f
relay_flags=""
for r in $GOAT2_PEN_RELAYS; do
	relay_flags="$relay_flags --relay $r"
done

case "$(uname -s)" in
Linux) os=linux ;;
Darwin) os=darwin ;;
*) echo "install.sh: unsupported OS $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
x86_64 | amd64) arch=amd64 ;;
aarch64 | arm64) arch=arm64 ;;
*) echo "install.sh: unsupported CPU $(uname -m)" >&2; exit 1 ;;
esac

if command -v sha256sum >/dev/null 2>&1; then
	sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
	sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
	echo "install.sh: need sha256sum or shasum" >&2
	exit 1
fi

fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

# Trust only the pinned release Ed25519 public key (apps/desktop/resources/release-public-key.pem).
# Verify the exact SHA256SUMS bytes before parsing or trusting any checksum.
verify_sums() {
	[ -f "$1.sig" ] || fail 'SHA256SUMS.sig is missing'
	cat <"$1" >"$tmp/manifest" || fail 'cannot read SHA256SUMS'
	cat >"$tmp/key.pem" <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=
-----END PUBLIC KEY-----
KEY
	# A 64-byte RFC 8032 signature encodes to exactly 88 base64 characters.
	# Round-trip the encoding because openssl base64 can silently ignore malformed characters.
	LC_ALL=C tr -d ' \t\r\n' <"$1.sig" >"$tmp/encoded"
	[ "$(wc -c <"$tmp/encoded" | tr -d ' ')" -eq 88 ] || fail 'invalid SHA256SUMS.sig'
	if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
		openssl base64 -d -A -in "$tmp/encoded" -out "$tmp/signature" 2>/dev/null || fail 'invalid SHA256SUMS.sig'
		[ "$(wc -c <"$tmp/signature" | tr -d ' ')" -eq 64 ] || fail 'invalid SHA256SUMS.sig'
		openssl base64 -A -in "$tmp/signature" 2>/dev/null | cmp -s - "$tmp/encoded" || fail 'invalid SHA256SUMS.sig'
		openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/key.pem" -sigfile "$tmp/signature" \
			-in "$tmp/manifest" >/dev/null 2>&1 || fail 'SHA256SUMS signature verification failed'
	elif command -v python3 >/dev/null 2>&1; then
		# macOS may ship LibreSSL. Use only an already installed, isolated verifier.
		py_rc=0
		python3 -I - "$tmp" <<'PYTHON' >/dev/null 2>&1 || py_rc=$?
import base64, pathlib, sys
try:
    from cryptography.hazmat.primitives.serialization import load_pem_public_key
except ImportError:
    sys.exit(2)
root = pathlib.Path(sys.argv[1])
try:
    encoded = (root / "encoded").read_bytes()
    signature = base64.b64decode(encoded, validate=True)
    if len(signature) != 64 or base64.b64encode(signature) != encoded:
        sys.exit(3)
except Exception:
    sys.exit(3)
try:
    key = load_pem_public_key((root / "key.pem").read_bytes())
    key.verify(signature, (root / "manifest").read_bytes())
except Exception:
    sys.exit(4)
PYTHON
		case "$py_rc" in
		0) ;;
		2) fail 'SHA256SUMS verification requires OpenSSL 3+ or Python 3 with the cryptography package' ;;
		3) fail 'invalid SHA256SUMS.sig' ;;
		*) fail 'SHA256SUMS signature verification failed' ;;
		esac
	else
		fail 'SHA256SUMS verification requires OpenSSL 3+ or Python 3 with the cryptography package'
	fi
}

file="$BIN-$os-$arch.gz"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/$BIN-install.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail 'SHA256SUMS download failed'
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/SHA256SUMS.sig" -o "$tmp/SHA256SUMS.sig" || fail 'SHA256SUMS.sig download failed'
verify_sums "$tmp/SHA256SUMS"
# The one line ending in " <archive>", compared as text (check-public.ts reads it the same way).
want="$(awk -v s=" $file" 'length($0) > length(s) && substr($0, length($0) - length(s) + 1) == s { n++; w = $0; sub(/ .*/, "", w) } END { if (n == 1) print w }' "$tmp/manifest")"
want="$(printf '%s' "$want" | LC_ALL=C tr 'A-F' 'a-f')"
[ "$(printf '%s' "$want" | wc -c | tr -d ' ')" -eq 64 ] || fail "missing or invalid checksum for $file"
case "$want" in *[!0-9a-f]*) fail "missing or invalid checksum for $file" ;; esac
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/$file" -o "$tmp/$file" || fail "archive download failed for $file"
got="$(sha "$tmp/$file" | LC_ALL=C tr 'A-F' 'a-f')"
if [ "$want" != "$got" ]; then
	fail "checksum mismatch for $file"
fi

mkdir -p "$HOME/.local/bin"
gunzip -c "$tmp/$file" >"$tmp/$BIN"
chmod 0755 "$tmp/$BIN"
mv "$tmp/$BIN" "$HOME/.local/bin/$BIN"
# The steps below may exec pen, which skips the EXIT trap, so the download goes now.
rm -rf "$tmp"
trap - EXIT
echo "installed $HOME/.local/bin/$BIN ($VERSION)"
pen="$BIN"
case ":$PATH:" in
*":$HOME/.local/bin:"*) ;;
*)
	pen="$HOME/.local/bin/$BIN"
	# zsh reads .zshenv (in ZDOTDIR when set) in every shell; bash reads the first of its three login
	# profiles in a login shell and ~/.bashrc in other interactive ones (a desktop terminal); fish reads
	# none of these. Positional parameters keep paths with spaces whole under set -f.
	case "${SHELL:-}" in
	*/zsh) set -- "${ZDOTDIR:-$HOME}/.zshenv" ;;
	*/fish) set -- ;;
	*/bash)
		login="$HOME/.profile"
		for p in "$HOME/.bash_profile" "$HOME/.bash_login"; do
			if [ -f "$p" ]; then
				login="$p"
				break
			fi
		done
		set -- "$login" "$HOME/.bashrc"
		;;
	*) set -- "$HOME/.profile" ;;
	esac
	# The line checks PATH first, so a shell that reads two of these files lists the folder once.
	line='case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) export PATH="$HOME/.local/bin:$PATH" ;; esac'
	mark="# added by pen install.sh (GOAT2_PEN_NO_MODIFY_PATH=1 skips this)"
	if [ "${GOAT2_PEN_NO_MODIFY_PATH:-}" = 1 ]; then
		echo "add $HOME/.local/bin to your PATH to run $BIN directly"
	elif [ $# = 0 ]; then
		echo "add $HOME/.local/bin to your PATH to run $BIN directly (fish: fish_add_path $HOME/.local/bin)"
	else
		for profile in "$@"; do
			if grep -qF "$mark" "$profile" 2>/dev/null || printf '\n%s %s\n' "$line" "$mark" >>"$profile" 2>/dev/null; then
				echo "added $HOME/.local/bin to your PATH in $profile (new terminals see it)"
			else
				echo "could not write $profile: add $HOME/.local/bin to your PATH to run $BIN directly"
			fi
		done
	fi
	;;
esac
"$HOME/.local/bin/$BIN" relay download "$GOAT2_PEN_RELAY" >/dev/null

if [ -n "$JOIN" ]; then
	if [ -n "$NAME" ]; then
		exec "$HOME/.local/bin/$BIN" join "$JOIN" --name "$NAME" $NO_SERVICE
	fi
	exec "$HOME/.local/bin/$BIN" join "$JOIN" $NO_SERVICE
fi
if [ -n "$LOGIN" ]; then
	set -- login $relay_flags $NO_SERVICE $YES
	if [ -n "$NAME" ]; then
		set -- "$@" --name "$NAME"
	fi
	# pen login asks before it founds or joins; under curl | sh stdin is this script, so ask the terminal.
	if (exec </dev/tty) 2>/dev/null; then
		exec "$HOME/.local/bin/$BIN" "$@" </dev/tty
	fi
	exec "$HOME/.local/bin/$BIN" "$@"
fi
if [ -n "$UP" ]; then
	if [ -n "$NAME" ]; then
		exec "$HOME/.local/bin/$BIN" up $relay_flags --name "$NAME" $NO_SERVICE
	fi
	exec "$HOME/.local/bin/$BIN" up $relay_flags $NO_SERVICE
fi
echo "Next: $pen login$relay_flags (sign in with Google), $pen join <token> (an invite), or $pen up$relay_flags (start a new mesh on this machine)."


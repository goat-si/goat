#!/bin/sh
# Rust pen installer (Phase 4a-2, docs/design/devlog/2026-12-19-pen-rust-phase4a-2-packaging.md): downloads the
# goat2-pen-rust binary for this machine from the relay and verifies it against SHA256SUMS-rust, as install.sh does
# for Go goat2-pen. Opt-in: Go goat2-pen stays the default, and the two never share an executable.
#   curl -fsSL <relay>/install-rust.sh | sh                   (install only; prints what to run next)
#   curl -fsSL <relay>/install-rust.sh | sh -s -- --up        (then start a new mesh on this machine, GOAT_PEN_IMPL=rust)
# --join and --login are refused: goat2-pen-rust joins and signs in only with its daemon running, and starting one on a
# fresh home founds a mesh, so use install.sh (Go) for those until goat2-pen-rust starts its daemon itself.
# --name N names this machine for --up. The node uses every relay in GOAT2_PEN_RELAYS; one or more --relay URL replace
# that list. pen downloads from GOAT2_PEN_RELAY. Linux (x86_64, arm64) and macOS (Apple silicon) only.
set -eu

GOAT2_PEN_RELAY="${GOAT2_PEN_RELAY:-__PEN_RELAY__}"
GOAT2_PEN_RELAYS="${GOAT2_PEN_RELAYS:-__PEN_RELAYS__}"
VERSION="${GOAT2_PEN_VERSION:-__PEN_VERSION__}"
# goat2-pen-rust, or goat2-dev-pen-rust for a GOAT 2 (Dev) build: the two never share an executable.
BIN="__PEN_BIN__"
UP=""
NAME=""
NO_SERVICE=""
RELAYS=""

while [ $# -gt 0 ]; do
	case "$1" in
	--join | --login)
		echo "install-rust.sh: $1 is not supported yet: $BIN joins and signs in only with its daemon running, and starting one on a fresh home founds a new mesh. Use install.sh (Go goat2-pen) to join or sign in." >&2
		exit 2
		;;
	--name) NAME="$2"; shift 2 ;;
	--no-service) NO_SERVICE="--no-service"; shift ;;
	--relay) RELAYS="$RELAYS $2"; shift 2 ;;
	--up) UP=1; shift ;;
	*) echo "install-rust.sh: unknown argument $1" >&2; exit 2 ;;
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
*) echo "install-rust.sh: unsupported OS $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
x86_64 | amd64) arch=amd64 ;;
aarch64 | arm64) arch=arm64 ;;
*) echo "install-rust.sh: unsupported CPU $(uname -m)" >&2; exit 1 ;;
esac
# GOAT 2 releases build no Intel macOS binary; install.sh (Go) covers it.
if [ "$os-$arch" = darwin-amd64 ]; then
	echo "install-rust.sh: $BIN has no Intel macOS build; use install.sh (Go goat2-pen)" >&2
	exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
	sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
	sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
	echo "install-rust.sh: need sha256sum or shasum" >&2
	exit 1
fi

file="$BIN-$os-$arch.gz"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/$BIN-install.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/$file" -o "$tmp/$file"
# The Rust archives have a checksum file of their own, so the Go SHA256SUMS (and check-public.ts) stay as they are.
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/SHA256SUMS-rust" -o "$tmp/SHA256SUMS-rust"
# The one line ending in " <archive>", compared as text (install.sh reads SHA256SUMS the same way).
want="$(awk -v s=" $file" 'length($0) > length(s) && substr($0, length($0) - length(s) + 1) == s { n++; w = $0; sub(/ .*/, "", w) } END { if (n == 1) print w }' "$tmp/SHA256SUMS-rust")"
got="$(sha "$tmp/$file")"
if [ -z "$want" ] || [ "$want" != "$got" ]; then
	echo "install-rust.sh: checksum mismatch for $file" >&2
	exit 1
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

# The person chose the Rust node: up runs it with the opt-in that lets it install its service (or replace a Go one).
if [ -n "$UP" ]; then
	if [ -n "$NAME" ]; then
		GOAT_PEN_IMPL=rust exec "$HOME/.local/bin/$BIN" up $relay_flags --name "$NAME" $NO_SERVICE
	fi
	GOAT_PEN_IMPL=rust exec "$HOME/.local/bin/$BIN" up $relay_flags $NO_SERVICE
fi
echo "Next: GOAT_PEN_IMPL=rust $pen up$relay_flags (start a new mesh on this machine). To join a mesh or sign in, use install.sh (Go goat2-pen)."


#!/bin/sh
# install-rust.sh check (Phase 4a-2) against the relay stand-in serving build-rust.sh output, as installcheck.sh checks
# install.sh: a bare install only installs goat2-pen-rust (stamped, next step named, download removed); --join and
# --login are refused before anything is downloaded; the PATH line is the one install.sh writes, once; --up founds a
# mesh on a scratch home with every relay; a corrupted SHA256SUMS-rust stops the install; the Go installer and files
# in the same public folder are untouched.
#   pen/scripts/installcheck-rust.sh   (builds goat2-pen-rust for this machine with scripts/release/build-pen-rust.sh)
# Needs go (the relay stand-in, pen/internal/relaytest) and cargo. GOAT2_PEN_RUST_BIN=<file> uses a goat2-pen-rust
# built with version 0.0.0-check instead of building one.
set -eu

GO="${GO:-go}"
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/.." && pwd)"
# GOAT 2 AGENTS.md: builds go to a fixed scratch folder, never mktemp in /tmp (kept short for control sockets).
work="${GOAT2_PEN_CHECK_DIR:-$HOME/.cache/goat2/scratch/pen/icr}"
V=0.0.0-check
case "$(uname -s)-$(uname -m)" in
Linux-x86_64) target=linux-amd64 ;;
Linux-aarch64) target=linux-arm64 ;;
Darwin-arm64) target=darwin-arm64 ;;
*) echo "installcheck-rust.sh: no goat2-pen-rust build for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
rm -rf "$work"
mkdir -p "$work/bins"
relay_pid=""
relay2_pid=""
cleanup() {
	# a is the one home whose node install-rust.sh --up started.
	[ -x "$work/a/.local/bin/goat2-pen-rust" ] && HOME="$work/a" GOAT2_PEN_HOME="$work/a/.pen" "$work/a/.local/bin/goat2-pen-rust" down >/dev/null 2>&1 || true
	for pid in $relay_pid $relay2_pid; do
		kill "$pid" 2>/dev/null || true
		wait "$pid" 2>/dev/null || true
	done
	rm -rf "$work"
}
trap cleanup EXIT

if [ -n "${GOAT2_PEN_RUST_BIN:-}" ]; then
	cp "$GOAT2_PEN_RUST_BIN" "$work/bins/goat2-pen-rust-$target"
else
	(cd "$repo" && bash scripts/release/build-pen-rust.sh --target host --version "$V" --out "$work/bins/goat2-pen-rust-$target") >/dev/null
fi
(cd "$here" && "$GO" build -o "$work/relaytest" ./internal/relaytest/cmd/relaytest)
freeport() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
port="$(freeport)"
relay="http://127.0.0.1:$port"
port2="$(freeport)"
relay2="http://127.0.0.1:$port2"
# A release public folder that already holds Go's installer and checksums: build-rust.sh must leave them alone.
mkdir -p "$work/public/dl/$V"
printf 'goat2-pen\n' >"$work/public/.channel"
printf '#!/bin/sh\necho go installer\n' >"$work/public/install.sh"
printf '0000  goat2-pen-linux-amd64.gz\n' >"$work/public/dl/$V/SHA256SUMS"
gosums() { (cd "$work/public" && cksum install.sh "dl/$V/SHA256SUMS"); }
gosums >"$work/go.before"
GOAT2_PEN_RUST_BINS="$work/bins" GOAT2_PEN_RUST_TARGETS="${target%-*}/${target#*-}" GOAT2_PEN_PUBLIC="$work/public" \
	"$here/scripts/build-rust.sh" "$V" "$relay" "$relay2" >/dev/null
gosums >"$work/go.after"
cmp -s "$work/go.before" "$work/go.after" || { echo "FAIL: build-rust.sh changed Go's installer or SHA256SUMS"; exit 1; }
grep -q " goat2-pen-rust-$target.gz$" "$work/public/dl/$V/SHA256SUMS-rust" || { echo "FAIL: SHA256SUMS-rust lacks goat2-pen-rust-$target.gz"; exit 1; }
[ -s "$work/public/dl/$V/NOTICE-rust" ] || { echo "FAIL: build-rust.sh wrote no NOTICE-rust"; exit 1; }
if (cd "$work" && mkdir wrongbins && printf 'x\n' >"wrongbins/goat2-pen-rust-$target" && chmod 755 "wrongbins/goat2-pen-rust-$target" &&
	GOAT2_PEN_RUST_BINS="$work/wrongbins" GOAT2_PEN_RUST_TARGETS="${target%-*}/${target#*-}" GOAT2_PEN_PUBLIC="$work/public-wrong" \
		"$here/scripts/build-rust.sh" "$V" "$relay" >/dev/null 2>&1); then
	echo "FAIL: build-rust.sh packaged a binary that does not say pen $V"
	exit 1
fi
echo "ok: build-rust.sh packaged goat2-pen-rust-$target with SHA256SUMS-rust, left Go's files alone and refused an unstamped binary"

mkfifo "$work/relay.out"
"$work/relaytest" -addr "127.0.0.1:$port" -public "$work/public" >"$work/relay.out" &
relay_pid=$!
read -r _ _ <"$work/relay.out"
mkfifo "$work/relay2.out"
"$work/relaytest" -addr "127.0.0.1:$port2" >"$work/relay2.out" &
relay2_pid=$!
read -r _ _ <"$work/relay2.out"

inst() {
	n="$1"
	shift
	mkdir -p "$work/$n/tmp"
	curl -fsSL "$relay/install-rust.sh" | TMPDIR="$work/$n/tmp" HOME="$work/$n" SHELL="${shell:-/bin/sh}" GOAT2_PEN_NO_MODIFY_PATH="${nopath:-}" GOAT2_PEN_HOME="$work/$n/.pen" GOAT2_PEN_HOSTKEYS=none GOAT2_PEN_SSH_DIR="$work/$n/ssh" sh -s -- --no-service "$@"
}
notmp() {
	[ -z "$(ls -A "$work/$1/tmp")" ] || { echo "FAIL: install-rust.sh $2 left its download behind:"; ls -R "$work/$1/tmp"; exit 1; }
}
pen() {
	n="$1"
	shift
	HOME="$work/$n" GOAT2_PEN_HOME="$work/$n/.pen" "$work/$n/.local/bin/goat2-pen-rust" "$@"
}

inst z >"$work/z.out"
notmp z bare
[ "$(pen z version)" = "pen $V" ] || { echo "FAIL: the installed goat2-pen-rust says $(pen z version)"; exit 1; }
[ ! -e "$work/z/.local/bin/goat2-pen" ] || { echo "FAIL: install-rust.sh installed a goat2-pen"; exit 1; }
grep -q "Next: GOAT_PEN_IMPL=rust .*goat2-pen-rust up" "$work/z.out" || { echo "FAIL: a bare install did not say what to run next:"; cat "$work/z.out"; exit 1; }
[ ! -e "$work/z/.pen/mesh.json" ] && [ ! -e "$work/z/.pen/control.sock" ] || { echo "FAIL: a bare install founded a mesh or started a daemon"; exit 1; }
[ "$(pen z relay download)" = "$relay" ] || { echo "FAIL: z's download relay is $(pen z relay download), want $relay"; exit 1; }
echo "ok: a bare install-rust.sh installs goat2-pen-rust $V, keeps the download relay and founds nothing"

for flag in --join --login; do
	mkdir -p "$work/r/tmp"
	set +e
	curl -fsSL "$relay/install-rust.sh" | TMPDIR="$work/r/tmp" HOME="$work/r" SHELL=/bin/sh sh -s -- $flag x >"$work/r.out" 2>&1
	code=$?
	set -e
	[ "$code" = 2 ] && grep -q -- "$flag is not supported yet" "$work/r.out" && [ ! -e "$work/r/.local/bin/goat2-pen-rust" ] ||
		{ echo "FAIL: install-rust.sh $flag exited $code without refusing before the download:"; cat "$work/r.out"; exit 1; }
done
echo "ok: install-rust.sh refuses --join and --login before it downloads anything"

marked() { grep -c '# added by pen install.sh' "$1" 2>/dev/null || true; }
finds() {
	h="$1"
	shift
	[ "$(env -i HOME="$h" PATH=/usr/bin:/bin "$@" -c 'command -v goat2-pen-rust' 2>/dev/null | tail -n 1)" = "$h/.local/bin/goat2-pen-rust" ]
}
inst z >/dev/null
[ "$(marked "$work/z/.profile")" = 1 ] || { echo "FAIL: two installs did not leave one PATH line in ~/.profile:"; cat "$work/z/.profile"; exit 1; }
finds "$work/z" sh -l || { echo "FAIL: a login sh does not find goat2-pen-rust after install-rust.sh"; exit 1; }
shell=/bin/bash inst x >/dev/null
shell=""
[ "$(marked "$work/x/.profile")" = 1 ] && [ "$(marked "$work/x/.bashrc")" = 1 ] || { echo "FAIL: install-rust.sh for bash did not mark ~/.profile and ~/.bashrc once each"; exit 1; }
finds "$work/x" bash -l || { echo "FAIL: a login bash does not find goat2-pen-rust after install-rust.sh"; exit 1; }
nopath=1 inst y >"$work/y.out"
nopath=""
[ ! -e "$work/y/.profile" ] || { echo "FAIL: GOAT2_PEN_NO_MODIFY_PATH=1 still wrote ~/.profile"; exit 1; }
echo "ok: install-rust.sh adds install.sh's one marked PATH line, and GOAT2_PEN_NO_MODIFY_PATH=1 skips it"

inst a --name a --up >"$work/a.out" 2>&1 || { echo "FAIL: install-rust.sh --up failed:"; cat "$work/a.out"; exit 1; }
notmp a --up
[ -s "$work/a/.pen/mesh.json" ] || { echo "FAIL: install-rust.sh --up founded no mesh:"; cat "$work/a.out"; exit 1; }
relays="$(pen a relay ls)"
for r in "$relay" "$relay2"; do
	printf '%s\n' "$relays" | grep -q "^$r	" || { echo "FAIL: a's relays lack $r:"; printf '%s\n' "$relays"; exit 1; }
done
pen a ls >/dev/null || { echo "FAIL: goat2-pen-rust ls does not answer after --up"; exit 1; }
echo "ok: install-rust.sh --up started goat2-pen-rust (GOAT_PEN_IMPL=rust) with both relays"

sed 's/^[0-9a-f]\{8\}/00000000/' "$work/public/dl/$V/SHA256SUMS-rust" >"$work/sums" && cp "$work/sums" "$work/public/dl/$V/SHA256SUMS-rust"
mkdir -p "$work/c/tmp"
if curl -fsSL "$relay/install-rust.sh" | TMPDIR="$work/c/tmp" HOME="$work/c" SHELL=/bin/sh sh -s -- >"$work/c.out" 2>&1; then
	echo "FAIL: install-rust.sh installed against a corrupted SHA256SUMS-rust"
	exit 1
fi
grep -q "checksum mismatch for goat2-pen-rust-$target.gz" "$work/c.out" && [ ! -e "$work/c/.local/bin/goat2-pen-rust" ] ||
	{ echo "FAIL: a corrupted SHA256SUMS-rust was not refused cleanly:"; cat "$work/c.out"; exit 1; }
echo "ok: install-rust.sh refuses a goat2-pen-rust whose checksum does not match SHA256SUMS-rust"
echo "installcheck-rust.sh: all checks passed"

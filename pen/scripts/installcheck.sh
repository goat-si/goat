#!/bin/sh
# install.sh check against the relay stand-in serving build.sh output: a bare install only installs,
# install --up founds on one home with every relay build.sh listed, install --join joins another, then a corrupted
# SHA256SUMS must stop the install.
#   pen/scripts/installcheck.sh   (runs build.sh into a scratch copy of public/)
set -eu

GO="${GO:-go}"
here="$(cd "$(dirname "$0")/.." && pwd)"
# GOAT 2 AGENTS.md: builds go to a fixed scratch folder, never mktemp in /tmp (kept short for control sockets).
work="${GOAT2_PEN_CHECK_DIR:-$HOME/.cache/goat2/scratch/pen/ic}"
rm -rf "$work"
mkdir -p "$work"
relay_pid=""
relay2_pid=""
relay3_pid=""
cleanup() {
	for n in z a b; do
		[ -x "$work/$n/.local/bin/goat2-pen" ] && HOME="$work/$n" GOAT2_PEN_HOME="$work/$n/.pen" "$work/$n/.local/bin/goat2-pen" down >/dev/null 2>&1 || true
	done
	[ -x "$work/w/.local/bin/goat2-pen" ] && HOME="$work/w" "$work/w/.local/bin/goat2-pen" down >/dev/null 2>&1 || true
	[ -x "$work/w/.local/bin/goat2-dev-pen" ] && HOME="$work/w" "$work/w/.local/bin/goat2-dev-pen" down >/dev/null 2>&1 || true
	[ -x "$work/w/.local/bin/goat2-dev-pen" ] && [ -d "$work/w2" ] && HOME="$work/w2" "$work/w/.local/bin/goat2-dev-pen" down >/dev/null 2>&1 || true
	for pid in $relay_pid $relay2_pid $relay3_pid; do
		kill "$pid" 2>/dev/null || true
		wait "$pid" 2>/dev/null || true
	done
	rm -rf "$work"
}
trap cleanup EXIT

(cd "$here" && "$GO" build -o "$work/relaytest" ./internal/relaytest/cmd/relaytest)
freeport() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
port="$(freeport)"
relay="http://127.0.0.1:$port"
port2="$(freeport)"
relay2="http://127.0.0.1:$port2"
# Generate an ephemeral Ed25519 keypair for scratch builds (OpenSSL 3+ or Python cryptography) and patch only scratch install.sh copies.
prod_pin="$(sed -n '2p' "$here/../apps/desktop/resources/release-public-key.pem")"
if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
	openssl genpkey -algorithm Ed25519 -out "$work/sign-key.pem" 2>/dev/null
	test_pin="$(openssl pkey -in "$work/sign-key.pem" -pubout 2>/dev/null | sed -n '2p')"
else
	test_pin="$(python3 -I - "$work/sign-key.pem" <<'PYTHON'
import pathlib, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, NoEncryption, PrivateFormat, PublicFormat
key = Ed25519PrivateKey.generate()
pathlib.Path(sys.argv[1]).write_bytes(key.private_bytes(Encoding.PEM, PrivateFormat.PKCS8, NoEncryption()))
pub_lines = key.public_key().public_bytes(Encoding.PEM, PublicFormat.SubjectPublicKeyInfo).decode("ascii").strip().splitlines()
print(pub_lines[1])
PYTHON
)"
fi
export GOAT2_PEN_SIGNING_KEY_FILE="$work/sign-key.pem"
sign_sums() {
	if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
		openssl pkeyutl -sign -rawin -inkey "$work/sign-key.pem" -in "$1" -out "$work/tmp.sig"
		openssl base64 -A -in "$work/tmp.sig" >"$1.sig"
		printf '\n' >>"$1.sig"
		rm -f "$work/tmp.sig"
	else
		python3 -I - "$work/sign-key.pem" "$1" "$1.sig" <<'PYTHON'
import base64, pathlib, sys
from cryptography.hazmat.primitives.serialization import load_pem_private_key
key = load_pem_private_key(pathlib.Path(sys.argv[1]).read_bytes(), password=None)
sig = key.sign(pathlib.Path(sys.argv[2]).read_bytes())
pathlib.Path(sys.argv[3]).write_text(base64.b64encode(sig).decode("ascii") + "\n", encoding="ascii")
PYTHON
	fi
}
patch_scratch_installer() {
	sed "s|$prod_pin|$test_pin|g" "$1" >"$1.patched"
	mv "$1.patched" "$1"
	chmod 0755 "$1"
}

# Build into the scratch folder: infra/pen-relay/public is what a deploy publishes.
mkdir -p "$work/public"
GO="$GO" GOAT2_PEN_PUBLIC="$work/public" "$here/scripts/build.sh" 0.0.0-check "$relay" "$relay2" >/dev/null
patch_scratch_installer "$work/public/install.sh"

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
	curl -fsSL "$relay/install.sh" | TMPDIR="$work/$n/tmp" HOME="$work/$n" SHELL="${shell:-/bin/sh}" ZDOTDIR="${zdotdir:-}" GOAT2_PEN_NO_MODIFY_PATH="${nopath:-}" GOAT2_PEN_HOME="$work/$n/.pen" GOAT2_PEN_HOSTKEYS=none GOAT2_PEN_SSH_DIR="$work/$n/ssh" sh -s -- --no-service "$@"
}
# install.sh downloads into a folder under TMPDIR; it must be gone also when install.sh ends by running pen.
notmp() {
	[ -z "$(ls -A "$work/$1/tmp")" ] || { echo "FAIL: install.sh $2 left its download behind:"; ls -R "$work/$1/tmp"; exit 1; }
}
pen() {
	n="$1"
	shift
	HOME="$work/$n" GOAT2_PEN_HOME="$work/$n/.pen" "$work/$n/.local/bin/goat2-pen" "$@"
}

inst z >"$work/z.out"
grep -q "Next: .*pen login" "$work/z.out" || { echo "FAIL: a bare install did not say what to run next:"; cat "$work/z.out"; exit 1; }
[ ! -e "$work/z/.pen/mesh.json" ] || { echo "FAIL: a bare install founded a mesh"; exit 1; }
[ ! -e "$work/z/.pen/control.sock" ] || { echo "FAIL: a bare install started a daemon"; exit 1; }
if pen z ls 2>"$work/z.err"; then
	echo "FAIL: pen ls answered after a bare install"
	exit 1
fi
grep -q "no mesh here yet; run goat2-pen login" "$work/z.err" || { echo "FAIL: pen ls after a bare install said:"; cat "$work/z.err"; exit 1; }
echo "ok: a bare install.sh installs pen and founds nothing"

# The test's PATH lacks each scratch ~/.local/bin, as on a machine that never had one.
marked() { grep -c '# added by pen install.sh' "$1" 2>/dev/null || true; }
# finds <home> <shell and flags...>: a fresh shell with only that home and a bare PATH finds pen (the last
# line: a system bashrc may print its own greeting first).
finds() {
	h="$1"
	shift
	[ "$(env -i HOME="$h" PATH=/usr/bin:/bin "$@" -c 'command -v goat2-pen' 2>/dev/null | tail -n 1)" = "$h/.local/bin/goat2-pen" ]
}
inst z >"$work/z2.out"
[ "$(marked "$work/z/.profile")" = 1 ] || { echo "FAIL: two installs did not leave one PATH line in ~/.profile:"; cat "$work/z/.profile"; exit 1; }
grep -q "added $work/z/.local/bin to your PATH in $work/z/.profile" "$work/z.out" || { echo "FAIL: install.sh did not say it changed PATH:"; cat "$work/z.out"; exit 1; }
finds "$work/z" sh -l || { echo "FAIL: a login sh does not find pen after install.sh"; exit 1; }
shell=/bin/bash inst x >"$work/x.out"
shell=""
[ "$(marked "$work/x/.profile")" = 1 ] && [ "$(marked "$work/x/.bashrc")" = 1 ] || { echo "FAIL: install.sh for bash did not mark ~/.profile and ~/.bashrc once each:"; cat "$work/x.out"; exit 1; }
finds "$work/x" bash -l || { echo "FAIL: a login bash does not find pen after install.sh"; exit 1; }
finds "$work/x" bash -i || { echo "FAIL: an interactive non-login bash (a desktop terminal) does not find pen after install.sh"; exit 1; }
if command -v zsh >/dev/null; then
	shell=/bin/zsh inst v >/dev/null
	shell=""
	finds "$work/v" zsh || { echo "FAIL: zsh does not find pen after install.sh"; exit 1; }
fi
# zsh reads its files from ZDOTDIR when that is set; fish reads none of these files.
mkdir -p "$work/u/zd"
shell=/bin/zsh zdotdir="$work/u/zd" inst u >/dev/null
shell=""
zdotdir=""
[ "$(marked "$work/u/zd/.zshenv")" = 1 ] && [ ! -e "$work/u/.zshenv" ] || { echo "FAIL: install.sh for zsh ignored ZDOTDIR"; exit 1; }
shell=/usr/bin/fish inst t >"$work/t.out"
shell=""
[ ! -e "$work/t/.profile" ] && grep -q "fish_add_path $work/t/.local/bin" "$work/t.out" || { echo "FAIL: install.sh for fish wrote a file fish does not read, or gave no fish_add_path line:"; cat "$work/t.out"; exit 1; }
nopath=1 inst y >"$work/y.out"
nopath=""
[ ! -e "$work/y/.profile" ] || { echo "FAIL: GOAT2_PEN_NO_MODIFY_PATH=1 still wrote ~/.profile"; exit 1; }
grep -q "add $work/y/.local/bin to your PATH" "$work/y.out" || { echo "FAIL: with GOAT2_PEN_NO_MODIFY_PATH=1 install.sh did not say how to run pen:"; cat "$work/y.out"; exit 1; }
echo "ok: install.sh adds one marked PATH line that login and interactive shells read, and GOAT2_PEN_NO_MODIFY_PATH=1 skips it"

inst a --name a --up
notmp a --up
pen a version
relays="$(pen a relay ls)"
for r in "$relay" "$relay2"; do
	printf '%s\n' "$relays" | grep -q "^$r	" || { echo "FAIL: a's relays lack $r:"; printf '%s\n' "$relays"; exit 1; }
done
[ "$(pen a relay download)" = "$relay" ] || { echo "FAIL: a's download relay is $(pen a relay download), want $relay"; exit 1; }
echo "ok: install.sh --up gave a both relays and kept the download relay"
inst b --name b --join "$(pen a invite --auto)"
notmp b --join
[ "$(pen b relay download)" = "$relay" ] || { echo "FAIL: b's download relay is $(pen b relay download), want $relay"; exit 1; }
members="$(pen a ls --json | grep -c '"fingerprint"')"
[ "$members" = 2 ] || { echo "FAIL: a lists $members members"; exit 1; }
echo "ok: install.sh installed and started a; install.sh --join added b (a lists 2)"

# GOAT 2 (owner 2026-11-29): Pen 2 runs beside GOAT v1 Pen. A home that already has v1 Pen's state, binary, ssh files,
# service files and Include line gets goat2-pen with every default (no GOAT2_PEN_HOME or GOAT2_PEN_SSH_DIR), founds a
# mesh and installs its ssh_config; every v1 file stays byte for byte and v1's Include line stays in ~/.ssh/config.
w="$work/w"
mkdir -p "$w/tmp" "$w/.pen" "$w/.local/bin" "$w/.ssh/pen" "$w/Library/LaunchAgents" "$w/.config/systemd/user"
echo '{"v1":"identity"}' >"$w/.pen/identity.json"
printf '#!/bin/sh\necho v1 pen\n' >"$w/.local/bin/pen"
chmod 0755 "$w/.local/bin/pen"
echo 'Host pen-v1' >"$w/.ssh/pen/config"
echo 'pen-v1 ssh-ed25519 AAAA' >"$w/.ssh/pen/known_hosts"
echo '<plist>si.goat.pen</plist>' >"$w/Library/LaunchAgents/si.goat.pen.plist"
echo '[Service]' >"$w/.config/systemd/user/pen.service"
v1inc="Include \"$w/.ssh/pen/config\""
printf '%s\n' "$v1inc" >"$w/.ssh/config"
v1sums() { (cd "$w" && find .pen .local/bin/pen .ssh/pen Library .config -type f -exec cksum {} + | sort); }
v1sums >"$work/w.before"
curl -fsSL "$relay/install.sh" | TMPDIR="$w/tmp" HOME="$w" SHELL=/bin/sh GOAT2_PEN_HOSTKEYS=none sh -s -- --no-service --name w --up >"$work/w.out"
HOME="$w" "$w/.local/bin/goat2-pen" ssh-config --install >/dev/null
v1sums >"$work/w.after"
cmp -s "$work/w.before" "$work/w.after" || { echo "FAIL: installing goat2-pen changed v1 Pen's files:"; diff "$work/w.before" "$work/w.after"; exit 1; }
grep -qxF "$v1inc" "$w/.ssh/config" || { echo "FAIL: ~/.ssh/config lost v1 Pen's Include line:"; cat "$w/.ssh/config"; exit 1; }
[ -s "$w/.goat2/pen/mesh.json" ] && [ -s "$w/.ssh/goat2-pen/config" ] && [ -x "$w/.local/bin/goat2-pen" ] || { echo "FAIL: goat2-pen did not keep its own folders:"; ls -la "$w" "$w/.ssh"; exit 1; }
HOME="$w" "$w/.local/bin/goat2-pen" down >/dev/null
echo "ok: goat2-pen installed beside v1 Pen (~/.goat2/pen, ~/.ssh/goat2-pen, ~/.local/bin/goat2-pen) and left every v1 file alone"

# A Dev build installs goat2-dev-pen beside the release goat2-pen (review of f24f9614e04, finding 2): the release
# executable a release service starts stays byte for byte, and the Dev node keeps ~/.goat2-dev/pen.
mkdir -p "$work/public-dev"
port3="$(freeport)"
relay3="http://127.0.0.1:$port3"
GO="$GO" GOAT2_PEN_CHANNEL=dev GOAT2_PEN_PUBLIC="$work/public-dev" "$here/scripts/build.sh" 0.0.0-check "$relay3" >/dev/null
patch_scratch_installer "$work/public-dev/install.sh"
if GO="$GO" GOAT2_PEN_CHANNEL=dev "$here/scripts/build.sh" 0.0.0-check "$relay" >/dev/null 2>&1; then
	echo "FAIL: build.sh built Dev into the release public folder"
	exit 1
fi
mkfifo "$work/relay3.out"
"$work/relaytest" -addr "127.0.0.1:$port3" -public "$work/public-dev" >"$work/relay3.out" &
relay3_pid=$!
read -r _ _ <"$work/relay3.out"
before="$(cksum <"$w/.local/bin/goat2-pen")"
! grep -q GOAT2_PEN_ "$work/public-dev/install.sh" "$work/public-dev/install.ps1" || { echo "FAIL: the Dev installers read release settings"; exit 1; }
# A shell set up for the release node (GOAT2_PEN_*) does not steer the Dev installer (review of 6c2bf57aa10, finding 1).
curl -fsSL "$relay3/install.sh" | TMPDIR="$w/tmp" HOME="$w" SHELL=/bin/sh GOAT2_PEN_RELAY=http://127.0.0.1:1 GOAT2_PEN_VERSION=9.9.9 GOAT2_DEV_PEN_HOSTKEYS=none sh -s -- --no-service >/dev/null
[ -x "$w/.local/bin/goat2-dev-pen" ] || { echo "FAIL: the Dev install did not install goat2-dev-pen"; ls -la "$w/.local/bin"; exit 1; }
[ "$(cksum <"$w/.local/bin/goat2-pen")" = "$before" ] || { echo "FAIL: the Dev install replaced the release goat2-pen"; exit 1; }
HOME="$w" "$w/.local/bin/goat2-dev-pen" identity >/dev/null
[ -s "$w/.goat2-dev/pen/identity.json" ] || { echo "FAIL: the Dev node did not keep ~/.goat2-dev/pen:"; ls -la "$w" "$w/.goat2-dev" 2>&1; exit 1; }
v1sums >"$work/w.after2"
cmp -s "$work/w.before" "$work/w.after2" || { echo "FAIL: the Dev install changed v1 Pen's files"; exit 1; }
echo "ok: a Dev build installs goat2-dev-pen with ~/.goat2-dev/pen and leaves the release goat2-pen and v1 Pen alone"

# Every text of the Dev binary names goat2-dev-pen (review of c2a49ec87ac, findings 1 and 2), and a Dev build
# linked from pen/ without that rewrite refuses to start.
if grep -a -q 'goat2-pen ' "$w/.local/bin/goat2-dev-pen"; then
	echo "FAIL: the Dev binary still names goat2-pen:"; grep -a -o '[ -~]\{0,40\}goat2-pen [ -~]\{0,20\}' "$w/.local/bin/goat2-dev-pen" | head; exit 1
fi
grep -a -q 'goat2-dev-pen ssh-config --uninstall' "$w/.local/bin/goat2-dev-pen" || { echo "FAIL: the Dev binary's texts were not rewritten"; exit 1; }
(cd "$here" && "$GO" build -ldflags "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev" -o "$work/raw-dev-pen" .)
if "$work/raw-dev-pen" ls >/dev/null 2>"$work/raw-dev.err"; then
	echo "FAIL: a Dev link without rewritten texts ran"
	exit 1
fi
grep -q "still names goat2-pen" "$work/raw-dev.err" || { echo "FAIL: raw Dev build said:"; cat "$work/raw-dev.err"; exit 1; }
"$here/scripts/devbuild.sh" "$work/devbuilt-pen" 0.0.0-check >/dev/null
"$work/devbuilt-pen" version >/dev/null && ! grep -a -q 'goat2-pen ' "$work/devbuilt-pen" || { echo "FAIL: devbuild.sh made a Dev binary that names goat2-pen or does not run"; exit 1; }
echo "ok: Dev binaries name goat2-dev-pen in every text, and a Dev link without that refuses to start"

# Review of e3ba01cca05: Dev and release Pen 2 never cross. (2) A Dev build refuses a public folder the release
# build filled, even when GOAT2_PEN_PUBLIC names it. (3) goat2-dev-pen ignores GOAT2_PEN_HOME and refuses the
# release state folder even when GOAT2_DEV_PEN_HOME names it. (1) The release node refuses a Dev invite.
sums_before="$(cksum <"$work/public/dl/0.0.0-check/SHA256SUMS")"
if GO="$GO" GOAT2_PEN_CHANNEL=dev GOAT2_PEN_PUBLIC="$work/public" "$here/scripts/build.sh" 0.0.0-check "$relay" >/dev/null 2>"$work/dev-public.err"; then
	echo "FAIL: a Dev build wrote into the release public folder"
	exit 1
fi
grep -q "another channel" "$work/dev-public.err" && [ "$(cksum <"$work/public/dl/0.0.0-check/SHA256SUMS")" = "$sums_before" ] &&
	grep -qx 'BIN="goat2-pen"' "$work/public/install.sh" || { echo "FAIL: the refused Dev build changed the release publication:"; cat "$work/dev-public.err"; exit 1; }
# A release build that stopped before writing its installers leaves only dl/<its version>/: a Dev build still
# refuses that folder (review of 3f9bd5a6305, finding 2).
mkdir -p "$work/public-half/dl/0.0.0-old"
cp "$work/public/dl/0.0.0-check/goat2-pen-linux-amd64.gz" "$work/public-half/dl/0.0.0-old/"
grep '  goat2-pen-linux-amd64.gz$' "$work/public/dl/0.0.0-check/SHA256SUMS" >"$work/public-half/dl/0.0.0-old/SHA256SUMS"
if GO="$GO" GOAT2_PEN_CHANNEL=dev GOAT2_PEN_PUBLIC="$work/public-half" "$here/scripts/build.sh" 0.0.0-check "$relay" >/dev/null 2>"$work/dev-half.err"; then
	echo "FAIL: a Dev build wrote into a folder holding a release archive of another version"
	exit 1
fi
grep -q "another channel" "$work/dev-half.err" && [ ! -e "$work/public-half/install.sh" ] && [ ! -e "$work/public-half/dl/0.0.0-check" ] ||
	{ echo "FAIL: the refused Dev build left files behind:"; cat "$work/dev-half.err"; ls -R "$work/public-half"; exit 1; }
# Two builds racing for one new folder: exactly one channel publishes there (review of 82498b729b2, finding 3).
GO="$GO" GOAT2_PEN_PUBLIC="$work/public-race" "$here/scripts/build.sh" 0.0.0-check "$relay" >/dev/null 2>"$work/race-rel.err" &
rel_pid=$!
GO="$GO" GOAT2_PEN_CHANNEL=dev GOAT2_PEN_PUBLIC="$work/public-race" "$here/scripts/build.sh" 0.0.0-check "$relay" >/dev/null 2>"$work/race-dev.err" &
dev_pid=$!
rel_ok=0; dev_ok=0
wait "$rel_pid" && rel_ok=1
wait "$dev_pid" && dev_ok=1
[ $((rel_ok + dev_ok)) = 1 ] || { echo "FAIL: $rel_ok release and $dev_ok Dev builds published into one folder"; cat "$work/race-rel.err" "$work/race-dev.err"; exit 1; }
won=goat2-pen; lost=goat2-dev-pen
[ "$dev_ok" = 1 ] && { won=goat2-dev-pen; lost=goat2-pen; }
[ "$(cat "$work/public-race/.channel")" = "$won" ] && grep -qx "BIN=\"$won\"" "$work/public-race/install.sh" &&
	! find "$work/public-race/dl" -name "$lost-*" | grep -q . && ! grep -q "  $lost-" "$work/public-race/dl/0.0.0-check/SHA256SUMS" ||
	{ echo "FAIL: the raced folder holds both channels"; ls -R "$work/public-race"; exit 1; }
wls="$(HOME="$w" GOAT2_PEN_HOME="$work/a/.pen" "$w/.local/bin/goat2-dev-pen" ls 2>&1 || true)"
printf '%s\n' "$wls" | grep -q "no mesh here yet" || { echo "FAIL: goat2-dev-pen followed GOAT2_PEN_HOME to the release node:"; printf '%s\n' "$wls"; exit 1; }
if HOME="$w" GOAT2_DEV_PEN_HOME="$work/a/.pen" "$w/.local/bin/goat2-dev-pen" down >/dev/null 2>"$work/dev-down.err"; then
	echo "FAIL: goat2-dev-pen ran down on the release node's folder"
	exit 1
fi
grep -q "belongs to the release Pen 2 node" "$work/dev-down.err" || { echo "FAIL: the refusal did not say why:"; cat "$work/dev-down.err"; exit 1; }
pen a ls >/dev/null || { echo "FAIL: the release node a stopped answering after a Dev down aimed at it"; exit 1; }
HOME="$w" GOAT2_DEV_PEN_HOSTKEYS=none "$w/.local/bin/goat2-dev-pen" up --relay "$relay" --name wd --no-service >/dev/null
devtok="$(HOME="$w" "$w/.local/bin/goat2-dev-pen" invite --auto)"
case "$devtok" in goat2devpen1_*) ;; *) echo "FAIL: a Dev invite reads $devtok"; exit 1 ;; esac
HOME="$w" "$w/.local/bin/goat2-pen" up --relay "$relay" --name w --no-service >/dev/null
# The mesh id and its members (the daemon may still save its own records, so not the file's bytes).
meshof() { HOME="$w" "$w/.local/bin/goat2-pen" ls --json | grep -oE '"(meshId|nodeId|fingerprint)": ?"[^"]+"' | sort; }
mesh_before="$(meshof)"
if HOME="$w" "$w/.local/bin/goat2-pen" join "$devtok" --name w2 --no-service >/dev/null 2>"$work/dev-join.err"; then
	echo "FAIL: the release node joined a Dev invite"
	exit 1
fi
grep -q "not a goat2pen1_ invite token" "$work/dev-join.err" || { echo "FAIL: the release node refused the Dev invite for another reason:"; cat "$work/dev-join.err"; exit 1; }
mesh_after="$(meshof)"
[ -n "$mesh_before" ] && [ "$mesh_after" = "$mesh_before" ] || { echo "FAIL: a refused Dev invite changed the release mesh:"; echo "before: $mesh_before"; echo "after: $mesh_after"; exit 1; }
# Dev to Dev works, and Dev's advice names goat2-dev-pen (review of 82498b729b2, finding 5).
w2="$work/w2"
mkdir -p "$w2"
HOME="$w2" GOAT2_DEV_PEN_HOSTKEYS=none "$w/.local/bin/goat2-dev-pen" join "$devtok" --name w2 --no-service >/dev/null
tok2="$(HOME="$w2" "$w/.local/bin/goat2-dev-pen" invite --auto)"
if HOME="$w" "$w/.local/bin/goat2-dev-pen" join "$tok2" --name wd --no-service >/dev/null 2>"$work/dev-join2.err"; then
	echo "FAIL: a Dev node in a 2-member mesh joined another invite"
	exit 1
fi
grep -q "goat2-dev-pen leave first" "$work/dev-join2.err" && ! grep -q "goat2-pen leave" "$work/dev-join2.err" ||
	{ echo "FAIL: Dev's advice:"; cat "$work/dev-join2.err"; exit 1; }
HOME="$w2" "$w/.local/bin/goat2-dev-pen" down >/dev/null
# Release and Dev ssh-config installs at the same time keep both Include lines (review of 82498b729b2, finding 6).
for i in 1 2 3 4 5 6 7 8 9 10; do
	HOME="$w" "$w/.local/bin/goat2-pen" ssh-config --uninstall >/dev/null
	HOME="$w" "$w/.local/bin/goat2-dev-pen" ssh-config --uninstall >/dev/null
	HOME="$w" "$w/.local/bin/goat2-pen" ssh-config --install >/dev/null &
	p1=$!
	HOME="$w" "$w/.local/bin/goat2-dev-pen" ssh-config --install >/dev/null &
	p2=$!
	wait "$p1" && wait "$p2" || { echo "FAIL: a parallel ssh-config --install failed"; exit 1; }
	[ "$(grep -c '^Include ".*/goat2-pen/config"$' "$w/.ssh/config")" = 1 ] && [ "$(grep -c '^Include ".*/goat2-dev-pen/config"$' "$w/.ssh/config")" = 1 ] &&
		grep -qxF "$v1inc" "$w/.ssh/config" || { echo "FAIL: round $i lost an Include:"; cat "$w/.ssh/config"; exit 1; }
done
HOME="$w" "$w/.local/bin/goat2-dev-pen" down >/dev/null
HOME="$w" "$w/.local/bin/goat2-pen" down >/dev/null
echo "ok: Dev and release Pen 2 keep their publications, state folders and meshes apart"

# A line whose name only matches as a pattern (pen-linux-amd64Xgz) is another archive's; check-public.ts ignores it,
# so install.sh must too.
sums="$work/public/dl/0.0.0-check/SHA256SUMS"
sed 's/\.gz$/Xgz/; s/^[0-9a-f]*/0000000000000000000000000000000000000000000000000000000000000000/' "$sums" >"$work/decoys"
cat "$work/decoys" >>"$sums"
# Unsigned tampering must fail before installation.
if inst tampered --name tampered 2>"$work/tampered.err"; then
	echo "FAIL: install.sh accepted tampered SHA256SUMS without re-signing"
	exit 1
fi
grep -q "SHA256SUMS signature verification failed" "$work/tampered.err"
[ ! -e "$work/tampered/.local/bin/goat2-pen" ] || { echo "FAIL: a binary was installed despite invalid signature"; exit 1; }
sign_sums "$sums"
inst d --name d 2>"$work/d.err" || { echo "FAIL: install.sh refused a SHA256SUMS whose extra lines name other files:"; cat "$work/d.err"; exit 1; }
[ -x "$work/d/.local/bin/goat2-pen" ] || { echo "FAIL: install.sh installed nothing"; exit 1; }
echo "ok: install.sh verifies SHA256SUMS.sig and reads only the SHA256SUMS line that names its archive"

printf '0000000000000000000000000000000000000000000000000000000000000000  goat2-pen-darwin-arm64.gz\n0000000000000000000000000000000000000000000000000000000000000000  goat2-pen-darwin-amd64.gz\n0000000000000000000000000000000000000000000000000000000000000000  goat2-pen-linux-arm64.gz\n0000000000000000000000000000000000000000000000000000000000000000  goat2-pen-linux-amd64.gz\n' >"$work/public/dl/0.0.0-check/SHA256SUMS"
sign_sums "$work/public/dl/0.0.0-check/SHA256SUMS"
if inst c --name c 2>"$work/c.err"; then
	echo "FAIL: install.sh accepted a bad checksum"
	exit 1
fi
grep -q "checksum mismatch" "$work/c.err"
[ ! -e "$work/c/.local/bin/goat2-pen" ] || { echo "FAIL: a binary was installed despite the mismatch"; exit 1; }
echo "ok: a corrupted SHA256SUMS stops install.sh before anything is installed"


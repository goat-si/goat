#!/bin/sh
set -eu
root=$(CDPATH='' cd "$(dirname "$0")/.." && pwd)
scratch=${HOME}/.cache/goat2/scratch/rl2/install-test
# Node signs the fixtures; everything else, the installer included, sees only what the system ships. On macOS that is
# LibreSSL and a Python without cryptography, so the installer's built-in Perl verifier does the work.
node=$(command -v node) && node=$("$node" -p process.execPath) || { echo 'node is required to sign the test releases' >&2; exit 1; }
PATH=/usr/bin:/bin:/usr/sbin:/sbin; export PATH
# This test owns this fixed scratch folder.
rm -rf "$scratch"; mkdir -p "$scratch/fixture" "$scratch/home"
trap '[ "$?" -eq 0 ] || { cat "$scratch/out" >&2 2>/dev/null || :; cat "$scratch/home/service.log" >&2 2>/dev/null || :; }; kill "$(cat "$scratch/home/.local/share/goat2-host/keepalive.pid" 2>/dev/null)" 2>/dev/null || :; sleep 1; rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
HOME="$scratch/home"; export HOME
unset GOAT2_SERVICE_MUTATE || :
sha_of() { if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1" | cut -d ' ' -f 1; else shasum -a 256 < "$1" | cut -d ' ' -f 1; fi; }
# The stub keeps one "served" marker per data folder: status and serve are called as <cmd> --data-dir <dir>.
cat > "$scratch/fixture/goat2-host" <<'STUB'
#!/bin/sh
: > "$HOME/ran-host"
case $1 in
 version) printf '%s\n' '{"version":"test"}';;
 status)
  printf '%s\n' "$*" >> "$HOME/host.log"
  if [ "${FAKE_BAD_STATUS:-0}" = 1 ]; then printf '%s\n' 'not JSON'; exit 1; fi
  if [ "${FAKE_RUNNING:-0}" = 1 ]; then printf '%s\n' '{"running":true,"owner":"app"}'; exit 0; fi
  if [ -f "$3/served" ]; then printf '%s\n' '{"running":true,"owner":"service"}'; exit 0; fi
  printf '%s\n' '{"running":false}'; exit 1;;
 serve) printf '%s\n' "$*" >> "$HOME/serve.log"; [ "${FAKE_SERVE_FAIL:-0}" = 1 ] || { mkdir -p "$3"; : > "$3/served"; };;
 service)
  printf '%s preview=%s\n' "$*" "${GOAT2_SERVICE_MUTATE:-unset}" >> "$HOME/service.log"
  # launchd refuses --no-start when it would swap a loaded job's stable copy (launchd.rs Install).
  if [ "$2" = install ] && [ "${FAKE_LOADED_CHANGE:-0}" = 1 ]; then case " $* " in *' --no-start '*) echo 'goat2-host service: loaded service would change; refusing --no-start replacement' >&2; exit 1;; esac; fi
  if [ "$2" = status ] && [ "${FAKE_NO_USER_MANAGER:-0}" = 1 ] && [ ! -f "$HOME/linger" ]; then printf '%s\n' '{"installed":false,"running":false,"problems":["user-manager-unavailable","linger-unavailable"]}'; exit 0; fi
  if [ "${FAKE_UNSUPPORTED:-0}" = 1 ]; then echo 'not supported on this OS yet' >&2; exit 2; fi
  if [ "${FAKE_GATE:-0}" = 1 ] && [ "${GOAT2_SERVICE_MUTATE:-}" != 1 ]; then echo 'not enabled in this build yet (status works)' >&2; exit 2; fi
  case $2 in
   install) case " $* " in *' --no-start '*) ;; *) : > "$HOME/started";; esac;;
   status) if [ -f "$HOME/started" ]; then printf '%s\n' '{"running":true,"server":{"owner":"service"}}'; else printf '%s\n' '{"running":false}'; fi;;
  esac;;
 *) exit 1;;
esac
STUB
chmod +x "$scratch/fixture/goat2-host"
# Stubs for every piece a Linux server archive must hold beside goat2-host (the installer refuses one without them).
add_server_pieces() {
 for bin_name in goat2 goat2-acp-mcp-bridge goat2-screen-cell; do
  printf '#!/bin/sh\necho %s\n' "$bin_name" > "$1/$bin_name"; chmod +x "$1/$bin_name"
 done
 printf 'MIT\n' > "$1/LICENSE"; printf 'Notice\n' > "$1/NOTICE"; printf '{}\n' > "$1/runtime-manifest.json"
 printf '%s\n' '-----BEGIN PUBLIC KEY-----' 'MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=' '-----END PUBLIC KEY-----' > "$1/release-public-key.pem"
 mkdir -p "$1/node/bin" "$1/herdr-core"
 printf '#!/bin/sh\n: > "$HOME/ran-node"\necho v26.12.1\n' > "$1/node/bin/node"; chmod +x "$1/node/bin/node"; printf 'node\n' > "$1/node/LICENSE"
 mkdir -p "$1/speech-engine"; printf '{}\n' > "$1/speech-engine/contract.json"
 printf 'lib\n' > "$1/speech-engine/libtranscribe.so"; printf 'lib\n' > "$1/speech-engine/libtranscribe.dylib"
 printf '#!/bin/sh\n' > "$1/hc"; chmod +x "$1/hc"
 # The bundled Pen 2 node: a verified goat2-pen (identity usage probe) that logs its calls and the node folder.
 cat > "$1/goat2-pen" <<'PEN'
#!/bin/sh
printf 'bundled %s home=%s ssh=%s\n' "$*" "${GOAT2_PEN_HOME:-unset}" "${GOAT2_PEN_SSH_DIR:-unset}" >> "$HOME/bundled-pen.log"
if [ "$1" = identity ]; then echo 'usage: goat2-pen identity [--json]' >&2; exit 2; fi
[ "$1" = join ]
PEN
 chmod +x "$1/goat2-pen"
 printf 'Apache-2.0\n' > "$1/herdr-core/LICENSE"; printf 'notices\n' > "$1/herdr-core/THIRD-PARTY-NOTICES"
 printf 'elf\n' > "$1/libonnxruntime.so"
}
add_server_pieces "$scratch/fixture"
tar -czf "$scratch/host.tar.gz" -C "$scratch/fixture" .
sum_of() { if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1" | cut -d ' ' -f 1; else shasum -a 256 < "$1" | cut -d ' ' -f 1; fi; }
if command -v sha256sum >/dev/null 2>&1; then (cd "$scratch" && sha256sum host.tar.gz > SHA256SUMS)
else (cd "$scratch" && shasum -a 256 host.tar.gz > SHA256SUMS); fi
# Substitute only in this private copy. The shipped installer never accepts a key override.
installer="$scratch/installer.sh"
new_key() { # <private key file to write>; prints the public key as the installer pins it
 "$node" -e 'const k = require("node:crypto").generateKeyPairSync("ed25519");
  require("node:fs").writeFileSync(process.argv[1], k.privateKey.export({ type: "pkcs8", format: "pem" }));
  console.log(k.publicKey.export({ type: "spki", format: "der" }).toString("base64"));' "$1"
}
sign_with() { # <private key file> <file>; writes <file>.sig
 "$node" -e 'const fs = require("node:fs"); const [key, file] = process.argv.slice(1);
  fs.writeFileSync(file + ".sig", require("node:crypto").sign(null, fs.readFileSync(file), fs.readFileSync(key)).toString("base64") + "\n");' "$1" "$2"
}
pin=$(sed -n '2p' "$root/apps/desktop/resources/release-public-key.pem")
test_pin=$(new_key "$scratch/key.pem")
sed "s|$pin|$test_pin|g" "$root/scripts/install-goat2-server.sh" > "$installer"
sign_sums() { sign_with "$scratch/key.pem" "$1"; }
install() { sh "$installer" "$@" >"$scratch/out" 2>&1; }
assert_refused() {
 rm -f "$HOME/ran-host" "$HOME/ran-node" "$HOME/bundled-pen.log"
 if install "$@" --no-service; then echo 'accepted untrusted release' >&2; exit 1; fi
 for marker in ran-host ran-node bundled-pen.log; do
  if [ -f "$HOME/$marker" ]; then echo "executed before verification: $marker" >&2; exit 1; fi
 done
 grep -q 'SHA256SUMS' "$scratch/out"
}
assert_refused --archive "$scratch/host.tar.gz" --version v1
sign_sums "$scratch/SHA256SUMS"
grep -Fxq "$pin" "$root/scripts/install-goat2-server.sh"
grep -Fxq "$test_pin" "$installer"
install --archive "$scratch/host.tar.gz" --version v1 --no-service
[ -f "$HOME/ran-host" ] && [ -f "$HOME/ran-node" ] || exit 1
[ -x "$HOME/.local/bin/goat2-host" ] && [ ! -f "$HOME/service.log" ]
mkdir -p "$scratch/missing-libatomic"
cp -R "$scratch/fixture/." "$scratch/missing-libatomic"
cat > "$scratch/missing-libatomic/node/bin/node" <<'NODE'
#!/bin/sh
echo 'node: error while loading shared libraries: libatomic.so.1: cannot open shared object file' >&2
exit 127
NODE
tar -czf "$scratch/missing-libatomic.tar.gz" -C "$scratch/missing-libatomic" .
# Only the Linux installer explains libatomic.
mkdir "$scratch/linux-bin"
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo Linux; else exec /usr/bin/uname "$@"; fi\n' > "$scratch/linux-bin/uname"; chmod +x "$scratch/linux-bin/uname"
if (PATH="$scratch/linux-bin:$PATH"; install --archive "$scratch/missing-libatomic.tar.gz" --sha256 "$(sha_of "$scratch/missing-libatomic.tar.gz")" --version needs-libatomic --no-service); then
 echo 'a broken bundled Node reached installation' >&2; exit 1
fi
grep -Fq 'sudo apt install libatomic1' "$scratch/out"
[ ! -e "$HOME/.local/share/goat2-host/versions/needs-libatomic" ]
# A current archive may also carry the pre-NE-3 updater stand-in; preserve it during installation.
mkdir -p "$scratch/fixture/browser-helper/dist" "$scratch/fixture/browser-helper/node_modules"
printf '{"name":"@goat2/browser-helper-retired","private":true}\n' > "$scratch/fixture/browser-helper/package.json"
printf 'process.exit(1);\n' > "$scratch/fixture/browser-helper/dist/main.js"
printf 'retired\n' > "$scratch/fixture/browser-helper/node_modules/.retired"
tar -czf "$scratch/with-retired.tar.gz" -C "$scratch/fixture" .
install --archive "$scratch/with-retired.tar.gz" --sha256 "$(sum_of "$scratch/with-retired.tar.gz")" --version with-retired --no-service
[ -f "$HOME/.local/share/goat2-host/versions/with-retired/browser-helper/node_modules/.retired" ]
rm -r "$scratch/fixture/browser-helper"
install --archive "$scratch/host.tar.gz" --version v1 --no-service
[ -x "$HOME/.local/bin/goat2" ]
# Owned links may move to a different installed version.
install --archive "$scratch/host.tar.gz" --version v2 --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/v2/goat2-host) ;; *) echo 'owned launcher was not switched' >&2; exit 1;; esac
case $(readlink "$HOME/.local/bin/goat2") in */versions/v2/goat2) ;; *) echo 'owned alias was not switched' >&2; exit 1;; esac
# Foreign links in either slot are left untouched; the other slot is not switched.
foreign=$scratch/foreign-host
printf '%s\n' foreign > "$foreign"
for slot in goat2-host goat2; do
 other=goat2; [ "$slot" = goat2 ] && other=goat2-host
 original_other=$(readlink "$HOME/.local/bin/$other")
 rm "$HOME/.local/bin/$slot"
 ln -s "$foreign" "$HOME/.local/bin/$slot"
 if install --archive "$scratch/host.tar.gz" --version v1 --no-service; then echo 'foreign launcher accepted' >&2; exit 1; fi
 grep -Fq "$HOME/.local/bin/$slot" "$scratch/out"
 [ "$(readlink "$HOME/.local/bin/$slot")" = "$foreign" ]
 [ "$(readlink "$HOME/.local/bin/$other")" = "$original_other" ]
 rm "$HOME/.local/bin/$slot"
 ln -s "$HOME/.local/share/goat2-host/versions/v2/$slot" "$HOME/.local/bin/$slot"
done
# The Linux desktop app links goat2 to its own CLI (apps/desktop/src/cliShim.ts). The server's launcher takes that one slot,
# also when the app folder is gone. A folder that only looks alike, or another slot, is still foreign.
app="$scratch/unpacked app"
mkdir -p "$app/resources/bin"
for file in goat2-desktop-nightly resources/bin/goat2 resources/bin/goat2-host; do printf 'x\n' > "$app/$file"; chmod +x "$app/$file"; done
for state in live gone; do
 rm "$HOME/.local/bin/goat2"
 ln -s "$app/resources/bin/goat2" "$HOME/.local/bin/goat2"
 [ "$state" = live ] || mv "$app" "$app.gone"
 install --archive "$scratch/host.tar.gz" --version v2 --no-service
 case $(readlink "$HOME/.local/bin/goat2") in */versions/v2/goat2) ;; *) echo "desktop goat2 link ($state) was not replaced" >&2; exit 1;; esac
done
mv "$app.gone" "$app"
rm "$HOME/.local/bin/goat2-host"
ln -s "$app/resources/bin/goat2-host" "$HOME/.local/bin/goat2-host"
if install --archive "$scratch/host.tar.gz" --version v1 --no-service; then echo 'desktop goat2-host link accepted' >&2; exit 1; fi
rm "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2" "$app/goat2-desktop-nightly"
ln -s "$HOME/.local/share/goat2-host/versions/v2/goat2-host" "$HOME/.local/bin/goat2-host"
ln -s "$app/resources/bin/goat2" "$HOME/.local/bin/goat2"
if install --archive "$scratch/host.tar.gz" --version v1 --no-service; then echo 'lookalike goat2 link accepted' >&2; exit 1; fi
[ "$(readlink "$HOME/.local/bin/goat2")" = "$app/resources/bin/goat2" ]
rm "$HOME/.local/bin/goat2"
install --archive "$scratch/host.tar.gz" --version v1 --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/v1/goat2-host) ;; *) echo 'owned launcher did not return to v1' >&2; exit 1;; esac
# A GOAT 1 pen must never be called, even if it is the only pen on PATH.
mkdir "$scratch/bin"
cat > "$scratch/bin/pen" <<'PEN'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/v1-pen.log"
PEN
chmod +x "$scratch/bin/pen"
clean_path=
old_ifs=$IFS; IFS=:
for dir in $PATH; do
 [ -n "$dir" ] && [ ! -e "$dir/goat2-pen" ] && clean_path=${clean_path:+$clean_path:}$dir
done
IFS=$old_ifs
PATH="$scratch/bin:${clean_path:-/usr/bin:/bin}"; export PATH
# A host installed alone (--binary) has no bundled Pen 2 node, so the join looks on PATH.
host_sum=$(sum_of "$scratch/fixture/goat2-host")
install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version bin1 --no-service --join test-code
[ ! -e "$HOME/v1-pen.log" ]
grep -q 'Join skipped:.*This machine is not joined' "$scratch/out"
grep -q 'goat2-pen join <code>' "$scratch/out"
# An unverified goat2-pen cannot receive a join code.
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/pen.log"
exit 2
PEN
chmod +x "$scratch/bin/goat2-pen"
install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version bin1 --no-service --join test-code
grep -q 'Join skipped:' "$scratch/out"
if grep -q '^join ' "$HOME/pen.log"; then echo 'unverified goat2-pen received the join code' >&2; exit 1; fi
# Identity usage is the actual Pen 2 probe; a verified binary gets the join.
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/pen.log"
printf '%s ssh=%s\n' "$1" "${GOAT2_PEN_SSH_DIR:-unset}" >> "$HOME/pen-ssh.log"
if [ "$1" = identity ]; then echo 'usage: goat2-pen identity [--json]' >&2; exit 2; fi
[ "$1" = join ] && [ "$2" = test-code ]
PEN
install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version bin1 --no-service --join test-code
grep -q '^join test-code$' "$HOME/pen.log"
# The default node keeps the user's ~/.ssh; a node in another data folder gets an ssh folder of its own, because a goat2-pen
# from PATH can be one that writes ~/.ssh from any folder (P0 2026-12-22). A link to the default folder is the default.
grep -qx 'join ssh=unset' "$HOME/pen-ssh.log" || { echo 'the default node was given an ssh folder' >&2; exit 1; }
mkdir -p "$HOME/.goat2"; ln -s "$HOME/.goat2" "$scratch/link"; : > "$HOME/pen-ssh.log"
install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version bin1 --no-service --data-dir "$scratch/link" --join test-code
grep -qx 'join ssh=unset' "$HOME/pen-ssh.log" || { echo 'the default node behind a link was given an ssh folder' >&2; exit 1; }
install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version bin1 --no-service --data-dir "$scratch/own data" --join test-code
grep -qx "join ssh=$scratch/own data/pen/ssh" "$HOME/pen-ssh.log" || { echo 'a custom node got no ssh folder of its own' >&2; exit 1; }
[ ! -e "$HOME/v1-pen.log" ]
[ ! -e "$HOME/bundled-pen.log" ]
# A server archive's own goat2-pen (beside goat2-host, the one goat2-host runs) gets the join before PATH's, into the
# node folder goat2-host supervises (<data dir>/pen).
: > "$HOME/pen.log"
install --archive "$scratch/host.tar.gz" --version v1 --no-service --data-dir "$scratch/joined-data" --join test-code
grep -q "^bundled join test-code home=$scratch/joined-data/pen ssh=$scratch/joined-data/pen/ssh\$" "$HOME/bundled-pen.log" || { echo 'the bundled goat2-pen did not get the join' >&2; exit 1; }
grep -q "Joining with $HOME/.local/share/goat2-host/versions/v1/goat2-pen" "$scratch/out"
if grep -q '^join ' "$HOME/pen.log"; then echo 'PATH goat2-pen got the join over the bundled one' >&2; exit 1; fi
[ ! -e "$HOME/v1-pen.log" ]
# Failed join keeps the host installed and tells users to retry against its exact Pen home.
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
if [ "$1" = identity ]; then echo 'usage: goat2-pen identity [--json]' >&2; exit 2; fi
exit 1
PEN
if install --binary "$scratch/fixture/goat2-host" --sha256 "$host_sum" --version retry-join --no-service --data-dir "$scratch/retry data" --join discarded-test-invite; then
 echo 'a failed join returned success' >&2; exit 1
fi
grep -Fq "GOAT2_PEN_HOME='$scratch/retry data/pen' '$scratch/bin/goat2-pen' join 'NEW_INVITE_CODE'" "$scratch/out"
if grep -Fq 'discarded-test-invite' "$scratch/out"; then echo 'failed invite printed' >&2; exit 1; fi
[ -x "$HOME/.local/share/goat2-host/versions/retry-join/goat2-host" ]
rm "$scratch/bin/goat2-pen"
# Exercise both supported service managers independently of the host running the test.
cat > "$scratch/bin/uname" <<'UNAME'
#!/bin/sh
if [ "$1" = -s ] && [ -n "${FAKE_OS:-}" ]; then printf '%s\n' "$FAKE_OS"
elif [ "$1" = -m ] && [ -n "${FAKE_ARCH:-}" ]; then printf '%s\n' "$FAKE_ARCH"
else /usr/bin/uname "$@"; fi
UNAME
chmod +x "$scratch/bin/uname"
FAKE_OS=Linux; export FAKE_OS
# Service starts only when status proves no host is running.
install --archive "$scratch/host.tar.gz" --version v1
grep -q '^service install --no-start .*preview=unset$' "$HOME/service.log"
grep -q '^service install --data-dir .*preview=unset$' "$HOME/service.log"
grep -q 'Service status confirms a running service-owned host' "$scratch/out"
grep -q '^status --data-dir ' "$HOME/host.log"
rm "$HOME/service.log" "$HOME/started"
FAKE_RUNNING=1; export FAKE_RUNNING
install --archive "$scratch/host.tar.gz" --version v1
grep -q '^service install --no-start ' "$HOME/service.log"
[ "$(grep -c '^service install' "$HOME/service.log")" = 1 ]
grep -q 'not started because a host is already running' "$scratch/out"
grep -q 'goat2-host stop --data-dir' "$scratch/out"
unset FAKE_RUNNING
rm "$HOME/service.log"
FAKE_BAD_STATUS=1; export FAKE_BAD_STATUS
if install --archive "$scratch/host.tar.gz" --version v1; then echo 'invalid status accepted' >&2; exit 1; fi
grep -q 'cannot determine host status' "$scratch/out"
[ "$(grep -c '^service install' "$HOME/service.log")" = 1 ]
unset FAKE_BAD_STATUS
FAKE_GATE=1; export FAKE_GATE
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'not enabled in this build yet' "$scratch/out"
grep -q 'Manual start:' "$scratch/out"
install --archive "$scratch/host.tar.gz" --version v1 --enable-service-preview
grep -q '^service install --no-start .*preview=1$' "$HOME/service.log"
grep -q 'Service status confirms a running service-owned host' "$scratch/out"
unset FAKE_GATE
FAKE_UNSUPPORTED=1; export FAKE_UNSUPPORTED
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'not supported on this OS yet' "$scratch/out"
unset FAKE_UNSUPPORTED
# Linux without a systemd user manager (containers): no service is registered; a keepalive starts the host and never
# the Pen 2 node (a restart racing goat2-pen leave would found a new mesh). Real flock and setsid where both exist
# (Linux); elsewhere (macOS), or with GOAT2_TEST_FAKE_FLOCK=1, a fake flock sees keepalive.lock held while the
# keepalive pid lives.
keep_dir=$HOME/.local/share/goat2-host
real_flock=0
if [ "${GOAT2_TEST_FAKE_FLOCK:-0}" != 1 ] && command -v flock >/dev/null 2>&1 && command -v setsid >/dev/null 2>&1; then real_flock=1; fi
if [ "$real_flock" = 0 ]; then
 printf '%s\n' '#!/bin/sh' 'exec "$@"' > "$scratch/bin/setsid"
 cat > "$scratch/bin/flock" <<'FLOCK'
#!/bin/sh
case " $* " in
 *' -n '*/keepalive.lock' '*)
  pid=$(cat "$HOME/.local/share/goat2-host/keepalive.pid" 2>/dev/null) || exit 0
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then exit 1; fi;;
esac
exit 0
FLOCK
 chmod +x "$scratch/bin/setsid" "$scratch/bin/flock"
fi
# Stop the keepalive the way the installer tells users to; the lock must be free at once (its sleep must not keep it).
stop_keepalive() {
 pid=$(cat "$keep_dir/keepalive.pid" 2>/dev/null) || return 0
 kill "$pid" 2>/dev/null || :
 n=0
 while kill -0 "$pid" 2>/dev/null; do
  n=$((n + 1)); [ "$n" -lt 100 ] || { echo 'keepalive did not stop' >&2; exit 1; }
  sleep 0.1
 done
 if [ "$real_flock" = 1 ] && ! flock -n "$keep_dir/keepalive.lock" true; then echo 'keepalive.lock still held after the keepalive stopped' >&2; exit 1; fi
}
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
printf '%s pen_home=%s\n' "$*" "${GOAT2_PEN_HOME:-unset}" >> "$HOME/pen.log"
PEN
chmod +x "$scratch/bin/goat2-pen"
rm -f "$HOME/service.log" "$HOME/started" "$HOME/pen.log"
# logind is faked: it logs, and turns lingering on (which starts the user manager) only with FAKE_LINGER_STARTS=1.
cat > "$scratch/bin/loginctl" <<'LOGINCTL'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/loginctl.log"
[ "${FAKE_LINGER_STARTS:-0}" = 1 ] || exit 1
: > "$HOME/linger"
LOGINCTL
chmod +x "$scratch/bin/loginctl"
if [ -d /run/systemd/system ]; then
 # An SSH or cron shell of a user without lingering sees no user manager: lingering starts one, and the service is
 # registered instead of a keepalive.
 FAKE_NO_USER_MANAGER=1 FAKE_LINGER_STARTS=1; export FAKE_NO_USER_MANAGER FAKE_LINGER_STARTS
 install --archive "$scratch/host.tar.gz" --version v1
 grep -q "^enable-linger --no-ask-password $(id -un)\$" "$HOME/loginctl.log"
 grep -q '^service install' "$HOME/service.log"
 if grep -q 'No systemd user manager here' "$scratch/out"; then echo 'keepalive started although lingering started a user manager' >&2; exit 1; fi
 unset FAKE_NO_USER_MANAGER FAKE_LINGER_STARTS
 rm -f "$HOME/linger" "$HOME/loginctl.log" "$HOME/service.log" "$HOME/started"
else
 echo 'NOT RUN: lingering start of the user manager (no /run/systemd/system here)' >&2
fi
FAKE_NO_USER_MANAGER=1; export FAKE_NO_USER_MANAGER
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'No systemd user manager here' "$scratch/out"
# #5900: SSH Add a machine reads this line as a running host (host_prepare KEEPALIVE_RUNNING_CONFIRMATION).
grep -qx 'Keepalive status confirms a running host.' "$scratch/out"
# Lingering was asked for first (systemd machines only) and could not start a manager.
if [ -d /run/systemd/system ]; then grep -q '^enable-linger' "$HOME/loginctl.log"; fi
grep -q 'Nothing starts the keepalive again after a reboot or VM rebuild' "$scratch/out"
grep -q "^serve --data-dir $HOME/.goat2\$" "$HOME/serve.log"
if grep -q '^service install' "$HOME/service.log"; then echo 'service registered without a user manager' >&2; exit 1; fi
[ ! -e "$HOME/pen.log" ]
stop_keepalive
rm "$HOME/.goat2/served"
mkdir -p "$HOME/.goat2/pen"; : > "$HOME/.goat2/pen/mesh.json"
install --archive "$scratch/host.tar.gz" --version v1
[ "$(wc -l < "$HOME/serve.log" | tr -d ' ')" = 2 ]
[ ! -e "$HOME/pen.log" ]
# A keepalive already running for this data folder is reused (no second one); one for another folder is refused.
first_pid=$(cat "$keep_dir/keepalive.pid")
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'A keepalive already runs for this data folder' "$scratch/out"
[ "$(cat "$keep_dir/keepalive.pid")" = "$first_pid" ]
if install --archive "$scratch/host.tar.gz" --version v1 --data-dir "$scratch/other-data"; then echo 'keepalive for another data folder accepted' >&2; exit 1; fi
grep -q 'a keepalive for another data folder already runs' "$scratch/out"
[ ! -e "$scratch/other-data/served" ]
stop_keepalive
# The readiness wait follows --start-timeout: a host that never answers fails after it, not after a fixed 45 s.
rm "$HOME/.goat2/served"
for bad in 0 3601 abc ''; do
 if install --archive "$scratch/host.tar.gz" --version v1 --start-timeout "$bad"; then echo "--start-timeout '$bad' accepted" >&2; exit 1; fi
 grep -q 'invalid --start-timeout' "$scratch/out"
done
FAKE_SERVE_FAIL=1; export FAKE_SERVE_FAIL
started_at=$(date +%s)
if install --archive "$scratch/host.tar.gz" --version v1 --start-timeout 2; then echo 'a host that never answered was accepted' >&2; exit 1; fi
elapsed=$(($(date +%s) - started_at))
grep -q 'no host answered within 2 seconds (--start-timeout 2)' "$scratch/out"
[ "$elapsed" -lt 15 ] || { echo "readiness wait ignored --start-timeout ($elapsed s)" >&2; exit 1; }
stop_keepalive
unset FAKE_SERVE_FAIL
if [ "$real_flock" = 1 ]; then
 # Two installs into separate data folders at once, with real flock and setsid: exactly one keepalive runs, for the
 # winner's folder; the other install is refused. The shim delays each keepalive start by 1 s, the window in which
 # both installs used to pass the check before either keepalive held keepalive.lock. A new version per round also
 # races the version publish.
 mkdir -p "$scratch/slow-bin"
 real_setsid=$(command -v setsid)
 cat > "$scratch/slow-bin/setsid" <<EOF
#!/bin/sh
sleep 1
exec '$real_setsid' "\$@"
EOF
 chmod +x "$scratch/slow-bin/setsid"
 for round in 1 2 3; do
  rm -rf "$scratch/data-a" "$scratch/data-b"
  race_install() { PATH="$scratch/slow-bin:$PATH" sh "$installer" --archive "$scratch/host.tar.gz" --version "race$round" --data-dir "$scratch/data-$1" >"$scratch/out-$1" 2>&1; }
  race_install a & pid_a=$!
  race_install b & pid_b=$!
  code_a=0; wait "$pid_a" || code_a=$?
  code_b=0; wait "$pid_b" || code_b=$?
  case $code_a:$code_b in
   0:0) echo "round $round: both concurrent installs passed" >&2; exit 1;;
   0:*) win=a; lose=b;;
   *:0) win=b; lose=a;;
   *) echo "round $round: both concurrent installs failed" >&2; cat "$scratch/out-a" "$scratch/out-b" >&2; exit 1;;
  esac
  grep -q 'a keepalive for another data folder already runs' "$scratch/out-$lose" || { echo "round $round: loser was not refused" >&2; cat "$scratch/out-$lose" >&2; exit 1; }
  grep -Fqx "data='$scratch/data-$win'" "$keep_dir/keepalive.sh" || { echo "round $round: keepalive.sh does not describe the winner" >&2; exit 1; }
  [ -f "$scratch/data-$win/served" ] && [ ! -e "$scratch/data-$lose/served" ]
  kill -0 "$(cat "$keep_dir/keepalive.pid")"
  [ -x "$keep_dir/versions/race$round/goat2-host" ]
  for nested in "$keep_dir/versions/race$round"/.install.*; do
   [ ! -e "$nested" ] || { echo "round $round: a staged copy was left inside the published version" >&2; exit 1; }
  done
  stop_keepalive
 done
else
 echo 'NOT RUN: concurrent installs with real flock (flock or setsid missing, or GOAT2_TEST_FAKE_FLOCK=1)' >&2
fi
unset FAKE_NO_USER_MANAGER
rm -f "$HOME/.goat2/served"
# GOAT 2 supports Apple Silicon Macs only: fake arm64 too, or an x86_64 test host is refused as an Intel Mac.
FAKE_OS=Darwin; FAKE_ARCH=arm64; export FAKE_OS FAKE_ARCH
rm -f "$HOME/service.log" "$HOME/started"
install --archive "$scratch/host.tar.gz" --version v1
grep -q '^service install --data-dir ' "$HOME/service.log"
grep -q 'Service status confirms a running service-owned host' "$scratch/out"
# Upgrading a running managed macOS service: --no-start refuses to swap the copy the loaded job runs, so the
# installer keeps the new version installed and says how to switch the service (it never restarts it itself).
rm -f "$HOME/service.log"
FAKE_LOADED_CHANGE=1; export FAKE_LOADED_CHANGE
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'The running service keeps its current version' "$scratch/out"
grep -q "goat2-host service install --data-dir '$HOME/.goat2'" "$scratch/out"
[ "$(grep -c '^service install' "$HOME/service.log")" = 1 ]
FAKE_OS=Linux; export FAKE_OS
if install --archive "$scratch/host.tar.gz" --version v1; then echo 'Linux --no-start refusal accepted' >&2; exit 1; fi
grep -q 'service install failed (exit 1)' "$scratch/out"
FAKE_OS=Darwin; export FAKE_OS
unset FAKE_LOADED_CHANGE
FAKE_UNSUPPORTED=1; export FAKE_UNSUPPORTED
if install --archive "$scratch/host.tar.gz" --version v1; then echo 'Darwin unsupported service accepted' >&2; exit 1; fi
grep -q 'service install failed (exit 2)' "$scratch/out"
unset FAKE_UNSUPPORTED FAKE_OS FAKE_ARCH
rm "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
printf '%064d  host.tar.gz\n' 0 > "$scratch/SHA256SUMS"
sign_sums "$scratch/SHA256SUMS"
if install --archive "$scratch/host.tar.gz" --version bad; then echo 'bad checksum accepted' >&2; exit 1; fi
grep -q 'checksum mismatch' "$scratch/out"; [ ! -e "$HOME/.local/share/goat2-host/versions/bad" ]
rm "$scratch/SHA256SUMS"
if install --archive "$scratch/host.tar.gz" --version missing; then echo 'missing sums accepted' >&2; exit 1; fi
grep -q 'SHA256SUMS or --sha256 is required' "$scratch/out"; [ ! -e "$HOME/.local/share/goat2-host/versions/missing" ]
unset GOAT2_RELEASE_BASE_URL GOAT2_RELEASE_FEED_BASE_URL GOAT2_GITHUB_API_BASE || :
# 1. Test --base-url .../releases/latest/download -> immutable .../releases/download/<tag>/ rewrite.
FAKE_OS=Darwin; FAKE_ARCH=arm64; export FAKE_OS FAKE_ARCH
rel_tag=goat2-v0.1.0
mkdir -p "$scratch/gh/releases/latest/download" "$scratch/gh/releases/download/$rel_tag" "$scratch/pkg/goat2-host-darwin-arm64"
cp "$scratch/fixture/goat2-host" "$scratch/pkg/goat2-host-darwin-arm64/goat2-host"
add_server_pieces "$scratch/pkg/goat2-host-darwin-arm64"
tar -czf "$scratch/gh/releases/download/$rel_tag/goat2-host-darwin-arm64.tar.gz" -C "$scratch/pkg" goat2-host-darwin-arm64
if command -v sha256sum >/dev/null 2>&1; then
 (cd "$scratch/gh/releases/download/$rel_tag" && sha256sum goat2-host-darwin-arm64.tar.gz > SHA256SUMS)
else
 (cd "$scratch/gh/releases/download/$rel_tag" && shasum -a 256 goat2-host-darwin-arm64.tar.gz > SHA256SUMS)
fi
printf '%s\n' "$rel_tag" > "$scratch/gh/releases/latest/download/latest"
sign_sums "$scratch/gh/releases/download/$rel_tag/SHA256SUMS"
(GOAT2_RELEASE_FEED_BASE_URL="file://$scratch/gh"; export GOAT2_RELEASE_FEED_BASE_URL; install --base-url "file://$scratch/gh/releases/latest/download" --no-service)
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$rel_tag"/goat2-host) ;; *) echo 'latest/download rewrite did not install expected tag' >&2; exit 1;; esac
[ -x "$HOME/.local/bin/goat2-host" ]

# 2. Test bare public feed discovery (feeds/host-nightly.json) + checksum verification + install.
nightly_tag=goat2-v0.1.0-nightly.20261203.1
mkdir -p "$scratch/feeds" "$scratch/nightly-assets" "$scratch/api/repos/goat-si/goat2-releases/releases/tags"
cp "$scratch/gh/releases/download/$rel_tag/goat2-host-darwin-arm64.tar.gz" "$scratch/nightly-assets/goat2-host-darwin-arm64.tar.gz"
cp "$scratch/gh/releases/download/$rel_tag/SHA256SUMS" "$scratch/nightly-assets/SHA256SUMS"
nightly_sha=$(awk '{print $1}' "$scratch/nightly-assets/SHA256SUMS")
nightly_size=$(wc -c < "$scratch/nightly-assets/goat2-host-darwin-arm64.tar.gz" | tr -d ' ')
cat > "$scratch/feeds/host-nightly.json" <<EOF
{
  "schemaVersion": 1,
  "tag": "$nightly_tag",
  "version": "0.1.0-nightly.20261203.1",
  "channel": "nightly",
  "commit": "0123456789abcdef0123456789abcdef01234567",
  "shortSha": "0123456789ab",
  "sha256sumsUrl": "file://$scratch/nightly-assets/SHA256SUMS",
  "archives": {
    "darwin-arm64": {
      "fileName": "goat2-host-darwin-arm64.tar.gz",
      "url": "file://$scratch/nightly-assets/goat2-host-darwin-arm64.tar.gz",
      "sha256": "$nightly_sha",
      "size": $nightly_size
    }
  }
}
EOF
GOAT2_RELEASE_FEED_BASE_URL="file://$scratch/feeds"; export GOAT2_RELEASE_FEED_BASE_URL
sums="$scratch/nightly-assets/SHA256SUMS"
assert_refused --channel nightly
printf 'invalid\n' > "$sums.sig"
assert_refused --channel nightly
cp "$scratch/SHA256SUMS.sig" "$sums.sig"
assert_refused --channel nightly
sign_sums "$sums"
# Even a whitespace change leaves the archive digest correct but invalidates the signature.
printf '\n' >> "$sums"
assert_refused --channel nightly
sign_sums "$sums"
install --channel nightly --no-service
[ -f "$HOME/ran-host" ] && [ -f "$HOME/ran-node" ] || exit 1
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$nightly_tag"/goat2-host) ;; *) echo 'host-nightly.json feed did not install expected tag' >&2; exit 1;; esac

# The default Stable channel reports a missing feed without attempting a Nightly download.
# A subshell keeps the settings to one install: macOS sh would leave "NAME=value install" set afterwards.
mkdir -p "$scratch/http-bin"
cat > "$scratch/http-bin/curl" <<'EOF'
#!/bin/sh
for arg; do
 case $arg in
  https://fixtures.invalid/feeds/host-latest.json) printf '%s\n' "${FAKE_FEED_HTTP_STATUS:-404}"; exit 22;;
  https://fixtures.invalid/feeds/host-nightly.json) printf '%s\n' 'unexpected Nightly fallback' >&2; exit 1;;
 esac
done
exit 1
EOF
chmod +x "$scratch/http-bin/curl"
if (PATH="$scratch/http-bin:$PATH" GOAT2_RELEASE_FEED_BASE_URL=https://fixtures.invalid/feeds; install --no-service); then
 echo 'missing stable feed accepted' >&2; exit 1
fi
grep -q 'no Stable host release is available yet; retry with --channel nightly' "$scratch/out"
if grep -q 'unexpected Nightly fallback' "$scratch/out"; then exit 1; fi
if (PATH="$scratch/http-bin:$PATH" GOAT2_RELEASE_FEED_BASE_URL=https://fixtures.invalid/feeds FAKE_FEED_HTTP_STATUS=503; export FAKE_FEED_HTTP_STATUS; install --no-service); then
 echo 'broken stable feed accepted' >&2; exit 1
fi
grep -q 'could not fetch release feed' "$scratch/out"
if grep -q 'no Stable host release' "$scratch/out"; then exit 1; fi

stable_tag=goat2-v0.1.0
sed "s/$nightly_tag/$stable_tag/g; s/0\.1\.0-nightly\.20261203\.1/0.1.0/g; s/\"channel\": \"nightly\"/\"channel\": \"stable\"/g" \
 "$scratch/feeds/host-nightly.json" > "$scratch/feeds/host-latest.json"
install --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$stable_tag"/goat2-host) ;; *) echo 'default install did not select the stable feed' >&2; exit 1;; esac

# 3. Test explicit --version tag via GitHub Releases API fixture.
cat > "$scratch/api/repos/goat-si/goat2-releases/releases/tags/$nightly_tag" <<EOF
{
  "tag_name": "$nightly_tag",
  "assets": [
    {"name": "goat2-host-darwin-arm64.tar.gz", "browser_download_url": "file://$scratch/nightly-assets/goat2-host-darwin-arm64.tar.gz"},
    {"name": "SHA256SUMS", "browser_download_url": "file://$scratch/nightly-assets/SHA256SUMS"},
    {"name": "SHA256SUMS.sig", "browser_download_url": "file://$scratch/nightly-assets/SHA256SUMS.sig"}
  ]
}
EOF
GOAT2_GITHUB_API_BASE="file://$scratch/api"; export GOAT2_GITHUB_API_BASE
install --version "$nightly_tag" --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$nightly_tag"/goat2-host) ;; *) echo 'explicit --version API lookup did not install expected tag' >&2; exit 1;; esac

# GitHub can return 403 for either a rate limit or an unrelated access denial.
GOAT2_GITHUB_API_BASE='http://127.0.0.1:1'
cat > "$scratch/bin/curl" <<'CURL'
#!/bin/sh
while [ "$#" -gt 1 ]; do
 case $1 in
  -f*) fail_on_error=true;;
  -D) printf 'HTTP/2 302\r\nx-ratelimit-remaining: 0\r\n\r\nHTTP/2 %s\r\nx-ratelimit-remaining: %s\r\n\r\n' "$FAKE_HTTP_STATUS" "$FAKE_RATE_REMAINING" > "$2"; shift;;
  -o)
   if [ "${fail_on_error:-false}" != true ]; then
    printf '{"message":"%s"}\n' "$FAKE_HTTP_MESSAGE" > "$2"
   fi
   shift;;
 esac
 shift
done
[ "${fail_on_error:-false}" != true ] || exit 22
CURL
chmod +x "$scratch/bin/curl"
for response in primary forbidden secondary too-many; do
 case $response in
  primary) FAKE_HTTP_STATUS=403; FAKE_RATE_REMAINING=0; FAKE_HTTP_MESSAGE='API rate limit exceeded';;
  forbidden) FAKE_HTTP_STATUS=403; FAKE_RATE_REMAINING=1; FAKE_HTTP_MESSAGE='Resource not accessible';;
  secondary) FAKE_HTTP_STATUS=403; FAKE_RATE_REMAINING=1; FAKE_HTTP_MESSAGE='You have exceeded a secondary rate limit.';;
  too-many) FAKE_HTTP_STATUS=429; FAKE_RATE_REMAINING=1; FAKE_HTTP_MESSAGE='Too many requests';;
 esac
 export FAKE_HTTP_STATUS FAKE_RATE_REMAINING FAKE_HTTP_MESSAGE
 if install --version "$nightly_tag" --no-service; then echo 'failed API response installed' >&2; exit 1; fi
 case $response in
  forbidden)
   grep -Fq 'could not fetch release metadata' "$scratch/out"
   if grep -Fq 'GitHub API rate limit' "$scratch/out"; then echo 'unrelated 403 called a rate limit' >&2; exit 1; fi;;
  *) grep -Fq 'GitHub API rate limit' "$scratch/out" && grep -Fq -- '--archive' "$scratch/out" || exit 1;;
 esac
done
rm "$scratch/bin/curl"
GOAT2_GITHUB_API_BASE="file://$scratch/api"

# 3b. Live Nightly report 2026-12-12: SSH host prepare turns the Nightly host feed into the repository's
# releases/download base and pins the tag the feed names (host_prepare/run.rs). That base installs a pinned tag, the
# newest or an older one. Without a version it asks for <base>/latest, which GitHub does not serve: the 404 the report saw.
feed_new=goat2-v0.1.0-nightly.20261212.2; feed_old=goat2-v0.1.0-nightly.20261211.1
for t in "$feed_new" "$feed_old"; do
 mkdir -p "$scratch/ghfeed/releases/download/$t"
 cp "$scratch/gh/releases/download/$rel_tag/goat2-host-darwin-arm64.tar.gz" "$scratch/gh/releases/download/$rel_tag/SHA256SUMS" "$scratch/gh/releases/download/$rel_tag/SHA256SUMS.sig" "$scratch/ghfeed/releases/download/$t/"
done
for t in "$feed_new" "$feed_old"; do
 install --base-url "file://$scratch/ghfeed/releases/download" --version "$t" --no-service
 case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$t"/goat2-host) ;; *) echo "releases/download base did not install $t" >&2; exit 1;; esac
done
if install --base-url "file://$scratch/ghfeed/releases/download" --no-service; then echo 'releases/download base without a version installed' >&2; exit 1; fi
grep -q 'could not resolve latest version' "$scratch/out"

# 3c. On every download path the archive is requested only after the signed checksums verified, whatever this machine
# has to verify them with. "old" has no python3, no jq and a LibreSSL: it must do everything with Perl.
dl=$scratch/dl; t1=goat2-v0.1.0-nightly.20261224.2; t2=goat2-v0.1.0-nightly.20261224.1
good_dir=$scratch/gh/releases/download/$rel_tag; dl_asset=goat2-host-darwin-arm64.tar.gz
mkdir -p "$dl/$t1" "$dl/$t2" "$dl/api/repos/goat-si/goat2-releases/releases/tags"
for t in "$t1" "$t2"; do cp "$good_dir/$dl_asset" "$good_dir/SHA256SUMS" "$good_dir/SHA256SUMS.sig" "$dl/$t/"; done
cat > "$dl/host-nightly.json" <<EOF
{"tag":"$t1","sha256sumsUrl":"file://$dl/$t1/SHA256SUMS","archives":{"darwin-arm64":{"fileName":"$dl_asset","url":"file://$dl/$t1/$dl_asset"}}}
EOF
cat > "$dl/api/repos/goat-si/goat2-releases/releases/tags/$t2" <<EOF
{"assets":[{"name":"notes.txt"},{"name":"$dl_asset","browser_download_url":"file://$dl/$t2/$dl_asset"},
{"name":"SHA256SUMS","browser_download_url":"file://$dl/$t2/SHA256SUMS"},{"name":"SHA256SUMS.sig","browser_download_url":"file://$dl/$t2/SHA256SUMS.sig"}]}
EOF
mkdir "$scratch/log-bin" "$scratch/old-bin" "$scratch/crash-bin" "$scratch/silent-bin"
cat > "$scratch/log-bin/curl" <<EOF
#!/bin/sh
for arg; do case \$arg in *://*) printf '%s\n' "\$arg" >> "\$HOME/requests.log";; esac; done
exec '$(command -v curl)' "\$@"
EOF
chmod +x "$scratch/log-bin/curl"
for tool in awk basename cat chmod cmp cp cut date diff dirname env find grep gzip head id ln ls mkdir mktemp mv perl readlink rm sed sh sha256sum sha512sum shasum sleep sort tar tr uname wc; do
 tool_path=$(command -v "$tool") || continue
 ln -s "$tool_path" "$scratch/old-bin/$tool"
done
cp "$scratch/log-bin/curl" "$scratch/old-bin/curl"
printf '#!/bin/sh\necho "LibreSSL 3.3.6"\n' > "$scratch/old-bin/openssl"; chmod +x "$scratch/old-bin/openssl"
# A python3 that reads JSON but dies, or says nothing with exit 0, when it should check the signature; and one whose
# cryptography is too old for the call (Ubuntu 20.04 has 2.8, whose loader wants a backend argument).
machines='system old'
if python3 -I -c 'import json' 2>/dev/null; then
 machines='system old crash silent'
 for kind in crash silent; do
  code=0; [ "$kind" = silent ] || code=1
  printf '#!/bin/sh\n[ "$2" != - ] || exit %s\nexec %s "$@"\n' "$code" "$(command -v python3)" > "$scratch/$kind-bin/python3"
  cp "$scratch/old-bin/openssl" "$scratch/$kind-bin/openssl"; chmod +x "$scratch/$kind-bin/python3"
 done
 machines="$machines dated"
 mkdir -p "$scratch/dated-bin" "$scratch/dated/cryptography/hazmat/primitives" "$scratch/dated/cryptography/hazmat/backends"
 for module in cryptography cryptography/hazmat cryptography/hazmat/primitives; do : > "$scratch/dated/$module/__init__.py"; done
 printf 'class InvalidSignature(Exception): pass
' > "$scratch/dated/cryptography/exceptions.py"
 printf 'def default_backend(): raise RuntimeError("no Ed25519 here")
' > "$scratch/dated/cryptography/hazmat/backends/__init__.py"
 printf 'def load_pem_public_key(data, backend): raise RuntimeError("unsupported")
' > "$scratch/dated/cryptography/hazmat/primitives/serialization.py"
 cat > "$scratch/dated-bin/python3" <<EOF
#!/bin/sh
[ "\$2" = - ] || exec '$(command -v python3)' "\$@"
exec '$(command -v python3)' -I -c 'import sys; sys.path.insert(0, "$scratch/dated"); sys.argv = sys.argv[1:]; exec(sys.stdin.read())' - "\$3"
EOF
 cp "$scratch/old-bin/openssl" "$scratch/dated-bin/openssl"; chmod +x "$scratch/dated-bin/python3"
else echo 'NOT RUN: a python3 that fails to verify (no working python3 here)' >&2; fi
machine_path() {
 case $1 in
  system) printf '%s' "$scratch/log-bin:$PATH";;
  old) printf '%s' "$scratch/old-bin";;
  *) printf '%s' "$scratch/$1-bin:$scratch/log-bin:$PATH";;
 esac
}
on_machine() { # <machine> <installer arguments...>
 machine=$1; shift; : > "$HOME/requests.log"
 PATH=$(machine_path "$machine") GOAT2_RELEASE_FEED_BASE_URL="file://$dl" GOAT2_GITHUB_API_BASE="file://$dl/api" \
  /bin/sh "$installer" "$@" >"$scratch/out" 2>&1
}
download() { # <machine> <download path> [more arguments]
 from=$1; route=$2; shift 2
 case $route in
  feed) set -- --base-url "file://$dl/host-nightly.json" "$@"; tag=$t1;;
  feed-older) set -- --base-url "file://$dl/host-nightly.json" --version "$t2" "$@"; tag=$t2;;
  folder) set -- --base-url "file://$dl" --version "$t2" "$@"; tag=$t2;;
  channel) set -- --channel nightly "$@"; tag=$t1;;
  tag) set -- --version "$t2" "$@"; tag=$t2;;
 esac
 # The launchers go too: the installer refuses to replace one whose version folder is gone.
 rm -rf "$HOME/.local/share/goat2-host/versions/$tag" "$HOME/ran-host" "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
 on_machine "$from" "$@" --no-service
}
refused_before_archive() { # <expected message> <machine> <download path> [more arguments]
 expected=$1; shift
 if download "$@"; then echo "$*: untrusted release installed" >&2; exit 1; fi
 grep -Fq "$expected" "$scratch/out" || { echo "$*: refused without '$expected'" >&2; exit 1; }
 if grep -q 'tar\.gz' "$HOME/requests.log"; then echo "$*: the archive was requested before its checksums verified" >&2; exit 1; fi
 [ ! -e "$HOME/ran-host" ] && [ ! -e "$HOME/.local/share/goat2-host/versions/$tag" ] || { echo "$*: something ran or was installed" >&2; exit 1; }
}
installed_after_checksums() { # <machine> <download path>
 download "$@" || { echo "$*: a signed release was refused" >&2; exit 1; }
 [ -e "$HOME/.local/share/goat2-host/versions/$tag/goat2-host" ]
 case $(tail -n 2 "$HOME/requests.log" | tr '\n' ' ') in */SHA256SUMS.sig*/"$dl_asset ") ;; *) echo "$*: unexpected request order" >&2; cat "$HOME/requests.log" >&2; exit 1;; esac
}
routes='feed feed-older folder channel tag'
bad_signature='SHA256SUMS signature verification failed'
for machine_name in $machines; do
 for route_name in $routes; do installed_after_checksums "$machine_name" "$route_name"; done
 refused_before_archive 'checksum mismatch with SHA256SUMS' "$machine_name" folder --sha256 "$(printf '%064d' 0)"
 for t in "$t1" "$t2"; do printf '\n' >> "$dl/$t/SHA256SUMS"; done
 for route_name in $routes; do refused_before_archive "$bad_signature" "$machine_name" "$route_name"; done
 cp "$good_dir/SHA256SUMS" "$dl/$t1/"; : > "$dl/$t2/SHA256SUMS"
 refused_before_archive "$bad_signature" "$machine_name" folder
 # A signature over other bytes by the right key, then one over these bytes by another key.
 cp "$good_dir/SHA256SUMS" "$dl/$t2/"; printf 'other\n' > "$scratch/other"; sign_sums "$scratch/other"; cp "$scratch/other.sig" "$dl/$t2/SHA256SUMS.sig"
 refused_before_archive "$bad_signature" "$machine_name" folder
 new_key "$scratch/attacker.pem" > /dev/null; sign_with "$scratch/attacker.pem" "$dl/$t2/SHA256SUMS"
 refused_before_archive "$bad_signature" "$machine_name" folder
 printf 'AAAA\n' > "$dl/$t2/SHA256SUMS.sig"
 refused_before_archive 'invalid SHA256SUMS.sig' "$machine_name" folder
 rm "$dl/$t2/SHA256SUMS.sig"
 refused_before_archive 'SHA256SUMS.sig download failed' "$machine_name" folder
 printf '%064d  another-file.tar.gz\n' 0 > "$dl/$t2/SHA256SUMS"; sign_sums "$dl/$t2/SHA256SUMS"
 refused_before_archive "missing or duplicate checksum for $dl_asset" "$machine_name" folder
 # Signed checksums that do not match the archive: requested, never run.
 printf '%064d  %s\n' 0 "$dl_asset" > "$dl/$t2/SHA256SUMS"; sign_sums "$dl/$t2/SHA256SUMS"
 if download "$machine_name" folder; then echo "$machine_name: checksum mismatch installed" >&2; exit 1; fi
 grep -q "checksum mismatch for $dl_asset" "$scratch/out"; [ ! -e "$HOME/ran-host" ]
 cp "$good_dir/SHA256SUMS" "$good_dir/SHA256SUMS.sig" "$dl/$t2/"
done
# Perl reads the other JSON too: the archive's own version, the host and service status, and it refuses what the others do.
on_machine old --archive "$good_dir/$dl_asset" --version from-perl
grep -q 'Service status confirms a running service-owned host' "$scratch/out"
rm -f "$HOME/service.log" "$HOME/started"
on_machine old --binary "$scratch/fixture/goat2-host" --sha256 "$(sha_of "$scratch/fixture/goat2-host")" --no-service
grep -q 'Version test (from goat2-host version)' "$scratch/out"
cp "$dl/host-nightly.json" "$scratch/feed.json"
for reader in system old; do
 for bad in 'not JSON' '[]' '{"tag":5,"sha256sumsUrl":"x","archives":{}}' '{"tag":"v","sha256sumsUrl":"x","archives":[]}' '{"tag":"v","sha256sumsUrl":"x","archives":{"darwin-arm64":{"fileName":"f","url":null}}}'; do
  printf '%s\n' "$bad" > "$dl/host-nightly.json"
  refused_before_archive 'invalid release feed JSON' "$reader" channel
 done
 printf '%s\n' '{"tag":"v","sha256sumsUrl":"x","archives":{}}' > "$dl/host-nightly.json"
 refused_before_archive 'platform darwin-arm64 is not published' "$reader" channel
 cp "$scratch/feed.json" "$dl/host-nightly.json"
 FAKE_BAD_STATUS=1; export FAKE_BAD_STATUS
 if on_machine "$reader" --archive "$good_dir/$dl_asset" --version from-perl; then echo "$reader: invalid status accepted" >&2; exit 1; fi
 grep -q 'cannot determine host status' "$scratch/out"
 unset FAKE_BAD_STATUS
done
rm -f "$HOME/service.log" "$HOME/started"
# With no verifier at all the installer stops. A checksum alone never installs a download.
rm "$scratch/old-bin/perl"
refused_before_archive 'SHA256SUMS verification requires OpenSSL 3+' old folder
# The macOS python3 stub is never started: it needs the developer tools xcode-select names.
if [ -x /usr/bin/python3 ] && [ "$(command -v python3)" = /usr/bin/python3 ]; then
 mkdir -p "$scratch/xcode-bin" "$scratch/tools/usr/bin"
 sed -n '/^python3_runs() {$/,/^}$/p' "$installer" > "$scratch/python3-runs.sh"
 printf 'python3_runs\n' >> "$scratch/python3-runs.sh"
 printf '#!/bin/sh\n[ -z "$FAKE_TOOLS" ] && exit 2\nprintf "%%s\\n" "$FAKE_TOOLS"\n' > "$scratch/xcode-bin/xcode-select"; chmod +x "$scratch/xcode-bin/xcode-select"
 for tools in '' "$scratch/tools"; do
  for system_bin in /usr/bin /usr/bin/ //usr/bin; do
   for shell in sh dash; do
    command -v "$shell" >/dev/null 2>&1 || continue
    if FAKE_TOOLS=$tools PATH="$scratch/xcode-bin:$system_bin:/bin" "$shell" "$scratch/python3-runs.sh"; then echo "$shell started the python3 stub in $system_bin (developer folder '$tools')" >&2; exit 1; fi
   done
  done
 done
 ln -s /usr/bin/python3 "$scratch/tools/usr/bin/python3"
 FAKE_TOOLS=$scratch/tools PATH="$scratch/xcode-bin:$PATH" sh "$scratch/python3-runs.sh"
else echo 'NOT RUN: python3 stub guard (python3 is not /usr/bin/python3 here)' >&2; fi

# 4. Refuse missing platform in feed.
FAKE_OS=Linux; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
if install --channel nightly --no-service; then echo 'missing platform accepted' >&2; exit 1; fi
grep -q 'platform linux-x64 is not published' "$scratch/out"

# 5. Refuse tampered SHA256SUMS in feed download.
FAKE_OS=Darwin; FAKE_ARCH=arm64; export FAKE_OS FAKE_ARCH
printf '%064d  goat2-host-darwin-arm64.tar.gz\n' 0 > "$scratch/nightly-assets/SHA256SUMS"
sign_sums "$scratch/nightly-assets/SHA256SUMS"
rm -rf "$HOME/.local/share/goat2-host/versions/$nightly_tag"
if install --channel nightly --no-service; then echo 'tampered feed checksum accepted' >&2; exit 1; fi
grep -q 'checksum mismatch' "$scratch/out"
[ ! -e "$HOME/.local/share/goat2-host/versions/$nightly_tag" ]

# 6. Refuse invalid channel / repo flags.
if install --channel beta --no-service; then echo 'invalid channel accepted' >&2; exit 1; fi
if install --repo ../evil --no-service; then echo 'invalid repo accepted' >&2; exit 1; fi

# 7. Full runtime inventory archive installs all 4 binaries and catches sidecar byte drift & inventory mismatch.
rm -f "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
mkdir -p "$scratch/full-a/goat2-host-darwin-arm64" "$scratch/full-b/goat2-host-darwin-arm64"
cp "$scratch/fixture/goat2-host" "$scratch/full-a/goat2-host-darwin-arm64/goat2-host"
add_server_pieces "$scratch/full-a/goat2-host-darwin-arm64"
for sidecar in goat2 goat2-acp-mcp-bridge goat2-screen-cell; do
 printf '#!/bin/sh\necho %s-v1\n' "$sidecar" > "$scratch/full-a/goat2-host-darwin-arm64/$sidecar"
 chmod +x "$scratch/full-a/goat2-host-darwin-arm64/$sidecar"
done
tar -czf "$scratch/full-a.tar.gz" -C "$scratch/full-a" goat2-host-darwin-arm64
if command -v sha256sum >/dev/null 2>&1; then
 full_a_sha=$(sha256sum < "$scratch/full-a.tar.gz" | cut -d ' ' -f 1)
else
 full_a_sha=$(shasum -a 256 < "$scratch/full-a.tar.gz" | cut -d ' ' -f 1)
fi
install --archive "$scratch/full-a.tar.gz" --sha256 "$full_a_sha" --version full-v1 --no-service
for bin_name in goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell; do
 [ -f "$HOME/.local/share/goat2-host/versions/full-v1/$bin_name" ]
 [ -x "$HOME/.local/share/goat2-host/versions/full-v1/$bin_name" ]
 [ ! -L "$HOME/.local/share/goat2-host/versions/full-v1/$bin_name" ]
done
# Idempotent reinstall with identical sidecars succeeds.
install --archive "$scratch/full-a.tar.gz" --sha256 "$full_a_sha" --version full-v1 --no-service
# Sidecar byte drift on same version fails closed.
cp -R "$scratch/full-a/goat2-host-darwin-arm64/." "$scratch/full-b/goat2-host-darwin-arm64/"
printf '#!/bin/sh\necho goat2-screen-cell-drifted\n' > "$scratch/full-b/goat2-host-darwin-arm64/goat2-screen-cell"
chmod +x "$scratch/full-b/goat2-host-darwin-arm64/goat2-screen-cell"
tar -czf "$scratch/full-b.tar.gz" -C "$scratch/full-b" goat2-host-darwin-arm64
if command -v sha256sum >/dev/null 2>&1; then
 full_b_sha=$(sha256sum < "$scratch/full-b.tar.gz" | cut -d ' ' -f 1)
else
 full_b_sha=$(shasum -a 256 < "$scratch/full-b.tar.gz" | cut -d ' ' -f 1)
fi
if install --archive "$scratch/full-b.tar.gz" --sha256 "$full_b_sha" --version full-v1 --no-service; then
 echo 'sidecar byte drift accepted on same version' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"
# Missing sidecar inventory mismatch on same version also fails closed.
if command -v sha256sum >/dev/null 2>&1; then
 host_only_sha=$(sha256sum < "$scratch/host.tar.gz" | cut -d ' ' -f 1)
else
 host_only_sha=$(shasum -a 256 < "$scratch/host.tar.gz" | cut -d ' ' -f 1)
fi
if install --archive "$scratch/host.tar.gz" --sha256 "$host_only_sha" --version full-v1 --no-service; then
 echo 'inventory mismatch accepted on same version' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"

# 8. Without --version (or with --version latest) an archive installs under the version in its runtime-manifest.json
#    and a binary under the version it reports; an explicit --version still wins; a bad or missing version is refused.
mkdir -p "$scratch/mf/goat2-host-darwin-arm64"
cp "$scratch/fixture/goat2-host" "$scratch/mf/goat2-host-darwin-arm64/goat2-host"
# A macOS server archive must be complete too; manifest_archive then replaces the stub runtime-manifest.json.
add_server_pieces "$scratch/mf/goat2-host-darwin-arm64"
manifest_archive() {
 printf '%s\n' "$1" > "$scratch/mf/goat2-host-darwin-arm64/runtime-manifest.json"
 tar -czf "$scratch/mf.tar.gz" -C "$scratch/mf" goat2-host-darwin-arm64
 mf_sha=$(sha_of "$scratch/mf.tar.gz")
}
launcher_version() { case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$1"/goat2-host) ;; *) echo "launcher does not point at version $1" >&2; exit 1;; esac; }
manifest_archive '{"schemaVersion":1,"version":"0.2.0-nightly.20261204.1","channel":"nightly","platform":"darwin","arch":"arm64"}'
for flag in '' latest; do
 if [ -n "$flag" ]; then install --archive "$scratch/mf.tar.gz" --sha256 "$mf_sha" --version "$flag" --no-service
 else install --archive "$scratch/mf.tar.gz" --sha256 "$mf_sha" --no-service; fi
 launcher_version 0.2.0-nightly.20261204.1
 grep -q 'Version 0.2.0-nightly.20261204.1 (from runtime-manifest.json)' "$scratch/out"
done
[ ! -e "$HOME/.local/share/goat2-host/versions/latest" ]
install --archive "$scratch/mf.tar.gz" --sha256 "$mf_sha" --version mf-explicit --no-service
launcher_version mf-explicit
for bad in '{"version":"../evil"}' '{"version":"latest"}' '{"version":""}' '{"schemaVersion":1}' 'not JSON'; do
 manifest_archive "$bad"
 if install --archive "$scratch/mf.tar.gz" --sha256 "$mf_sha" --no-service; then echo "manifest $bad accepted" >&2; exit 1; fi
 grep -q 'runtime-manifest.json' "$scratch/out"
 launcher_version mf-explicit
done
[ ! -e "$HOME/.local/share/goat2-host/evil" ] && [ ! -e "$HOME/.local/share/goat2-host/versions/latest" ]
rm "$scratch/mf/goat2-host-darwin-arm64/runtime-manifest.json"
tar -czf "$scratch/mf.tar.gz" -C "$scratch/mf" goat2-host-darwin-arm64
if install --archive "$scratch/mf.tar.gz" --sha256 "$(sha_of "$scratch/mf.tar.gz")" --no-service; then echo 'archive without manifest or --version accepted' >&2; exit 1; fi
# The complete-archive check refuses it before version detection; either refusal names the missing manifest.
grep -Eq 'archive (has no runtime-manifest.json; pass --version|lacks runtime-manifest.json)' "$scratch/out"
install --binary "$scratch/fixture/goat2-host" --sha256 "$(sha_of "$scratch/fixture/goat2-host")" --no-service
launcher_version test
grep -q 'Version test (from goat2-host version)' "$scratch/out"

# 9. Parallel installs of one new version all succeed and leave no staged copy inside the published folder.
par_install() { sh "$installer" --archive "$scratch/host.tar.gz" --sha256 "$host_only_sha" --version "par$1" --no-service >"$scratch/out-par$2" 2>&1; }
for round in 1 2 3 4 5 6 7 8; do
 par_install "$round" 1 & p1=$!
 par_install "$round" 2 & p2=$!
 par_install "$round" 3 & p3=$!
 for p in "$p1" "$p2" "$p3"; do wait "$p" || { echo "round $round: a parallel install of one version failed" >&2; cat "$scratch"/out-par* >&2; exit 1; }; done
 for nested in "$HOME/.local/share/goat2-host/versions/par$round"/.install.* "$HOME/.local/share/goat2-host/versions/par$round/version"; do
  [ ! -e "$nested" ] || { echo "round $round: a staged copy was left inside the published version" >&2; exit 1; }
 done
done

# 10. Linux: a complete server archive puts every piece beside goat2-host; one that lacks a piece is refused.
FAKE_OS=Linux; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
rm -f "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-full --no-service
for piece in speech-engine/contract.json speech-engine/libtranscribe.so node/bin/node hc herdr-core/LICENSE goat2-screen-cell goat2-pen; do
 [ -f "$HOME/.local/share/goat2-host/versions/linux-full/$piece" ] || { echo "linux install lacks $piece" >&2; exit 1; }
done
[ -x "$HOME/.local/share/goat2-host/versions/linux-full/hc" ] && [ -x "$HOME/.local/share/goat2-host/versions/linux-full/node/bin/node" ] && [ -x "$HOME/.local/share/goat2-host/versions/linux-full/goat2-pen" ]
# Reinstalling the same version with a piece removed there is not the same install.
rm "$HOME/.local/share/goat2-host/versions/linux-full/herdr-core/LICENSE"
if install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-full --no-service; then
 echo 'same version without herdr-core/LICENSE accepted' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"
# A changed file inside a bundled folder is not the same install either (terra P2).
install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-dep --no-service
printf 'changed\n' > "$HOME/.local/share/goat2-host/versions/linux-dep/node/LICENSE"
if install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-dep --no-service; then
 echo 'same version with a changed bundled file accepted' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"
for missing in speech-engine/contract.json speech-engine/libtranscribe.so node/bin/node hc libonnxruntime.so goat2-screen-cell goat2-pen release-public-key.pem; do
 rm -rf "$scratch/partial"; cp -R "$scratch/fixture" "$scratch/partial"; rm -rf "${scratch:?}/partial/$missing"
 tar -czf "$scratch/partial.tar.gz" -C "$scratch/partial" .
 if install --archive "$scratch/partial.tar.gz" --sha256 "$(sum_of "$scratch/partial.tar.gz")" --version partial --no-service; then
  echo "server archive without $missing accepted" >&2; exit 1
 fi
 grep -q "archive lacks $missing" "$scratch/out" || { echo "no refusal naming $missing" >&2; exit 1; }
 [ ! -e "$HOME/.local/share/goat2-host/versions/partial" ]
done
# 11. The sandbox launcher goat2-sandbox-exec: an archive without it installs with one line saying so, an archive with it
#     puts it executable beside goat2-host, an update brings its own copy and a rollback the older one.
no_launcher='This archive has no goat2-sandbox-exec'
versions=$HOME/.local/share/goat2-host/versions
launcher_archive() { # <name> <launcher text, empty for none>
 rm -rf "$scratch/launcher"; cp -R "$scratch/fixture" "$scratch/launcher"
 # Not executable in the archive: the installer sets the mode.
 [ -z "$2" ] || printf '#!/bin/sh\necho %s\n' "$2" > "$scratch/launcher/goat2-sandbox-exec"
 tar -czf "$scratch/$1.tar.gz" -C "$scratch/launcher" .
}
install_launcher_archive() { install --archive "$scratch/$1.tar.gz" --sha256 "$(sum_of "$scratch/$1.tar.gz")" --version "$1" --no-service; }
# What the launcher beside the installed goat2-host prints, found the way the host does (its own real folder).
active_launcher() { "$(dirname "$(readlink "$HOME/.local/bin/goat2-host")")/goat2-sandbox-exec"; }
launcher_archive sandbox-old ''; launcher_archive sandbox-v1 one; launcher_archive sandbox-v2 two
for FAKE_OS in Linux Darwin; do
 if [ "$FAKE_OS" = Linux ]; then FAKE_ARCH=x86_64; else FAKE_ARCH=arm64; fi
 rm -rf "$versions/sandbox-old" "$versions/sandbox-v1" "$versions/sandbox-v2"
 install_launcher_archive sandbox-old
 [ "$(grep -c "$no_launcher" "$scratch/out")" -eq 1 ] || { echo "$FAKE_OS: no single line about the missing launcher" >&2; exit 1; }
 launcher_version sandbox-old
 [ ! -e "$versions/sandbox-old/goat2-sandbox-exec" ]
 for step in v1:one v2:two v1:one; do
  install_launcher_archive "sandbox-${step%%:*}"
  if grep -q "$no_launcher" "$scratch/out"; then echo "$FAKE_OS: a present launcher was reported missing" >&2; exit 1; fi
  [ "$(active_launcher)" = "${step#*:}" ] || { echo "$FAKE_OS: the launcher does not belong to ${step%%:*}" >&2; exit 1; }
 done
 # Back to a version from before the launcher: none is left beside the host.
 install_launcher_archive sandbox-old
 launcher_version sandbox-old
 [ ! -e "$(dirname "$(readlink "$HOME/.local/bin/goat2-host")")/goat2-sandbox-exec" ]
done
# Two launchers in one archive are refused, like every other binary.
mkdir "$scratch/launcher/extra"; cp "$scratch/launcher/goat2-sandbox-exec" "$scratch/launcher/extra/"
tar -czf "$scratch/sandbox-twice.tar.gz" -C "$scratch/launcher" .
if install_launcher_archive sandbox-twice; then echo 'two sandbox launchers accepted' >&2; exit 1; fi
grep -q 'multiple goat2-sandbox-exec binaries' "$scratch/out"

# 9. Intel (x86_64) Macs fail fast before any download.
FAKE_OS=Darwin; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
if install --version v1 --no-service; then echo 'darwin-x64 accepted' >&2; exit 1; fi
grep -q 'Intel (x86_64) Macs are not supported' "$scratch/out"
unset FAKE_OS FAKE_ARCH GOAT2_RELEASE_FEED_BASE_URL GOAT2_GITHUB_API_BASE

# 12. P1-7: --base-url scheme validation, loopback/userinfo SSRF refusal, and strict curl/wget protocol flags.
FAKE_OS=Darwin; FAKE_ARCH=arm64; export FAKE_OS FAKE_ARCH
mkdir -p "$scratch/ssrf-deny-bin"
cat > "$scratch/ssrf-deny-bin/curl" <<'CURL'
#!/bin/sh
echo "FORBIDDEN_CURL_CALLED $*" >> "$HOME/forbidden-curl.log"
exit 99
CURL
chmod +x "$scratch/ssrf-deny-bin/curl"
_at='@'
for bad_url in \
 'http://example.com/releases' \
 "http://localhost:80${_at}169.254.169.254/releases" \
 'https://:443/releases' \
 "https://user${_at}example.com/releases" \
 'https://0/releases' \
 'https://0.0/releases' \
 'https://0177.0.0.1/releases' \
 'https://2130706433/releases' \
 'https://0x7f000001/releases' \
 'https://0x7f.0.0.1/releases' \
 'file:///etc/passwd' \
 'gopher://127.0.0.1:70/_GET'
do
 : > "$HOME/forbidden-curl.log"
 if (PATH="$scratch/ssrf-deny-bin:$PATH"; install --base-url "$bad_url" --version v1 --no-service); then
  echo "unsafe --base-url accepted: $bad_url" >&2; exit 1
 fi
 if [ -s "$HOME/forbidden-curl.log" ]; then
  echo "unsafe --base-url reached curl before validation: $bad_url ($(cat "$HOME/forbidden-curl.log"))" >&2; exit 1
 fi
done
# Verify remote HTTPS redirects to alternate IPv6/IPv4 loopback/unspecified forms are refused.
mkdir -p "$scratch/ssrf-curl-bin"
for redir_target in \
 'https://127.0.0.1:3773/secret' \
 'https://[0::1]:3773/secret' \
 'https://[::0001]/secret' \
 'https://[0:0::1]/secret' \
 'https://[::0]/secret' \
 'https://[0:0:0:0:0:0:0:0]/secret' \
 'https://[0:0:0:0:0:ffff:127.0.0.1]/secret' \
 'https://[0::ffff:127.0.0.1]/secret' \
 'https://[::ffff:7f00:0001]/secret' \
 'https://[::ffff:0000:0000]/secret' \
 'https://0177.0.0.1/secret' \
 'https://2130706433/secret' \
 'https://0x7f000001/secret' \
 'https://0/secret'
do
 cat > "$scratch/ssrf-curl-bin/curl" <<CURL
#!/bin/sh
printf '%s\n' "\$@" > "\$HOME/curl-args.log"
hdr=''; out=''
while [ "\$#" -gt 0 ]; do
 case \$1 in
  -D) hdr=\$2; shift 2;;
  -o) out=\$2; shift 2;;
  *) shift;;
 esac
done
if [ -n "\$hdr" ]; then
 printf 'HTTP/2 302\r\nLocation: $redir_target\r\n\r\n' > "\$hdr"
fi
[ -z "\$out" ] || : > "\$out"
printf '302\n'
exit 0
CURL
 chmod +x "$scratch/ssrf-curl-bin/curl"
 if (PATH="$scratch/ssrf-curl-bin:$PATH"; install --base-url 'https://releases.example.com/host-nightly.json' --no-service); then
  echo "HTTPS redirect to $redir_target accepted" >&2; exit 1
 fi
 grep -Fq 'unsafe' "$scratch/out" || grep -Fq 'refusing' "$scratch/out" || {
  echo "expected URL refusal for $redir_target, got: $(cat "$scratch/out")" >&2; exit 1
 }
done
grep -Fqx -- '--proto' "$HOME/curl-args.log" || { echo 'curl missing --proto' >&2; exit 1; }
grep -Fqx -- '=https' "$HOME/curl-args.log" || { echo 'curl missing =https' >&2; exit 1; }
grep -Fqx -- '--proto-redir' "$HOME/curl-args.log" || { echo 'curl missing --proto-redir' >&2; exit 1; }
grep -Fqx -- '--tlsv1.2' "$HOME/curl-args.log" || { echo 'curl missing --tlsv1.2' >&2; exit 1; }
# Verify hostless relative Location on authority-only URL stays on the same authority.
cat > "$scratch/ssrf-curl-bin/curl" <<'CURL'
#!/bin/sh
hdr=''; out=''; url=''
while [ "$#" -gt 0 ]; do
 case $1 in
  -D) hdr=$2; shift 2;;
  -o) out=$2; shift 2;;
  https://*) url=$1; shift;;
  *) shift;;
 esac
done
printf '%s\n' "$url" >> "$HOME/rel-redir-urls.log"
case $url in
 https://releases.example.com/latest)
  printf 'HTTP/2 302\r\nLocation: https://cdn.example.com\r\n\r\n' > "$hdr"
  : > "$out"
  exit 0;;
 https://cdn.example.com)
  printf 'HTTP/2 302\r\nLocation: v1/latest\r\n\r\n' > "$hdr"
  : > "$out"
  exit 0;;
 https://cdn.example.com/v1/latest)
  printf 'HTTP/2 404\r\n\r\n' > "$hdr"
  exit 22;;
 *)
  echo "bad relative redirect target: $url" >&2
  exit 99;;
esac
CURL
chmod +x "$scratch/ssrf-curl-bin/curl"
: > "$HOME/rel-redir-urls.log"
if (PATH="$scratch/ssrf-curl-bin:$PATH"; install --base-url 'https://releases.example.com' --no-service); then
 echo 'expected 404 failure' >&2; exit 1
fi
grep -Fqx 'https://cdn.example.com/v1/latest' "$HOME/rel-redir-urls.log" || {
 echo "hostless relative redirect did not preserve authority: $(cat "$HOME/rel-redir-urls.log")" >&2; exit 1
}
# Verify remote HTTPS feed targeting https://127.0.0.1/ is refused.
cat > "$scratch/ssrf-curl-bin/curl" <<'CURL'
#!/bin/sh
hdr=''; out=''; url=''
while [ "$#" -gt 0 ]; do
 case $1 in
  -D) hdr=$2; shift 2;;
  -o) out=$2; shift 2;;
  https://*) url=$1; shift;;
  *) shift;;
 esac
done
[ -z "$hdr" ] || printf 'HTTP/2 200\r\n\r\n' > "$hdr"
case $url in
 *host-nightly.json)
  printf '{"tag":"v1","sha256sumsUrl":"https://127.0.0.1/SHA256SUMS","archives":{"darwin-arm64":{"fileName":"goat2-host-darwin-arm64.tar.gz","url":"https://127.0.0.1/goat2-host-darwin-arm64.tar.gz"}}}\n' > "$out"
  printf '200\n'
  exit 0;;
 *)
  echo "unexpected fetch of $url" >&2
  exit 1;;
esac
CURL
chmod +x "$scratch/ssrf-curl-bin/curl"
if (PATH="$scratch/ssrf-curl-bin:$PATH"; install --base-url 'https://releases.example.com/host-nightly.json' --no-service); then
 echo 'remote HTTPS feed targeting loopback accepted' >&2; exit 1
fi
grep -Fq 'unsafe' "$scratch/out" || grep -Fq 'refusing' "$scratch/out" || { echo "expected refusal for loopback feed target, got: $(cat "$scratch/out")" >&2; exit 1; }
# Verify wget fallback receives --https-only and --max-redirect=0 and refuses HTTPS->loopback redirect.
mkdir -p "$scratch/ssrf-wget-bin"
for tool in awk basename cat chmod cmp cp cut date diff dirname env find grep gzip head id ln ls mkdir mktemp mv perl readlink rm sed sh sha256sum sha512sum shasum sleep sort tar tr uname wc; do
 tool_path=$(command -v "$tool") || continue
 ln -sf "$tool_path" "$scratch/ssrf-wget-bin/$tool"
done
cat > "$scratch/ssrf-wget-bin/wget" <<'WGET'
#!/bin/sh
printf '%s\n' "$@" > "$HOME/wget-args.log"
printf '  HTTP/1.1 302 Found\r\n  Location: https://127.0.0.1:3773/secret\r\n' >&2
exit 8
WGET
chmod +x "$scratch/ssrf-wget-bin/wget"
if (PATH="$scratch/ssrf-wget-bin"; install --base-url 'https://releases.example.com/host-nightly.json' --no-service); then
 echo 'wget HTTPS redirect to loopback accepted' >&2; exit 1
fi
grep -Fqx -- '--https-only' "$HOME/wget-args.log" || { echo 'wget missing --https-only' >&2; exit 1; }
grep -Fqx -- '--max-redirect=0' "$HOME/wget-args.log" || { echo 'wget missing --max-redirect=0' >&2; exit 1; }
grep -Fq 'unsafe' "$scratch/out" || grep -Fq 'refusing' "$scratch/out" || { echo "expected refusal for wget loopback redirect, got: $(cat "$scratch/out")" >&2; exit 1; }
unset FAKE_OS FAKE_ARCH GOAT2_RELEASE_FEED_BASE_URL GOAT2_GITHUB_API_BASE
echo 'installer tests passed'

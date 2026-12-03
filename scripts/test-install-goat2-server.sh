#!/bin/sh
set -eu
root=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
scratch=${HOME}/.cache/goat2/scratch/rl2/install-test
# This test owns this fixed scratch folder.
rm -rf "$scratch"; mkdir -p "$scratch/fixture" "$scratch/home"
trap '[ "$?" -eq 0 ] || { cat "$scratch/out" >&2 2>/dev/null || :; cat "$scratch/home/service.log" >&2 2>/dev/null || :; }; kill "$(cat "$scratch/home/.local/share/goat2-host/keepalive.pid" 2>/dev/null)" 2>/dev/null || :; rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
export HOME=$scratch/home
unset GOAT2_SERVICE_MUTATE || :
cat > "$scratch/fixture/goat2-host" <<'STUB'
#!/bin/sh
case $1 in
 version) printf '%s\n' '{"version":"test"}';;
 status)
  printf '%s\n' "$*" >> "$HOME/host.log"
  if [ "${FAKE_BAD_STATUS:-0}" = 1 ]; then printf '%s\n' 'not JSON'; exit 1; fi
  if [ "${FAKE_RUNNING:-0}" = 1 ]; then printf '%s\n' '{"running":true,"owner":"app"}'; exit 0; fi
  if [ -f "$HOME/served" ]; then printf '%s\n' '{"running":true,"owner":"service"}'; exit 0; fi
  printf '%s\n' '{"running":false}'; exit 1;;
 serve) printf '%s\n' "$*" >> "$HOME/serve.log"; : > "$HOME/served";;
 service)
  printf '%s preview=%s\n' "$*" "${GOAT2_SERVICE_MUTATE:-unset}" >> "$HOME/service.log"
  if [ "$2" = status ] && [ "${FAKE_NO_USER_MANAGER:-0}" = 1 ]; then printf '%s\n' '{"installed":false,"running":false,"problems":["user-manager-unavailable","linger-unavailable"]}'; exit 0; fi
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
tar -czf "$scratch/host.tar.gz" -C "$scratch/fixture" goat2-host
if command -v sha256sum >/dev/null 2>&1; then (cd "$scratch" && sha256sum host.tar.gz > SHA256SUMS)
else (cd "$scratch" && shasum -a 256 host.tar.gz > SHA256SUMS); fi
install() { sh "$root/scripts/install-goat2-server.sh" "$@" >"$scratch/out" 2>&1; }
install --archive "$scratch/host.tar.gz" --version v1 --no-service
[ -x "$HOME/.local/bin/goat2-host" ] && [ ! -f "$HOME/service.log" ]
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
install --archive "$scratch/host.tar.gz" --version v1 --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/v1/goat2-host) ;; *) echo 'owned launcher did not return to v1' >&2; exit 1;; esac
# A GOAT 1 pen must never be called, even if it is the only pen on PATH.
mkdir "$scratch/bin"
cat > "$scratch/bin/pen" <<'PEN'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/v1-pen.log"
PEN
chmod +x "$scratch/bin/pen"
PATH="$scratch/bin:$PATH"; export PATH
install --archive "$scratch/host.tar.gz" --version v1 --no-service --join test-code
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
install --archive "$scratch/host.tar.gz" --version v1 --no-service --join test-code
grep -q 'Join skipped:' "$scratch/out"
! grep -q '^join ' "$HOME/pen.log"
# Identity usage is the actual Pen 2 probe; a verified binary gets the join.
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
printf '%s\n' "$*" >> "$HOME/pen.log"
if [ "$1" = identity ]; then echo 'usage: goat2-pen identity [--json]' >&2; exit 2; fi
[ "$1" = join ] && [ "$2" = test-code ]
PEN
install --archive "$scratch/host.tar.gz" --version v1 --no-service --join test-code
grep -q '^join test-code$' "$HOME/pen.log"
[ ! -e "$HOME/v1-pen.log" ]
# Exercise both supported service managers independently of the host running the test.
cat > "$scratch/bin/uname" <<'UNAME'
#!/bin/sh
if [ "$1" = -s ] && [ -n "${FAKE_OS:-}" ]; then printf '%s\n' "$FAKE_OS"; else /usr/bin/uname "$@"; fi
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
# the Pen 2 node (a restart racing goat2-pen leave would found a new mesh). setsid and flock are faked so macOS runs it.
printf '%s\n' '#!/bin/sh' 'exec "$@"' > "$scratch/bin/setsid"
printf '%s\n' '#!/bin/sh' '[ "${FAKE_FLOCK_HELD:-0}" != 1 ]' > "$scratch/bin/flock"
cat > "$scratch/bin/goat2-pen" <<'PEN'
#!/bin/sh
printf '%s pen_home=%s\n' "$*" "${GOAT2_PEN_HOME:-unset}" >> "$HOME/pen.log"
PEN
chmod +x "$scratch/bin/setsid" "$scratch/bin/flock" "$scratch/bin/goat2-pen"
rm -f "$HOME/service.log" "$HOME/started" "$HOME/pen.log"
FAKE_NO_USER_MANAGER=1; export FAKE_NO_USER_MANAGER
install --archive "$scratch/host.tar.gz" --version v1
keep_pid=$(cat "$HOME/.local/share/goat2-host/keepalive.pid")
kill "$keep_pid"
grep -q 'No systemd user manager here' "$scratch/out"
grep -q "^serve --data-dir $HOME/.goat2\$" "$HOME/serve.log"
if grep -q '^service install' "$HOME/service.log"; then echo 'service registered without a user manager' >&2; exit 1; fi
[ ! -e "$HOME/pen.log" ]
rm "$HOME/served"
mkdir -p "$HOME/.goat2/pen"; : > "$HOME/.goat2/pen/mesh.json"
install --archive "$scratch/host.tar.gz" --version v1
kill "$(cat "$HOME/.local/share/goat2-host/keepalive.pid")"
[ "$(wc -l < "$HOME/serve.log" | tr -d ' ')" = 2 ]
[ ! -e "$HOME/pen.log" ]
# A keepalive already running for another data folder is refused; one for this folder is reused.
FAKE_FLOCK_HELD=1; export FAKE_FLOCK_HELD
if install --archive "$scratch/host.tar.gz" --version v1 --data-dir "$scratch/other-data"; then echo 'keepalive for another data folder accepted' >&2; exit 1; fi
grep -q 'a keepalive for another data folder already runs' "$scratch/out"
install --archive "$scratch/host.tar.gz" --version v1
grep -q 'No systemd user manager here' "$scratch/out"
unset FAKE_NO_USER_MANAGER FAKE_FLOCK_HELD
rm -f "$HOME/served" "$HOME/.local/share/goat2-host/keepalive.pid"
FAKE_OS=Darwin; export FAKE_OS
rm -f "$HOME/service.log" "$HOME/started"
install --archive "$scratch/host.tar.gz" --version v1
grep -q '^service install --data-dir ' "$HOME/service.log"
grep -q 'Service status confirms a running service-owned host' "$scratch/out"
FAKE_UNSUPPORTED=1; export FAKE_UNSUPPORTED
if install --archive "$scratch/host.tar.gz" --version v1; then echo 'Darwin unsupported service accepted' >&2; exit 1; fi
grep -q 'service install failed (exit 2)' "$scratch/out"
unset FAKE_UNSUPPORTED FAKE_OS
rm "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
printf '%064d  host.tar.gz\n' 0 > "$scratch/SHA256SUMS"
if install --archive "$scratch/host.tar.gz" --version bad; then echo 'bad checksum accepted' >&2; exit 1; fi
grep -q 'checksum mismatch' "$scratch/out"; [ ! -e "$HOME/.local/share/goat2-host/versions/bad" ]
rm "$scratch/SHA256SUMS"
if install --archive "$scratch/host.tar.gz" --version missing; then echo 'missing sums accepted' >&2; exit 1; fi
grep -q 'SHA256SUMS or --sha256 is required' "$scratch/out"; [ ! -e "$HOME/.local/share/goat2-host/versions/missing" ]
unset GOAT2_RELEASE_BASE_URL || :
if install; then echo 'missing base URL accepted' >&2; exit 1; fi
grep -q 'provide --archive' "$scratch/out"
echo 'installer tests passed'

#!/bin/sh
# Headless GOAT 2 installer. Adapted from v1 scripts/install-goat-server.sh:1-20,64-179
# and scripts/install.sh:197-368 @ 916b5ccc1b2; checksum and immutable version handling differ.
set -eu
fail() { printf 'goat2 install: %s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*" >&2; }
archive= binary= sha= join=; base=${GOAT2_RELEASE_BASE_URL:-}; version=latest
prefix=$HOME/.local/share/goat2-host; data=$HOME/.goat2; service=1; unverified=0; preview=0
while [ "$#" -gt 0 ]; do
 case $1 in
  --archive|--binary|--sha256|--base-url|--version|--data-dir|--prefix|--join)
   [ "$#" -ge 2 ] || fail "$1 needs a value"
   case $1 in
    --archive) archive=$2;; --binary) binary=$2;; --sha256) sha=$2;; --base-url) base=$2;;
    --version) version=$2;; --data-dir) data=$2;; --prefix) prefix=$2;; --join) join=$2;;
   esac; shift 2;;
  --no-service) service=0; shift;; --enable-service-preview) preview=1; shift;; --allow-unverified) unverified=1; shift;; --yes) shift;;
  --help|-h) say 'Options: --archive FILE | --binary FILE | --base-url URL; --sha256 HEX; --allow-unverified (binary only); --version V; --data-dir DIR; --prefix DIR; --no-service; --enable-service-preview; --join CODE; --yes'; exit 0;;
  *) fail "unknown option $1";;
 esac
done
[ -z "$archive" ] || [ -z "$binary" ] || fail 'choose either --archive or --binary'
[ -n "$archive$binary$base" ] || fail 'provide --archive, --binary, --base-url, or GOAT2_RELEASE_BASE_URL'
case $(uname -s) in Linux) os=linux;; Darwin) os=darwin;; *) fail 'unsupported OS';; esac
case $(uname -m) in x86_64|amd64) arch=x64;; arm64|aarch64) arch=arm64;; *) fail 'unsupported architecture';; esac
if command -v sha256sum >/dev/null 2>&1; then checksum() { sha256sum < "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then checksum() { shasum -a 256 < "$1" | cut -d ' ' -f 1; }
else fail 'sha256sum or shasum is required'; fi
fetch() { if command -v curl >/dev/null 2>&1; then curl -fsSL "$1" -o "$2"; elif command -v wget >/dev/null 2>&1; then wget -q "$1" -O "$2"; else fail 'curl or wget is required'; fi; }
# Private staging is on the same filesystem as the final versions for atomic rename.
mkdir -p "$prefix/versions"
work=$(mktemp -d "$prefix/versions/.install.XXXXXXXX") || fail 'cannot create staging directory'
trap '[ -z "${link:-}" ] || rm -f "$link"; rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
if [ -z "$archive$binary" ]; then
 base=${base%/}
 if [ "$version" = latest ]; then fetch "$base/latest" "$work/latest" || fail 'could not resolve latest version'; version=$(cat "$work/latest"); fi
 case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
 asset=goat2-host-$os-$arch.tar.gz
 fetch "$base/$version/$asset" "$work/$asset" || fail 'archive download failed'
 fetch "$base/$version/SHA256SUMS" "$work/SHA256SUMS" || fail 'checksum download failed'
 archive=$work/$asset
fi
case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
file=${archive:-$binary}; [ -f "$file" ] || fail "file not found: $file"
sums=$(dirname "$file")/SHA256SUMS
if [ -z "$sha" ] && [ -f "$sums" ]; then
 sha=$(awk -v name="$(basename "$file")" '{ n=$2; sub(/^\*/, "", n); if (n==name) { count++; hash=$1 } } END { if (count==1) print hash }' "$sums")
 [ -n "$sha" ] || fail "missing or duplicate checksum for $(basename "$file")"
fi
if [ -z "$sha" ]; then
 [ -n "$binary" ] && [ "$unverified" = 1 ] || fail 'SHA256SUMS or --sha256 is required'
 say 'WARNING: installing an unverified binary.'
else
 [ "$(printf '%s' "$sha" | wc -c | tr -d ' ')" -eq 64 ] || fail 'invalid SHA256'
 case $sha in *[!0-9a-fA-F]*) fail 'invalid SHA256';; esac
 [ "$(checksum "$file")" = "$(printf '%s' "$sha" | tr 'A-F' 'a-f')" ] || fail "checksum mismatch for $(basename "$file")"
fi
mkdir "$work/files"
if [ -n "$archive" ]; then
 # Only regular files/directories and relative paths without parent traversal are accepted.
 tar -tzf "$archive" > "$work/list" || fail 'invalid archive'
 while IFS= read -r entry; do case /$entry/ in */../*) fail 'unsafe archive path';; esac; case $entry in /*) fail 'unsafe archive path';; esac; done < "$work/list"
 tar -tvzf "$archive" > "$work/types" || fail 'invalid archive'
 if grep -q '^[^d-]' "$work/types"; then fail 'archive contains links or special files'; fi
 tar -xzf "$archive" -C "$work/files" || fail 'archive extraction failed'
 found=$(find "$work/files" -type f -name goat2-host); [ "$(printf '%s\n' "$found" | wc -l | tr -d ' ')" -eq 1 ] && [ -n "$found" ] || fail 'archive must contain one goat2-host'
 cp "$found" "$work/host"
else cp "$binary" "$work/host"; fi
chmod 755 "$work/host"; "$work/host" version >/dev/null 2>&1 || fail 'host binary does not run'
mkdir "$work/version"; cp "$work/host" "$work/version/goat2-host"; chmod 755 "$work/version/goat2-host"
if [ -n "$archive" ]; then
 other=$(find "$work/files" -type f -name goat2); if [ -n "$other" ]; then [ "$(printf '%s\n' "$other" | wc -l | tr -d ' ')" -eq 1 ] || fail 'multiple goat2 binaries'; cp "$other" "$work/version/goat2"; chmod 755 "$work/version/goat2"; fi
fi
[ -f "$work/version/goat2" ] || ln -s goat2-host "$work/version/goat2"
target=$prefix/versions/$version
if [ -e "$target" ]; then
 [ -f "$target/goat2-host" ] && cmp -s "$work/version/goat2-host" "$target/goat2-host" && cmp -s "$work/version/goat2" "$target/goat2" || fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"
else mv "$work/version" "$target" || fail 'cannot install version'; fi
# Resolve relative prefixes before linking from a different directory.
target=$(CDPATH= cd "$target" && pwd -P)
bin=$HOME/.local/bin; mkdir -p "$bin"
versions=$(CDPATH= cd "$prefix/versions" && pwd -P)
# Follow each link, resolving its parent physically. Broken and cyclic links fail closed.
owned_launcher() (
 candidate=$1; hops=0
 while [ -L "$candidate" ]; do
  [ "$hops" -lt 40 ] || exit 1
  parent=$(CDPATH= cd "$(dirname "$candidate")" 2>/dev/null && pwd -P) || exit 1
  link_target=$(readlink "$candidate") || exit 1
  case $link_target in /*) candidate=$link_target;; *) candidate=$parent/$link_target;; esac
  hops=$((hops + 1))
 done
 [ -f "$candidate" ] || exit 1
 parent=$(CDPATH= cd "$(dirname "$candidate")" 2>/dev/null && pwd -P) || exit 1
 case $parent/$(basename "$candidate") in "$versions"/*) exit 0;; *) exit 1;; esac
)
# Validate both slots before changing either, then check again immediately before switching.
check_launcher() {
 path=$1
 if [ -e "$path" ] || [ -L "$path" ]; then
  [ -L "$path" ] && owned_launcher "$path" || fail "another launcher is already at $path; it was left unchanged"
 fi
}
for name in goat2-host goat2; do check_launcher "$bin/$name"; done
for name in goat2-host goat2; do
 link=$(mktemp "$bin/.goat2-link.XXXXXXXX") || fail "cannot stage launcher"
 rm -f "$link"
 ln -s "$target/$name" "$link" || fail "cannot stage launcher"
 check_launcher "$bin/$name"
 mv -f "$link" "$bin/$name" || { rm -f "$link"; fail "cannot switch launcher"; }
done
host=$bin/goat2-host
say "Installed $version at $target."
case :$PATH: in *:"$bin":*) ;; *) say "Add $bin to PATH.";; esac
# Parse JSON rather than inferring service state from a text match.
json_state() {
 if command -v python3 >/dev/null 2>&1; then
  python3 -c 'import json,sys
try:
 d=json.load(sys.stdin); running=d.get("running"); assert type(running) is bool
 if sys.argv[1] == "service" and running: assert d.get("server", {}).get("owner") == "service"
 print("running" if running else "stopped")
except Exception: sys.exit(1)' "$1"
 elif command -v jq >/dev/null 2>&1; then
  jq -er --arg kind "$1" 'if (.running | type) != "boolean" then error("invalid status") elif .running and $kind == "service" and .server.owner != "service" then error("invalid owner") elif .running then "running" else "stopped" end'
 else return 1; fi
}
service_call() {
 if [ "$preview" = 1 ]; then GOAT2_SERVICE_MUTATE=1 "$host" service "$@"
 else "$host" service "$@"; fi
}
service_install() {
 code=0
 service_call install "$@" >"$work/service-out" 2>&1 || code=$?
 cat "$work/service-out" >&2
 if [ "$code" -eq 0 ]; then return 0; fi
 if [ "$os" != darwin ] && [ "$code" -eq 2 ] && grep -Eq 'not supported on this OS yet|not enabled in this build yet' "$work/service-out"; then
  say 'Service is unavailable in this build or on this OS; the binary is installed.'
  return 2
 fi
 fail "service install failed (exit $code); binary is installed"
}
# Linux without a reachable systemd user manager (containers such as Cursor Cloud VMs, PID 1 tini): the service cannot
# be registered, so a small keepalive loop takes its place: every 30 s it starts the host when goat2-host status says
# none runs. It never starts the Pen 2 node: a 'goat2-pen up' racing a 'goat2-pen leave' would found a new mesh.
user_manager_unavailable() {
 out=$(service_call status --data-dir "$data" 2>/dev/null) || :
 case $out in *'"user-manager-unavailable"'*) return 0;; esac
 return 1
}
squote() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
start_keepalive() {
 for tool in setsid flock; do command -v "$tool" >/dev/null 2>&1 || fail "no systemd user manager and no $tool for the keepalive; start the host manually: $host serve --data-dir '$data'"; done
 keep=$prefix/keepalive.sh
 # One keepalive per prefix: a running one for another data folder is refused (it would keep its own folder).
 if [ -f "$keep" ] && ! flock -n "$prefix/keepalive.lock" true 2>/dev/null && ! grep -Fqx "data=$(squote "$data")" "$keep"; then
  fail "a keepalive for another data folder already runs from $keep; stop it first: kill \$(cat '$prefix/keepalive.pid')"
 fi
 tmp=$(mktemp "$prefix/.keepalive.XXXXXXXX") || fail 'cannot stage keepalive'
 {
  printf '%s\n' '#!/bin/sh' '# Written by install-goat2-server.sh: keeps goat2-host running where no systemd user manager exists.' 'set -u'
  printf 'prefix=%s\ndata=%s\nhost=%s\n' "$(squote "$prefix")" "$(squote "$data")" "$(squote "$host")"
  cat <<'KEEP'
exec 9>"$prefix/keepalive.lock"
flock -n 9 || exit 0
echo $$ > "$prefix/keepalive.pid"
while :; do
 if ! "$host" status --data-dir "$data" >/dev/null 2>&1; then
  echo "$(date -u +%FT%TZ) goat2-host not running; starting it" >> "$prefix/keepalive.log"
  setsid "$host" serve --data-dir "$data" >> "$prefix/host.log" 2>&1 < /dev/null 9>&- &
 fi
 sleep 30
done
KEEP
 } > "$tmp" || { rm -f "$tmp"; fail 'cannot write keepalive'; }
 chmod 755 "$tmp" && mv -f "$tmp" "$keep" || { rm -f "$tmp"; fail 'cannot install keepalive'; }
 setsid "$keep" < /dev/null > /dev/null 2>&1 &
 # An already running keepalive looks again within its 30 s interval.
 deadline=$(($(date +%s) + 45))
 until "$host" status --data-dir "$data" >/dev/null 2>&1; do
  [ "$(date +%s)" -lt "$deadline" ] || fail "keepalive started but no host answered within 45 seconds; see $prefix/host.log"
  sleep 1
 done
 say "No systemd user manager here; $keep keeps the host running (stop it: kill \$(cat '$prefix/keepalive.pid'))."
}
if [ "$service" = 1 ] && [ "$os" = linux ] && user_manager_unavailable; then
 start_keepalive
elif [ "$service" = 1 ]; then
 # Registration alone cannot interrupt a running app or service.
 code=0; service_install --no-start --data-dir "$data" || code=$?
 if [ "$code" -eq 0 ] && { [ "$os" = linux ] || [ "$os" = darwin ]; }; then
  host_code=0; host_status=$("$host" status --data-dir "$data" 2>"$work/status-error") || host_code=$?
  host_state=$(printf '%s\n' "$host_status" | json_state host) || fail 'cannot determine host status (valid JSON and python3 or jq required); service was registered but not started'
  case $host_code:$host_state in 0:running|1:stopped) ;; *) fail 'host status returned an inconsistent result; service was registered but not started';; esac
  if [ "$host_state" = running ]; then
   say 'Service was registered but not started because a host is already running for this data directory.'
   say "To switch later, run: goat2-host stop --data-dir '$data' then goat2-host service restart --data-dir '$data'"
  else
   code=0; service_install --data-dir "$data" || code=$?
   if [ "$code" -eq 0 ]; then
    deadline=$(($(date +%s) + 20)); confirmed=0
    while :; do
     status_code=0; status=$(service_call status --data-dir "$data" 2>/dev/null) || status_code=$?
     if [ "$status_code" -eq 0 ]; then
      state=$(printf '%s\n' "$status" | json_state service) || state=unknown
      if [ "$state" = running ]; then confirmed=1; break; fi
     fi
     [ "$(date +%s)" -lt "$deadline" ] || break
     sleep 1
    done
    [ "$confirmed" = 1 ] || fail 'service did not report a running service-owned host within 20 seconds; check goat2-host service status'
    say 'Service status confirms a running service-owned host.'
   fi
  fi
 elif [ "$code" -eq 0 ]; then
  say 'Service registered without starting; start the host manually.'
 fi
else say 'Service installation skipped.'; fi
say "Manual start: $host serve --data-dir '$data'"
if [ -n "$join" ]; then
 # A positional argument to identity prints its Pen 2 usage and exits before opening state.
 pen=$(command -v goat2-pen 2>/dev/null || :)
 verified=0
 if [ -n "$pen" ]; then
  probe_code=0; probe=$("$pen" identity --json goat2-installer-probe 2>&1) || probe_code=$?
  if [ "$probe_code" -eq 2 ] && [ "$probe" = 'usage: goat2-pen identity [--json]' ]; then verified=1; fi
 fi
 if [ "$verified" = 1 ]; then "$pen" join "$join" || fail 'Pen join failed; host is installed'
 else say 'Join skipped: verified Pen 2 (goat2-pen) is absent or could not be identified. This machine is not joined.'
  say 'After installing Pen 2, run: goat2-pen join <code>'
 fi
fi

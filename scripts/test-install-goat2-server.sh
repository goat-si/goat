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
# Stubs for every piece a Linux server archive must hold beside goat2-host (the installer refuses one without them).
add_server_pieces() {
 for bin_name in goat2 goat2-acp-mcp-bridge goat2-screen-cell; do
  printf '#!/bin/sh\necho %s\n' "$bin_name" > "$1/$bin_name"; chmod +x "$1/$bin_name"
 done
 printf 'MIT\n' > "$1/LICENSE"; printf 'Notice\n' > "$1/NOTICE"; printf '{}\n' > "$1/runtime-manifest.json"
 printf '%s\n' '-----BEGIN PUBLIC KEY-----' 'MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=' '-----END PUBLIC KEY-----' > "$1/release-public-key.pem"
 mkdir -p "$1/node/bin" "$1/herdr-core"
 printf '#!/bin/sh\necho v26.12.1\n' > "$1/node/bin/node"; chmod +x "$1/node/bin/node"; printf 'node\n' > "$1/node/LICENSE"
 for helper in engine-helper forge-helper browser-helper; do
  mkdir -p "$1/$helper/dist" "$1/$helper/node_modules/dep"
  printf '{}\n' > "$1/$helper/package.json"; printf '// %s\n' "$helper" > "$1/$helper/dist/main.js"
  printf '{}\n' > "$1/$helper/node_modules/dep/package.json"
 done
 printf '#!/bin/sh\n' > "$1/hc"; chmod +x "$1/hc"
 printf 'Apache-2.0\n' > "$1/herdr-core/LICENSE"; printf 'notices\n' > "$1/herdr-core/THIRD-PARTY-NOTICES"
 printf 'elf\n' > "$1/libonnxruntime.so"
}
add_server_pieces "$scratch/fixture"
tar -czf "$scratch/host.tar.gz" -C "$scratch/fixture" .
sum_of() { if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1" | cut -d ' ' -f 1; else shasum -a 256 < "$1" | cut -d ' ' -f 1; fi; }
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
clean_path=
old_ifs=$IFS; IFS=:
for dir in $PATH; do
 [ -n "$dir" ] && [ ! -e "$dir/goat2-pen" ] && clean_path=${clean_path:+$clean_path:}$dir
done
IFS=$old_ifs
PATH="$scratch/bin:${clean_path:-/usr/bin:/bin}"; export PATH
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
install --base-url "file://$scratch/gh/releases/latest/download" --no-service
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
install --channel nightly --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$nightly_tag"/goat2-host) ;; *) echo 'host-nightly.json feed did not install expected tag' >&2; exit 1;; esac

# 3. Test explicit --version tag via GitHub Releases API fixture.
cat > "$scratch/api/repos/goat-si/goat2-releases/releases/tags/$nightly_tag" <<EOF
{
  "tag_name": "$nightly_tag",
  "assets": [
    {"name": "goat2-host-darwin-arm64.tar.gz", "browser_download_url": "file://$scratch/nightly-assets/goat2-host-darwin-arm64.tar.gz"},
    {"name": "SHA256SUMS", "browser_download_url": "file://$scratch/nightly-assets/SHA256SUMS"}
  ]
}
EOF
GOAT2_GITHUB_API_BASE="file://$scratch/api"; export GOAT2_GITHUB_API_BASE
install --version "$nightly_tag" --no-service
case $(readlink "$HOME/.local/bin/goat2-host") in */versions/"$nightly_tag"/goat2-host) ;; *) echo 'explicit --version API lookup did not install expected tag' >&2; exit 1;; esac

# 4. Refuse missing platform in feed.
FAKE_OS=Linux; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
if install --channel nightly --no-service; then echo 'missing platform accepted' >&2; exit 1; fi
grep -q 'platform linux-x64 is not published' "$scratch/out"

# 5. Refuse tampered SHA256SUMS in feed download.
FAKE_OS=Darwin; FAKE_ARCH=arm64; export FAKE_OS FAKE_ARCH
printf '%064d  goat2-host-darwin-arm64.tar.gz\n' 0 > "$scratch/nightly-assets/SHA256SUMS"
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
# 8. Linux: a complete server archive puts every piece beside goat2-host; one that lacks a piece is refused.
FAKE_OS=Linux; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
rm -f "$HOME/.local/bin/goat2-host" "$HOME/.local/bin/goat2"
install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-full --no-service
for piece in engine-helper/dist/main.js forge-helper/dist/main.js browser-helper/dist/main.js engine-helper/node_modules/dep/package.json node/bin/node hc herdr-core/LICENSE goat2-screen-cell; do
 [ -f "$HOME/.local/share/goat2-host/versions/linux-full/$piece" ] || { echo "linux install lacks $piece" >&2; exit 1; }
done
[ -x "$HOME/.local/share/goat2-host/versions/linux-full/hc" ] && [ -x "$HOME/.local/share/goat2-host/versions/linux-full/node/bin/node" ]
# Reinstalling the same version with a piece removed there is not the same install.
rm "$HOME/.local/share/goat2-host/versions/linux-full/forge-helper/dist/main.js"
if install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-full --no-service; then
 echo 'same version without forge-helper accepted' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"
# A changed dependency file inside a helper is not the same install either (terra P2).
install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-dep --no-service
printf '{"changed":true}\n' > "$HOME/.local/share/goat2-host/versions/linux-dep/engine-helper/node_modules/dep/package.json"
if install --archive "$scratch/host.tar.gz" --sha256 "$(sum_of "$scratch/host.tar.gz")" --version linux-dep --no-service; then
 echo 'same version with a changed helper dependency accepted' >&2; exit 1
fi
grep -q 'already exists with different contents' "$scratch/out"
for missing in forge-helper/dist/main.js node/bin/node hc libonnxruntime.so goat2-screen-cell engine-helper/node_modules release-public-key.pem; do
 rm -rf "$scratch/partial"; cp -R "$scratch/fixture" "$scratch/partial"; rm -rf "${scratch:?}/partial/$missing"
 tar -czf "$scratch/partial.tar.gz" -C "$scratch/partial" .
 if install --archive "$scratch/partial.tar.gz" --sha256 "$(sum_of "$scratch/partial.tar.gz")" --version partial --no-service; then
  echo "server archive without $missing accepted" >&2; exit 1
 fi
 grep -q "archive lacks $missing" "$scratch/out" || { echo "no refusal naming $missing" >&2; exit 1; }
 [ ! -e "$HOME/.local/share/goat2-host/versions/partial" ]
done
# 9. Intel (x86_64) Macs fail fast before any download.
FAKE_OS=Darwin; FAKE_ARCH=x86_64; export FAKE_OS FAKE_ARCH
if install --version v1 --no-service; then echo 'darwin-x64 accepted' >&2; exit 1; fi
grep -q 'Intel (x86_64) Macs are not supported' "$scratch/out"
unset FAKE_OS FAKE_ARCH GOAT2_RELEASE_FEED_BASE_URL GOAT2_GITHUB_API_BASE
echo 'installer tests passed'

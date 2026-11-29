#!/bin/sh
# Sets up this machine's GOAT 2 server: the goat2-host binary (no desktop app, Electron or Node),
# a background service for this user (launchd on macOS, a systemd user unit on Linux), and prints
# its status. One server per machine and data dir (PRD /lifecycle).
#
#   curl -fsSL https://raw.githubusercontent.com/goat-si/goat/goat2/scripts/install-goat2-server.sh | sh
#   sh install-goat2-server.sh --archive ./goat2-host-linux-x64.tar.gz
#
# Options:
#   --archive FILE    install goat2-host from this archive (goat2-host-<platform>-<arch>.tar.gz);
#                     a SHA256SUMS file beside it is checked
#   --from-source     build goat2-host from the goat2 branch with cargo even if a release URL is set
#   --ref REF         git branch, tag or commit to build (default goat2)
#   --data-dir DIR    the server's data dir (default ~/.goat2)
#   --port PORT       fixed port (default: a free one, named in <data dir>/host.json)
#   --no-service      skip the background service; run goat2-host serve yourself
#
# Where goat2-host comes from, first that applies: --archive; GOAT2_RELEASE_BASE_URL
# (<url>/goat2-host-<platform>-<arch>.tar.gz and <url>/SHA256SUMS, as v1 install.sh); otherwise a
# cargo build of https://github.com/goat-si/goat (rustup is installed for this user if cargo is
# missing; a C compiler is needed). Running the script again updates the binary and the service.
#
# Environment: GOAT2_INSTALL_BIN_DIR (default ~/.local/bin), GOAT2_RELEASE_BASE_URL, GOAT2_REPO_URL.
#
# Lifted from GOAT v1 scripts/install-goat-server.sh and scripts/install.sh @ 916b5ccc1b2
# (option loop, platform and arch names, archive + SHA256SUMS check, service step).
set -eu

bin_dir="${GOAT2_INSTALL_BIN_DIR:-$HOME/.local/bin}"
repo_url="${GOAT2_REPO_URL:-https://github.com/goat-si/goat.git}"
release_url="${GOAT2_RELEASE_BASE_URL:-}"
archive=
from_source=false
ref=goat2
data_dir=
port=
service=true

fail() {
  printf '\ngoat2 server install: %s\n' "$1" >&2
  exit 1
}
say() { printf '%s\n' "$1" >&2; }

while [ "$#" -gt 0 ]; do
  case "$1" in
    --archive)
      [ "$#" -ge 2 ] || fail "--archive needs a file"
      archive="$2"
      shift 2
      ;;
    --archive=*) archive="${1#--archive=}"; shift ;;
    --from-source) from_source=true; shift ;;
    --ref)
      [ "$#" -ge 2 ] || fail "--ref needs a value"
      ref="$2"
      shift 2
      ;;
    --data-dir)
      [ "$#" -ge 2 ] || fail "--data-dir needs a directory"
      data_dir="$2"
      shift 2
      ;;
    --port)
      [ "$#" -ge 2 ] || fail "--port needs a number"
      port="$2"
      shift 2
      ;;
    --no-service) service=false; shift ;;
    -h | --help)
      sed -n '2,25p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//' >&2 || true
      exit 0
      ;;
    *) fail "unknown option $1 (see --help)" ;;
  esac
done

case "$(uname -s)" in
  Darwin) platform="darwin" ;;
  Linux) platform="linux" ;;
  *) fail "this script installs on Linux or macOS; on Windows use install-goat2-server.ps1" ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch="arm64" ;;
  x86_64 | amd64) arch="x64" ;;
  *) fail "unsupported architecture $(uname -m)" ;;
esac
asset="goat2-host-${platform}-${arch}.tar.gz"

if command -v sha256sum >/dev/null 2>&1; then
  checksum() { sha256sum < "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
  checksum() { shasum -a 256 < "$1" | cut -d' ' -f1; }
else
  fail "sha256sum or shasum is required"
fi
fetch() {
  if command -v curl >/dev/null 2>&1; then curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then wget -q "$1" -O "$2"
  else fail "curl or wget is required"; fi
}

work="$(mktemp -d "${TMPDIR:-/tmp}/goat2-install.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# Checks $1 against the SHA256SUMS file $2 (by the archive's name).
verify() {
  name="$(basename "$1")"
  expected="$(grep " \*\{0,1\}${name}\$" "$2" | cut -d' ' -f1)"
  [ -n "$expected" ] || fail "$name is not listed in $2"
  [ "$(checksum "$1")" = "$expected" ] || fail "checksum mismatch for $name"
}

unpack() {
  case "$(basename "$1")" in
    goat2-host-*.tar.gz) ;;
    *) fail "$(basename "$1") is not a goat2-host archive (goat2-host-<platform>-<arch>.tar.gz)" ;;
  esac
  [ "$(basename "$1")" = "$asset" ] || fail "$(basename "$1") is not built for ${platform}-${arch}"
  mkdir -p "$work/unpacked"
  tar -xzf "$1" -C "$work/unpacked"
  found="$(find "$work/unpacked" -type f -name goat2-host | head -n 1)"
  [ -n "$found" ] || fail "no goat2-host in $(basename "$1")"
  built="$found"
}

built=
if [ -n "$archive" ]; then
  [ -f "$archive" ] || fail "$archive does not exist"
  sums="$(dirname "$archive")/SHA256SUMS"
  if [ -f "$sums" ]; then verify "$archive" "$sums"; fi
  unpack "$archive"
  say "Using goat2-host from $(basename "$archive")."
elif [ -n "$release_url" ] && ! "$from_source"; then
  say "Downloading ${asset}..."
  fetch "${release_url%/}/${asset}" "$work/${asset}" || fail "could not download ${release_url%/}/${asset}"
  fetch "${release_url%/}/SHA256SUMS" "$work/SHA256SUMS" || fail "could not download ${release_url%/}/SHA256SUMS"
  verify "$work/${asset}" "$work/SHA256SUMS"
  unpack "$work/${asset}"
else
  command -v git >/dev/null 2>&1 || fail "git is required to build goat2-host from source"
  if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then PATH="$HOME/.cargo/bin:$PATH"; fi
  if ! command -v cargo >/dev/null 2>&1; then
    say "Installing Rust for this user (rustup, minimal profile)..."
    fetch https://sh.rustup.rs "$work/rustup-init.sh" || fail "could not download rustup"
    sh "$work/rustup-init.sh" -y --profile minimal --no-modify-path >&2 || fail "rustup failed"
    PATH="$HOME/.cargo/bin:$PATH"
  fi
  command -v cc >/dev/null 2>&1 || fail "a C compiler (cc) is needed to build goat2-host; install build-essential, Xcode Command Line Tools or similar"
  say "Building goat2-host from ${repo_url} ${ref} (a few minutes)..."
  git init -q "$work/src"
  git -C "$work/src" fetch -q --depth 1 "$repo_url" "$ref" || fail "could not fetch ${ref} from ${repo_url}"
  git -C "$work/src" checkout -q FETCH_HEAD
  commit="$(git -C "$work/src" rev-parse HEAD)"
  (cd "$work/src" && GOAT2_BUILD_COMMIT="$commit" cargo build --release --locked -p goat2-host >&2) ||
    fail "cargo build failed"
  built="$work/src/target/release/goat2-host"
fi

"$built" version >/dev/null 2>&1 || fail "the goat2-host binary does not run on this machine"

# Replace the binary in one rename, so a running service keeps its old file until it restarts.
mkdir -p "$bin_dir"
cp "$built" "$bin_dir/.goat2-host.new"
chmod 755 "$bin_dir/.goat2-host.new"
mv -f "$bin_dir/.goat2-host.new" "$bin_dir/goat2-host"
ln -sfn goat2-host "$bin_dir/goat2"
goat2="$bin_dir/goat2-host"
say "Installed $("$goat2" version) at $goat2 (also: goat2)."
case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) say "Add $bin_dir to your PATH to run goat2 from a shell." ;;
esac

set --
if [ -n "$data_dir" ]; then set -- "$@" --data-dir "$data_dir"; fi
if [ -n "$port" ]; then set -- "$@" --port "$port"; fi

if "$service"; then
  if "$goat2" service status "$@" 2>/dev/null | grep -q '"installed": true'; then
    say "Restarting the GOAT 2 service with the new binary (work running on this server stops)..."
  else
    say "Starting GOAT 2 as a background service..."
  fi
  # Installing again moves the service to this binary and restarts it.
  "$goat2" service install "$@" ||
    fail "the service did not start; $goat2 service status shows why, or run $goat2 serve in a terminal"
else
  say "Skipping the service. Start the server with: $goat2 serve $*"
fi

host_name="$(hostname 2>/dev/null || echo this machine)"
printf '\nGOAT 2 server on %s:\n' "$host_name"
"$goat2" status "$@" || true

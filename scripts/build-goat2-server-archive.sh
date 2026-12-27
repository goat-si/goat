#!/usr/bin/env bash
# Builds the GOAT 2 server core archive for this Linux machine, the same archive the release ships
# (goat2-host-linux-<arch>.tar.gz: goat2-host, goat2, goat2-acp-mcp-bridge, goat2-screen-cell, the sandbox launcher
# goat2-sandbox-exec, the Pen 2 nodes goat2-pen and goat2-pen-rust, the engine helper, the pinned Node it runs on and
# herdr-core hc), writes SHA256SUMS beside it and verifies it. Needs go (pen/go.mod) for goat2-pen. goat2-pen-rust is built with this machine's glibc (the release builds
# it against glibc 2.28 with cargo zigbuild), so the archive runs here and on newer systems.
# For fleet and dev installs: the cc fleet's 0.0.0+03ad00b6949b install was a hand-made tarball of goat2 and goat2-host
# only, so those hosts had no sidecars, helpers or hc. Install the result with:
#   scripts/install-goat2-server.sh --archive <out-dir>/goat2-host-linux-<arch>.tar.gz --version <version>
#
#   usage: scripts/build-goat2-server-archive.sh <out-dir> --public-key-file <pem> [--version <nightly version>]
#          [--channel nightly|stable]
# The release public key (repository variable GOAT2_RELEASE_PUBLIC_KEY, the desktop bundle's key) ships beside goat2-host
# for the host's updater; GOAT2_RELEASE_PUBLIC_KEY_FILE may name it instead of --public-key-file.
# The host reports 0.0.0+<sha12> unless GOAT2_BUILD_VERSION is set (as the release sets it to the tag).
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: build-goat2-server-archive.sh <out-dir> [--version V] [--channel nightly|stable]}"
shift
VERSION="0.0.0-nightly.$(date -u +%Y%m%d).0"
CHANNEL=nightly
PUBLIC_KEY_FILE="${GOAT2_RELEASE_PUBLIC_KEY_FILE:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) VERSION="${2:?--version needs a value}"; shift 2 ;;
    --channel) CHANNEL="${2:?--channel needs a value}"; shift 2 ;;
    --public-key-file) PUBLIC_KEY_FILE="${2:?--public-key-file needs a value}"; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[[ -f "$PUBLIC_KEY_FILE" ]] || { echo "build-goat2-server-archive: --public-key-file <pem> (or GOAT2_RELEASE_PUBLIC_KEY_FILE) is required" >&2; exit 2; }
PUBLIC_KEY_FILE="$(cd "$(dirname "$PUBLIC_KEY_FILE")" && pwd)/$(basename "$PUBLIC_KEY_FILE")"
[[ "$(uname -s)" == Linux ]] || { echo "build-goat2-server-archive: Linux only (macOS builds come from the release)" >&2; exit 1; }
case "$(uname -m)" in
  x86_64|amd64) ARCH=x64; GOARCH=amd64 ;;
  aarch64|arm64) ARCH=arm64; GOARCH=arm64 ;;
  *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac
cd "$REPO"
SHA="$(git rev-parse HEAD)"
OUT="$(mkdir -p "$OUT" && cd "$OUT" && pwd)"
# Fixed folders (AGENTS.md "Where builds may live"): the runtime is overwritten per run, downloads are reused.
RUNTIME="${HOME}/.cache/goat2/scratch/server-archive/runtime-linux-$ARCH"
DOWNLOADS="${HOME}/.cache/goat2/server-runtime-downloads"

[[ -n "${CI:-}" || ! -x scripts/disk-preflight.sh ]] || scripts/disk-preflight.sh

echo "==> goat2-host, goat2, goat2-acp-mcp-bridge, aside-acp, goat2-screen-cell, goat2-sandbox-exec (release, ${SHA:0:12})"
GOAT2_BUILD_COMMIT="$SHA" cargo build --release --locked -p goat2-host --features goat2-host/semantic-onnx-dynamic -p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox
[[ -f target/release/goat2-sandbox-exec ]] || { echo "build-goat2-server-archive: goat2-sandbox-exec was not built: no archive" >&2; exit 1; }
[[ -f target/release/aside-acp ]] || { echo "build-goat2-server-archive: aside-acp was not built: no archive" >&2; exit 1; }

echo "==> goat2-pen (Pen 2 node, release channel, $VERSION)"
bash scripts/release/build-pen.sh --goos linux --goarch "$GOARCH" --version "$VERSION" --out target/release/goat2-pen

echo "==> goat2-pen-rust (Rust Pen 2 node, the default; goat2-pen is its fallback, $VERSION)"
bash scripts/release/build-pen-rust.sh --target host --version "$VERSION" --out target/release/goat2-pen-rust

echo "==> helpers (hoisted, link-free)"
pnpm install --frozen-lockfile
bash scripts/stage-speech-engine.sh build/speech-engine-deploy target/release/goat2-host

echo "==> third-party notices"
node scripts/release/third-party-notices.ts

echo "==> pinned Node and herdr-core"
node scripts/release/fetch-server-runtime.ts --platform linux --arch "$ARCH" --out "$RUNTIME" --cache-dir "$DOWNLOADS"

# No pinned cua-driver on Linux until a glibc 2.28 build exists (CUA_DRIVER_BUNDLE_PLATFORMS in
# scripts/release/server-archive-layout.ts).
echo "==> server core archive"
node scripts/release/package-platform-release.ts --host-only \
  --platform linux --arch "$ARCH" --channel "$CHANNEL" --version "$VERSION" --sha "$SHA" \
  --bin-dir target/release --output-dir "$OUT" --server-runtime-dir "$RUNTIME" --public-key-file "$PUBLIC_KEY_FILE"
ARCHIVE="goat2-host-linux-$ARCH.tar.gz"
(cd "$OUT" && sha256sum "$ARCHIVE" > SHA256SUMS)

echo "==> verify"
node scripts/release/verify-release-artifacts.ts platform --host-only \
  --platform linux --arch "$ARCH" --dir "$OUT" --version "$VERSION" --channel "$CHANNEL" --sha "$SHA" \
  --expect-public-key-file "$PUBLIC_KEY_FILE" --report "$OUT/verify-linux-$ARCH.json"
echo "server archive: $OUT/$ARCHIVE ($(du -h "$OUT/$ARCHIVE" | cut -f1)); install it with"
echo "  scripts/install-goat2-server.sh --archive $OUT/$ARCHIVE --version <version>"

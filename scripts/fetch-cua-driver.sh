#!/usr/bin/env bash
# Download the goat-cu driver GOAT 2 pins (crates/goat2-host-cua/src/cua/pin.rs) and prove it is the
# release: the archive must match the release's SHA256SUMS, the sha256 pinned here, and its SLSA
# build attestation (built by goat-cu's goat-ci from the pinned commit).
#
# The source repository goat-si/goat-cu-src is private. Its releases are published byte for byte to the
# public goat-si/goat-cu, with the release's Sigstore provenance bundle beside the archives,
# so this script needs no GitHub credentials at all: curl downloads over HTTPS, and gh checks the
# bundle offline against the public-good Sigstore trust root (no token reaches it). The trust root of
# the download is the sha256 committed here; the bundle proves which commit and workflow built it.
#
#   scripts/fetch-cua-driver.sh [--platform <platform>] [dest-dir]
#
# Prints the path of the verified cua-driver executable; the Dev app and the live test take it
# as GOAT2_CUA_DRIVER. Default dest: ~/.cache/goat2/cua-driver/<version>/<platform>. An existing
# copy is reused only after its archive hash and attestation check again. Uses gh from PATH for the
# attestation check; without one (the lidge runner) scripts/release/ensure-gh.sh fetches the pinned,
# sha256-checked gh release.
set -euo pipefail

# shellcheck source=scripts/release/ensure-gh.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/release/ensure-gh.sh"

# Public binary release repo: every download comes from here.
RELEASES_REPO="goat-si/goat-cu"
# Private source repository: only the identity the provenance must name (never contacted).
SOURCE_REPO="goat-si/goat-cu-src"
TAG="cua-driver-rs-v0.79.2-goat.4"
VERSION="0.79.2-goat.4"
COMMIT="a86bf441ef917d0e02d256d9598a4ab62d6cf930"
# The provenance must name the release tag as the source ref, so a build of the pinned commit from any other
# ref (a branch, a workflow_dispatch run, another tag) is refused even though its digest matches.
SOURCE_REF="refs/tags/$TAG"

PLATFORM_OVERRIDE="${GOAT2_DRIVER_PLATFORM:-}"
DEST_ARG=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform) PLATFORM_OVERRIDE="${2:-}"; shift 2 ;;
    -h|--help)
      echo "Usage: scripts/fetch-cua-driver.sh [--platform darwin-universal|linux-arm64|linux-x86_64|windows-x86_64|windows-arm64] [dest-dir]"
      exit 0
      ;;
    -*) echo "fetch-cua-driver: unknown argument $1" >&2; exit 2 ;;
    *)
      if [[ -z "$DEST_ARG" ]]; then
        DEST_ARG="$1"
        shift
      else
        echo "fetch-cua-driver: unexpected extra argument $1" >&2
        exit 2
      fi
      ;;
  esac
done

detect_platform() {
  case "$(uname -s)/$(uname -m)" in
    Darwin/*) echo "darwin-universal" ;;
    Linux/aarch64|Linux/arm64) echo "linux-arm64" ;;
    Linux/x86_64) echo "linux-x86_64" ;;
    MINGW*/x86_64|MSYS*/x86_64) echo "windows-x86_64" ;;
    MINGW*/aarch64|MSYS*/aarch64|MINGW*/arm64|MSYS*/arm64) echo "windows-arm64" ;;
    *) echo "fetch-cua-driver: goat-cu ships no driver for $(uname -s)/$(uname -m)" >&2; exit 1 ;;
  esac
}

PLATFORM="${PLATFORM_OVERRIDE:-$(detect_platform)}"
case "$PLATFORM" in
  darwin-universal)
    EXT=tar.gz
    SHA256=d106cf3cc7eaed52fb3a1b4b331e2db35a205afb4d3b907a55399f7c0e3f0530
    ;;
  linux-arm64)
    EXT=tar.gz
    SHA256=427add7df8bf633ec8539744d701ac0f66cf97728c31e89557a77a55cadd6a97
    ;;
  linux-x86_64)
    EXT=tar.gz
    SHA256=22b49a2d2ce48a117509e49b6ae3b21a5664b2802940156cca1531c80c2ea20b
    ;;
  windows-x86_64)
    EXT=zip
    SHA256=b712c3316aef882bf4afb9fc17ece1b0fcb5ea50f75a4ebec5662402274ecccd
    ;;
  windows-arm64)
    EXT=zip
    SHA256=ecab4f58bc866935f2e0f8dacd345f32cd263bd0c68860043a46b4b768721ca8
    ;;
  *)
    echo "fetch-cua-driver: unsupported platform '$PLATFORM'" >&2
    exit 2
    ;;
esac

ARCHIVE="cua-driver-rs-${VERSION}-${PLATFORM}-binary.${EXT}"
BUNDLE="cua-driver-rs-${VERSION}.intoto.jsonl"
BASE_URL="https://github.com/$RELEASES_REPO/releases/download/$TAG"
EXE=cua-driver
[[ "$EXT" == zip ]] && EXE=cua-driver.exe
DEST="${DEST_ARG:-$HOME/.cache/goat2/cua-driver/$VERSION/$PLATFORM}"

sha256_of() {
  if command -v shasum >/dev/null; then
    shasum -a 256 "$1"
  else
    sha256sum "$1"
  fi | cut -d' ' -f1
}

# fetch <asset>: one release asset from the public mirror, HTTPS only (redirects too), no credentials.
fetch() {
  rm -f "$1.part"
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 --connect-timeout 30 -o "$1.part" "$BASE_URL/$1" \
    || { rm -f "$1.part"; echo "fetch-cua-driver: cannot download $BASE_URL/$1" >&2; exit 1; }
  mv -f "$1.part" "$1"
}

mkdir -p "$DEST"
ensure_gh --attestation
cd "$DEST"
if [[ ! -f "$ARCHIVE" || "$(sha256_of "$ARCHIVE")" != "$SHA256" ]]; then
  rm -f "$ARCHIVE" SHA256SUMS
  fetch "$ARCHIVE"
  fetch SHA256SUMS
  # The release's own list must name the hash this script pins.
  grep -qx "$SHA256  $ARCHIVE" SHA256SUMS || {
    echo "fetch-cua-driver: SHA256SUMS of $TAG does not list $SHA256 for $ARCHIVE" >&2; exit 1; }
fi
actual="$(sha256_of "$ARCHIVE")"
[[ "$actual" == "$SHA256" ]] || {
  echo "fetch-cua-driver: $ARCHIVE is $actual, pinned $SHA256" >&2; exit 1; }
# Built by goat-cu's own workflow from the pinned commit at the release tag (SLSA provenance, Sigstore).
# Checked from the mirrored bundle, so gh asks no GitHub API (the attestation API answers 404 for a private
# repo); the tokens are dropped to prove the check needs none.
fetch "$BUNDLE"
env -u GH_TOKEN -u GITHUB_TOKEN -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
  "$GH" attestation verify "$ARCHIVE" --bundle "$BUNDLE" -R "$SOURCE_REPO" --source-digest "$COMMIT" \
  --source-ref "$SOURCE_REF" --signer-workflow "$SOURCE_REPO/.github/workflows/goat-ci.yml" >/dev/null
if [[ "$EXT" == zip ]]; then
  # No unzip on Windows runners' Git Bash: goat2_extract_zip (ensure-gh.sh) falls back to Windows' tar.exe.
  goat2_extract_zip "$ARCHIVE" "$PWD"
else
  tar xzf "$ARCHIVE"
fi
if [[ -z "$PLATFORM_OVERRIDE" || "$PLATFORM_OVERRIDE" == "$(detect_platform)" ]]; then
  got="$("./$EXE" --version | awk '{print $2}')"
  [[ "$got" == "$VERSION" ]] || { echo "fetch-cua-driver: $EXE reports $got, pinned $VERSION" >&2; exit 1; }
fi
echo "$DEST/$EXE"

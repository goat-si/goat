#!/usr/bin/env bash
# Download the goat-cu driver GOAT 2 pins (crates/goat2-host-cua/src/cua/pin.rs) and prove it is the
# release: the archive must match the release's SHA256SUMS, the sha256 pinned here, and its SLSA
# build attestation (built by goat-cu's goat-ci from the pinned commit).
#
#   scripts/fetch-cua-driver.sh [--platform <platform>] [dest-dir]
#
# Prints the path of the verified cua-driver executable; the Dev app and the live test take it
# as GOAT2_CUA_DRIVER. Default dest: ~/.cache/goat2/cua-driver/<version>/<platform>. An existing
# copy is reused only after its archive hash and attestation check again. Uses gh from PATH; without
# one (the lidge runner) scripts/release/ensure-gh.sh fetches the pinned, sha256-checked gh release.
set -euo pipefail

# shellcheck source=scripts/release/ensure-gh.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/release/ensure-gh.sh"

REPO="goat-si/goat-cu"
TAG="cua-driver-rs-v0.73.1-goat.3"
VERSION="0.73.1-goat.3"
COMMIT="6030bf0bd39cdd86be3c4721315ca570beaa037f"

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
    SHA256=14ab852001ec603acc86371238ee072ac9792a1fc2684242922d088f3f9744bb
    ;;
  linux-arm64)
    EXT=tar.gz
    SHA256=692ef576eaf504b37e5a45b5af513ceb61f3e0c47c9456395786aa1665381cc3
    ;;
  linux-x86_64)
    EXT=tar.gz
    SHA256=1b4f309d9336b0996e93ce32bebd844bce00270fa27d94039921c549bbd51c00
    ;;
  windows-x86_64)
    EXT=zip
    SHA256=f6139f3a9cb05b66c14c29b7ffed753ae20091c80859e97c94464e3ee22a7aa3
    ;;
  windows-arm64)
    EXT=zip
    SHA256=5e3b5e373824825d21d1aada7099ade578c0ad3c1ab82dddfb0f189b0d0dc49f
    ;;
  *)
    echo "fetch-cua-driver: unsupported platform '$PLATFORM'" >&2
    exit 2
    ;;
esac

ARCHIVE="cua-driver-rs-${VERSION}-${PLATFORM}-binary.${EXT}"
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

mkdir -p "$DEST"
ensure_gh
cd "$DEST"
if [[ ! -f "$ARCHIVE" || "$(sha256_of "$ARCHIVE")" != "$SHA256" ]]; then
  rm -f "$ARCHIVE" SHA256SUMS
  "$GH" release download "$TAG" -R "$REPO" -p "$ARCHIVE" -p SHA256SUMS >&2
  # The release's own list must name the hash this script pins.
  grep -qx "$SHA256  $ARCHIVE" SHA256SUMS || {
    echo "fetch-cua-driver: SHA256SUMS of $TAG does not list $SHA256 for $ARCHIVE" >&2; exit 1; }
fi
actual="$(sha256_of "$ARCHIVE")"
[[ "$actual" == "$SHA256" ]] || {
  echo "fetch-cua-driver: $ARCHIVE is $actual, pinned $SHA256" >&2; exit 1; }
# Built by goat-cu's own workflow from the pinned commit (SLSA provenance, Sigstore).
"$GH" attestation verify "$ARCHIVE" -R "$REPO" --source-digest "$COMMIT" \
  --signer-workflow "$REPO/.github/workflows/goat-ci.yml" >/dev/null
if [[ "$EXT" == zip ]]; then
  unzip -oq "$ARCHIVE"
else
  tar xzf "$ARCHIVE"
fi
if [[ -z "$PLATFORM_OVERRIDE" || "$PLATFORM_OVERRIDE" == "$(detect_platform)" ]]; then
  got="$("./$EXE" --version | awk '{print $2}')"
  [[ "$got" == "$VERSION" ]] || { echo "fetch-cua-driver: $EXE reports $got, pinned $VERSION" >&2; exit 1; }
fi
echo "$DEST/$EXE"

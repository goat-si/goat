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
TAG="cua-driver-rs-v0.73.1-goat.9"
VERSION="0.73.1-goat.9"
COMMIT="f03270e10f3668acc1d148281f6a202a6e21289b"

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
    SHA256=095ebbf80b2f171330c2a1627d4d6365002e122d1c974d8e491d6b5344c3ebbe
    ;;
  linux-arm64)
    EXT=tar.gz
    SHA256=01e82eff3d447458ad58aa62a5bab285b6c2485bc2133235259130de94fc3ee1
    ;;
  linux-x86_64)
    EXT=tar.gz
    SHA256=9a72669740beca4ad40dcd66c201e920ad7d1f2fbbbf0c90b021168c879e23cb
    ;;
  windows-x86_64)
    EXT=zip
    SHA256=e1a218476012b9a41176f62ae33a9003db74544f0acad7ee2b0de54db0e681dd
    ;;
  windows-arm64)
    EXT=zip
    SHA256=4afece634cf9c1619bc845360fe9845577faa035b7c47d12fb8b4c0afb9823b1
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

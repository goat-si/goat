#!/usr/bin/env bash
# Rebuilds apps/web/src/terminal/ghostty/vendor/ghostty-vt.wasm from the revision pinned in
# native/libghostty-vt/VERSION with the patches in native/libghostty-vt/patches/.
#
#   apps/web/scripts/build-libghostty-wasm.sh           build and replace the vendored file
#   apps/web/scripts/build-libghostty-wasm.sh --check   build and compare it with the vendored file
#   apps/web/scripts/build-libghostty-wasm.sh --test    run the patched library's own tests instead
#
# GHOSTTY_ZIG and GHOSTTY_CACHE_DIR override the compiler and the work folder. The same compiler and revision
# always give the same bytes.

set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
NATIVE_DIR="${REPO_DIR}/native/libghostty-vt"
VENDORED="${REPO_DIR}/apps/web/src/terminal/ghostty/vendor/ghostty-vt.wasm"
REVISION="$(tr -d '[:space:]' < "${NATIVE_DIR}/VERSION")"
ZIG_VERSION="0.15.2"
CACHE_DIR="${GHOSTTY_CACHE_DIR:-${HOME}/.cache/goat2/ghostty-wasm}"
SOURCE_DIR="${CACHE_DIR}/source"
MODE="${1:-build}"

die() {
  printf '[libghostty-vt-wasm] error: %s\n' "$*" >&2
  exit 1
}

case "${MODE}" in
  build | --check | --test) ;;
  *) die "unknown argument: ${MODE}" ;;
esac

ensure_zig() {
  ZIG="${GHOSTTY_ZIG:-}"
  if [[ -z "${ZIG}" ]]; then
    ZIG="${CACHE_DIR}/zig-${ZIG_VERSION}/zig"
    if [[ ! -x "${ZIG}" ]]; then
      local os arch
      os="$(uname -s | tr '[:upper:]' '[:lower:]')"
      [[ "${os}" == darwin ]] && os=macos
      arch="$(uname -m)"
      [[ "${arch}" == arm64 ]] && arch=aarch64
      mkdir -p "$(dirname "${ZIG}")"
      curl -fsSL "https://ziglang.org/download/${ZIG_VERSION}/zig-${arch}-${os}-${ZIG_VERSION}.tar.xz" \
        | tar -xJ --strip-components=1 -C "$(dirname "${ZIG}")"
    fi
  fi
  [[ "$("${ZIG}" version)" == "${ZIG_VERSION}" ]] || die "Zig ${ZIG_VERSION} is required: ${ZIG}"
}

# A clean checkout of the pin every time, so an edited patch never builds on an older one.
prepare_source() {
  if [[ ! -d "${SOURCE_DIR}/.git" ]]; then
    git init -q "${SOURCE_DIR}"
  fi
  if ! git -C "${SOURCE_DIR}" cat-file -e "${REVISION}^{commit}" 2>/dev/null; then
    git -C "${SOURCE_DIR}" fetch -q --depth=1 https://github.com/ghostty-org/ghostty.git "${REVISION}"
  fi
  git -C "${SOURCE_DIR}" checkout -q --force --detach "${REVISION}"
  git -C "${SOURCE_DIR}" clean -qfd
  local patch
  for patch in "${NATIVE_DIR}"/patches/*.patch; do
    git -C "${SOURCE_DIR}" apply --index "${patch}" || die "patch does not apply: ${patch##*/}"
  done
}

ensure_zig
prepare_source
export ZIG_GLOBAL_CACHE_DIR="${CACHE_DIR}/zig-cache"
cd "${SOURCE_DIR}"

if [[ "${MODE}" == --test ]]; then
  "${ZIG}" build test-lib-vt -j"${GHOSTTY_JOBS:-2}"
  exit 0
fi

"${ZIG}" build -Demit-lib-vt -Dtarget=wasm32-freestanding -Doptimize=ReleaseSmall \
  -Dversion-string="0.1.0-dev+${REVISION}" -Dlib-version-string="0.1.0-dev+${REVISION}" \
  -j"${GHOSTTY_JOBS:-2}" -p "${CACHE_DIR}/out"
BUILT="${CACHE_DIR}/out/bin/ghostty-vt.wasm"

if [[ "${MODE}" == --check ]]; then
  cmp "${BUILT}" "${VENDORED}" || die "the vendored file was not built from this revision and these patches"
  printf '[libghostty-vt-wasm] the vendored file is current\n'
else
  cp "${BUILT}" "${VENDORED}"
  chmod 644 "${VENDORED}"
  printf '[libghostty-vt-wasm] wrote %s\n' "${VENDORED#"${REPO_DIR}/"}"
fi

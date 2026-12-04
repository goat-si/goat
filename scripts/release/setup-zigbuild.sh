#!/usr/bin/env bash
# Installs pinned, SHA-256 checksum-verified Zig 0.17.1 and cargo-zigbuild v0.24.1 into a per-job
# scratch directory (${RUNNER_TEMP:-/tmp}/goat2-zigbuild-tools) for Linux glibc 2.28 floor builds.
# Never installs shared toolchains globally on the runner.
set -euo pipefail

ZIG_VERSION="0.17.1"
CARGO_ZIGBUILD_VERSION="0.24.1"
TOOLS_DIR="${RUNNER_TEMP:-/tmp}/goat2-zigbuild-tools"
DOWNLOADS_DIR="$TOOLS_DIR/downloads"
BIN_DIR="$TOOLS_DIR/bin"
ZIG_DIR="$TOOLS_DIR/zig"

os_name="$(uname -s)"
if [ "$os_name" != "Linux" ]; then
  echo "setup-zigbuild: expected Linux host, got '$os_name'" >&2
  exit 1
fi

arch="$(uname -m)"
case "$arch" in
  x86_64|amd64)
    ZIG_URL="https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz"
    ZIG_SHA256="3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a"
    CARGO_ZIGBUILD_URL="https://github.com/rust-cross/cargo-zigbuild/releases/download/v0.24.1/cargo-zigbuild-x86_64-unknown-linux-musl.tar.xz"
    CARGO_ZIGBUILD_SHA256="f09b180a517af0e4dd4bffc921bb88e5ab705452a9dd948c61e489b3020c68c2"
    ;;
  aarch64|arm64)
    ZIG_URL="https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz"
    ZIG_SHA256="a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795"
    CARGO_ZIGBUILD_URL="https://github.com/rust-cross/cargo-zigbuild/releases/download/v0.24.1/cargo-zigbuild-aarch64-unknown-linux-gnu.tar.xz"
    CARGO_ZIGBUILD_SHA256="70bb4c9cc71a6d16211b9079996e3cd588671053312adeff4d043499ed887601"
    ;;
  *)
    echo "setup-zigbuild: unsupported Linux architecture '$arch'" >&2
    exit 1
    ;;
esac

sha256_file() {
  local target="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$target" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$target" | awk '{print $1}'
  else
    echo "setup-zigbuild: neither sha256sum nor shasum is available" >&2
    return 1
  fi
}

download_verified() {
  local url="$1"
  local expected_sha="$2"
  local dest="$3"
  local actual_sha=""

  mkdir -p "$(dirname "$dest")"
  if [ -f "$dest" ]; then
    actual_sha="$(sha256_file "$dest")"
    if [ "$actual_sha" = "$expected_sha" ]; then
      return 0
    fi
    rm -f "$dest"
  fi

  curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 --retry-delay 2 "$url" -o "$dest"
  actual_sha="$(sha256_file "$dest")"
  if [ "$actual_sha" != "$expected_sha" ]; then
    echo "setup-zigbuild: SHA-256 mismatch for $url (expected $expected_sha, got $actual_sha)" >&2
    rm -f "$dest"
    exit 1
  fi
}

zig_archive="$DOWNLOADS_DIR/$(basename "$ZIG_URL")"
czb_archive="$DOWNLOADS_DIR/$(basename "$CARGO_ZIGBUILD_URL")"

download_verified "$ZIG_URL" "$ZIG_SHA256" "$zig_archive"
download_verified "$CARGO_ZIGBUILD_URL" "$CARGO_ZIGBUILD_SHA256" "$czb_archive"

zig_extract="$TOOLS_DIR/.zig-extract"
czb_extract="$TOOLS_DIR/.cargo-zigbuild-extract"
rm -rf "$ZIG_DIR" "$BIN_DIR" "$zig_extract" "$czb_extract"
mkdir -p "$BIN_DIR" "$zig_extract" "$czb_extract"

tar -xJf "$zig_archive" -C "$zig_extract"
if [ -x "$zig_extract/zig" ]; then
  mv "$zig_extract" "$ZIG_DIR"
else
  zig_bin="$(find "$zig_extract" -maxdepth 2 -type f -name zig -print -quit)"
  if [ -z "$zig_bin" ]; then
    echo "setup-zigbuild: extracted Zig archive does not contain a zig binary" >&2
    rm -rf "$zig_extract"
    exit 1
  fi
  mv "$(dirname "$zig_bin")" "$ZIG_DIR"
  rm -rf "$zig_extract"
fi
chmod 0755 "$ZIG_DIR/zig"

tar -xJf "$czb_archive" -C "$czb_extract"
czb_bin="$(find "$czb_extract" -maxdepth 3 -type f -name cargo-zigbuild -print -quit)"
if [ -z "$czb_bin" ]; then
  echo "setup-zigbuild: extracted cargo-zigbuild archive does not contain cargo-zigbuild" >&2
  rm -rf "$czb_extract"
  exit 1
fi
mv "$czb_bin" "$BIN_DIR/cargo-zigbuild"
chmod 0755 "$BIN_DIR/cargo-zigbuild"
rm -rf "$czb_extract"

export PATH="$BIN_DIR:$ZIG_DIR:$PATH"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n%s\n' "$BIN_DIR" "$ZIG_DIR" >> "$GITHUB_PATH"
fi

zig_reported="$(zig version)"
if [ "$zig_reported" != "$ZIG_VERSION" ]; then
  echo "setup-zigbuild: expected zig version $ZIG_VERSION, got '$zig_reported'" >&2
  exit 1
fi
czb_reported="$(cargo-zigbuild --version)"
case "$czb_reported" in
  *"$CARGO_ZIGBUILD_VERSION"*) ;;
  *)
    echo "setup-zigbuild: expected cargo-zigbuild $CARGO_ZIGBUILD_VERSION, got '$czb_reported'" >&2
    exit 1
    ;;
esac

echo "setup-zigbuild: ready (zig $zig_reported, $czb_reported) in $TOOLS_DIR"

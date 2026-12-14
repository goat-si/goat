#!/usr/bin/env bash
# Check the standalone FFI graph, as built by mobile_cargo. A workspace-wide
# build unifies the standalone transport's QUIC feature with the FFI edge.
set -euo pipefail
cd "$(dirname "$0")/../../../../.."

for target in aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin; do
  tree="$(cargo tree --locked -p goat2-client-ffi --target "$target" -e normal,build --prefix none)"
  if grep -Eq '^(ring|aws-lc-sys|aws-lc-fips-sys|quinn|quinn-proto) ' <<<"$tree"; then
    echo "$target: unexpected assembly backend or QUIC in Apple FFI dependencies" >&2
    grep -E '^(ring|aws-lc-sys|aws-lc-fips-sys|quinn|quinn-proto) ' <<<"$tree" >&2
    exit 1
  fi
  for dep in goat2-mobile-transport native-tls security-framework chacha20poly1305 ed25519-dalek; do
    grep -q "^$dep " <<<"$tree" || { echo "$target: missing $dep in Apple FFI dependencies" >&2; exit 1; }
  done
  echo "$target: Apple FFI dependency check passed"
done

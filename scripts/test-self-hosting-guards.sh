#!/usr/bin/env bash
# Regression tests for self-hosting guards in scripts/lane-merge.sh and scripts/build-dev-app.sh.
# Prints variable names only (never values) and never touches /Applications or ~/.goat2.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

echo "==> testing scripts/lane-merge.sh self-hosting env scrub"
SURVIVING="$(
  GOAT2_MERGE_SELF_HOST_ENV_CHECK=1 \
  GOAT2_MERGE_FULL=1 \
  GOAT2_MERGE_DRY=1 \
  GOAT2_MIN_FREE_GB=40 \
  GOAT_V1_LIFT_SOURCE=/tmp/goat1-checkout \
  GOAT2_DATA_DIR=/tmp/canary-goat2 \
  GOAT2_HOST_PORT=3874 \
  GOAT2_HOST_OWNER=app \
  GOAT2_APP_OWNER_ID=canary-owner \
  GOAT2_ENGINE_HELPER_ENTRY=/app/engine.js \
  GOAT2_FORGE_HELPER_ENTRY=/app/forge.js \
  GOAT_ACP_MCP_ENDPOINT=http://127.0.0.1:9/mcp \
  GOAT_CUA_ENABLED=on \
  T3CODE_WORKTREE=/tmp/t3 \
  T3_ACP_MCP_ENDPOINT=http://127.0.0.1:8/mcp \
  ELECTRON_RUN_AS_NODE=1 \
  bash "$ROOT/scripts/lane-merge.sh"
)"
for keep in GOAT2_MERGE_FULL GOAT2_MERGE_DRY GOAT2_MERGE_SELF_HOST_ENV_CHECK GOAT2_MIN_FREE_GB GOAT_V1_LIFT_SOURCE; do
  grep -qx "$keep" <<<"$SURVIVING" || { echo "FAIL: lane-merge.sh dropped $keep (got: $SURVIVING)" >&2; exit 1; }
done
for gone in \
  GOAT2_DATA_DIR GOAT2_HOST_PORT GOAT2_HOST_OWNER GOAT2_APP_OWNER_ID \
  GOAT2_ENGINE_HELPER_ENTRY GOAT2_FORGE_HELPER_ENTRY \
  GOAT_ACP_MCP_ENDPOINT GOAT_CUA_ENABLED T3CODE_WORKTREE T3_ACP_MCP_ENDPOINT ELECTRON_RUN_AS_NODE; do
  if grep -qx "$gone" <<<"$SURVIVING"; then
    echo "FAIL: lane-merge.sh leaked $gone into gate env" >&2
    exit 1
  fi
done
echo "ok: lane-merge.sh env scrub"

if [[ "$(uname -s)" == "Darwin" ]]; then
  echo "==> testing scripts/build-dev-app.sh --with-tests env scrub"
  BUILD_SURVIVING="$(
    GOAT2_SELF_INSTALL_CHECK_ONLY=env \
    GOAT2_DATA_DIR=/tmp/canary-goat2 \
    GOAT2_HOST_PORT=3874 \
    GOAT2_HOST_OWNER=app \
    GOAT2_APP_OWNER_ID=canary-owner \
    GOAT2_FORGE_HELPER_ENTRY=/app/forge.js \
    GOAT_ACP_MCP_ENDPOINT=http://127.0.0.1:9/mcp \
    ELECTRON_RUN_AS_NODE=1 \
    bash "$ROOT/scripts/build-dev-app.sh"
  )"
  if [[ -n "$BUILD_SURVIVING" ]]; then
    echo "FAIL: build-dev-app.sh test env leaked: $BUILD_SURVIVING" >&2
    exit 1
  fi
  echo "ok: build-dev-app.sh --with-tests env scrub"

  echo "==> testing scripts/build-dev-app.sh self-replace refusal guard"
  # Same channel (Nightly inside Nightly): MUST refuse.
  if out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID=si.goat.goat2.nightly \
      bash "$ROOT/scripts/build-dev-app.sh" --channel nightly 2>&1)"; then
    echo "FAIL: nightly inside nightly was not refused: $out" >&2
    exit 1
  fi
  grep -q 'REFUSED:' <<<"$out" || { echo "FAIL: missing REFUSED message: $out" >&2; exit 1; }

  # Same channel (Dev inside Dev): MUST refuse.
  if out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID=si.goat.goat2.dev \
      bash "$ROOT/scripts/build-dev-app.sh" --channel dev 2>&1)"; then
    echo "FAIL: dev inside dev was not refused: $out" >&2
    exit 1
  fi
  grep -q 'REFUSED:' <<<"$out" || { echo "FAIL: missing REFUSED message: $out" >&2; exit 1; }

  # Same app path match: MUST refuse.
  if out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_APP="/Applications/GOAT 2 (Nightly).app" \
      bash "$ROOT/scripts/build-dev-app.sh" --channel nightly 2>&1)"; then
    echo "FAIL: matching app path was not refused: $out" >&2
    exit 1
  fi
  grep -q 'REFUSED:' <<<"$out" || { echo "FAIL: missing REFUSED message: $out" >&2; exit 1; }

  # Cross-channel (Dev while running inside Nightly): MUST allow.
  out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID=si.goat.goat2.nightly \
    bash "$ROOT/scripts/build-dev-app.sh" --channel dev 2>&1)"
  grep -q 'self-install check ok: channel=dev install=1' <<<"$out" \
    || { echo "FAIL: cross-channel dev inside nightly refused: $out" >&2; exit 1; }

  # Explicit --allow-self-replace override: MUST allow.
  out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID=si.goat.goat2.nightly \
    bash "$ROOT/scripts/build-dev-app.sh" --channel nightly --allow-self-replace 2>&1)"
  grep -q 'self-install check ok: channel=nightly install=1' <<<"$out" \
    || { echo "FAIL: --allow-self-replace did not override: $out" >&2; exit 1; }

  # --no-install does not touch /Applications: MUST allow.
  out="$(GOAT2_SELF_INSTALL_CHECK_ONLY=1 GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID=si.goat.goat2.nightly \
    bash "$ROOT/scripts/build-dev-app.sh" --channel nightly --no-install 2>&1)"
  grep -q 'self-install check ok: channel=nightly install=0' <<<"$out" \
    || { echo "FAIL: --no-install was refused: $out" >&2; exit 1; }

  echo "ok: build-dev-app.sh self-replace refusal guard"
fi

echo "self-hosting script guards passed"

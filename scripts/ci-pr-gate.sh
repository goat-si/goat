#!/usr/bin/env bash
set -euo pipefail

case "${PR_MODE:-}" in fast|draft-skip|fail-open) ;; *) echo 'Invalid changes mode' >&2; exit 1 ;; esac
for name in HYGIENE CHANGES; do
  result="R_$name"
  if [ "${!result:-}" != success ]; then echo "$name must succeed" >&2; exit 1; fi
done
for name in FAST_TS FAST_RUST PR_RUST_TEST PR_RUST_CLIPPY PR_WEB PR_RENDER PR_MOBILE PR_PEN PR_LOGIN PR_MESH PR_WINDOWS; do
  active="A_$name"; result="R_$name"
  case "${!active:-}" in true|false) ;; *) echo "$name has invalid activation" >&2; exit 1 ;; esac
  case "${!result:-}" in
    success) ;;
    skipped) if [ "${!active}" = true ]; then echo "$name was activated but skipped" >&2; exit 1; fi ;;
    *) echo "$name did not succeed: ${!result:-missing}" >&2; exit 1 ;;
  esac
done
echo 'PR Fast Gate passed'

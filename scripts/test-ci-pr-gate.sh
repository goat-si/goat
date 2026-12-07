#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHECK="$ROOT/scripts/ci-pr-gate.sh"
export PR_MODE=fast R_HYGIENE=success R_CHANGES=success
export A_FAST_TS=false A_FAST_RUST=false A_PR_RUST_TEST=false A_PR_RUST_CLIPPY=false A_PR_WEB=false A_PR_MOBILE=false A_PR_PEN=false
export R_FAST_TS=skipped R_FAST_RUST=skipped R_PR_RUST_TEST=skipped R_PR_RUST_CLIPPY=skipped R_PR_WEB=skipped R_PR_MOBILE=skipped R_PR_PEN=skipped
export A_PR_LOGIN=false A_PR_MESH=false R_PR_LOGIN=skipped R_PR_MESH=skipped
export A_PR_RENDER=false R_PR_RENDER=skipped A_PR_WINDOWS=false R_PR_WINDOWS=skipped
check() { local label=$1 expected=$2; shift 2; if ( "$@" bash "$CHECK" >/dev/null 2>&1 ); then actual=0; else actual=1; fi; if [ "$actual" != "$expected" ]; then echo "FAIL: $label"; exit 1; fi; echo "ok: $label"; }
check docs-only 0 env
check draft 0 env PR_MODE=draft-skip
check ts-only 0 env A_FAST_TS=true R_FAST_TS=success
check rust 0 env A_FAST_RUST=true R_FAST_RUST=success
check pen-changed 0 env A_PR_PEN=true R_PR_PEN=success
check login-changed 0 env A_PR_LOGIN=true R_PR_LOGIN=success
check login-skipped 1 env A_PR_LOGIN=true
check mesh-label 0 env A_PR_MESH=true R_PR_MESH=success
check mesh-skipped 1 env A_PR_MESH=true
check label-opt-in 0 env A_PR_WEB=true R_PR_WEB=success
check windows-pass 0 env A_PR_WINDOWS=true R_PR_WINDOWS=success
check windows-skipped 1 env A_PR_WINDOWS=true
check windows-failed 1 env A_PR_WINDOWS=true R_PR_WINDOWS=failure
check render-label 0 env A_PR_RENDER=true R_PR_RENDER=success
check render-skipped 1 env A_PR_RENDER=true
check render-draft 0 env PR_MODE=draft-skip A_PR_RENDER=true R_PR_RENDER=success
check activated-skipped 1 env A_PR_PEN=true
check cancelled 1 env R_FAST_TS=cancelled
check changes-failed 1 env R_CHANGES=failure
check missing-output 1 env A_FAST_TS=
check invalid-output 1 env A_PR_PEN=invalid
check inactive-failure 1 env R_PR_PEN=failure

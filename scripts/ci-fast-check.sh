#!/usr/bin/env bash
# One part of Fast Rust check or Fast Windows Rust check (.github/workflows/ci.yml).
#
# ci-fast-check.sh select <part>: prints the affected crates and the part's cargo arguments as step outputs.
#   EVENT_NAME, BEFORE_SHA  the GitHub event and, for a push, the commit before it
#   FORCE_WORKSPACE         true: check every crate (label ci:rust-full)
#   TARGET_SCOPE            all-targets (default; ci:train/push/full) or lib-bins (Stage 1 single-runner check)
#   INPUT_CRATES            crates of a workflow_dispatch run; empty for every crate
#   The clippy output is for the Windows jobs: true on a pull request with FORCE_WORKSPACE or whose diff adds or removes a
#   platform cfg.
#
# ci-fast-check.sh linux|windows: runs them.
#   FIRST_ARGS, SECOND_ARGS the arguments of its cargo check commands (scripts/ci-select-rust-crates.py --check-part)
#   CLIPPY                  true: also lint the crates of the part (scripts/ci-rustc-wrapper.sh)
#   CHECK_FORMAT            true: also run cargo fmt --check, beside the first build
#   CI_RUSTC_THREADS        front end threads of each rustc (default 4, the cores of a hosted runner); 0 turns them off
set -euo pipefail

usage="usage: $0 select <part> | linux | windows"

touches_platform_cfg() {
  git rev-parse --verify -q 'HEAD^1' >/dev/null || return 1
  git -c core.quotepath=false diff -U0 'HEAD^1' HEAD -- crates/ |
    grep -E '^[+-].*cfg(_attr)?\((target_os|unix|windows|not\()' >/dev/null
}

select_part() {
  local target_scope="${TARGET_SCOPE:-all-targets}"
  local args=(--check-part "$1" --target-scope "$target_scope" --format github-output) clippy=false
  if [ "${EVENT_NAME:?}" = "workflow_dispatch" ]; then
    if [ -n "${INPUT_CRATES:-}" ]; then
      args+=(--crates "$INPUT_CRATES")
    else
      args+=(--force-workspace --changed-stdin)
    fi
  else
    args+=(--git-diff --event "$EVENT_NAME" --before-sha "${BEFORE_SHA:-}")
    if [ "${FORCE_WORKSPACE:-}" = "true" ]; then args+=(--force-workspace); fi
  fi
  python3 scripts/ci-select-rust-crates.py "${args[@]}" </dev/null
  if [ "$EVENT_NAME" = "pull_request" ] && { [ "${FORCE_WORKSPACE:-}" = "true" ] || touches_platform_cfg; }; then
    clippy=true
  fi
  echo "clippy=$clippy"
}

case "${1:-}" in
  select)
    [ -n "${2:-}" ] || { echo "$usage" >&2; exit 2; }
    select_part "$2"
    exit 0
    ;;
  linux) check=(cargo check) ;;
  windows) check=(cargo xwin check --target x86_64-pc-windows-msvc) ;;
  *) echo "$usage" >&2; exit 2 ;;
esac

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
root=$(cd "$(dirname "$0")/.." && pwd)
status=0

format_pid=""
if [ "${CHECK_FORMAT:-}" = "true" ]; then
  cargo fmt --check >"$scratch/format" 2>&1 &
  format_pid=$!
fi

# Set here and not for the job: rust-cache hashes every RUSTC* variable of the job into its key.
export RUSTC_WORKSPACE_WRAPPER="$root/scripts/ci-rustc-wrapper.sh"
export CI_RUSTC_THREADS="${CI_RUSTC_THREADS:-4}"
export CI_CLIPPY="${CLIPPY:-}"
export CI_RUSTC_FALLBACK_LOG="$scratch/fallbacks"

run_check() {
  echo "+ ${check[*]} --locked $*"
  "${check[@]}" --locked "$@" || status=1
}
if [ -z "${FIRST_ARGS:-}${SECOND_ARGS:-}" ]; then
  echo "ci-fast-check: no affected crate in this part"
fi
# The second command runs after a failed first one too, so that one run shows the errors of both.
for arguments in "${FIRST_ARGS:-}" "${SECOND_ARGS:-}"; do
  if [ -n "$arguments" ]; then
    read -r -a args <<<"$arguments"
    run_check "${args[@]}"
  fi
done

if [ -n "$format_pid" ] && ! wait "$format_pid"; then
  cat "$scratch/format"
  echo "::error::cargo fmt --check failed"
  status=1
fi
if [ -s "$scratch/fallbacks" ]; then
  crates="$(sort -u "$scratch/fallbacks" | tr '\n' ' ')"
  echo "::warning::The parallel rustc front end failed and the plain compiler passed: ${crates}(scripts/ci-rustc-wrapper.sh)"
fi
exit "$status"

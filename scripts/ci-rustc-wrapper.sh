#!/usr/bin/env bash
# RUSTC_WORKSPACE_WRAPPER of Fast Rust check and Fast Windows Rust check (.github/workflows/ci.yml). Cargo runs it as
# "ci-rustc-wrapper.sh <rustc> <rustc arguments>" for workspace crates only: dependencies, and so the shared dependency
# cache, always come from the plain compiler.
#
# 1. Parallel front end. goat2-contracts, goat2-host-core and goat2-host-mcp-dispatch build one after the other, and one
#    rustc process checks a crate on one core. -Zthreads lets it use the idle ones. The option is unstable in the pinned
#    toolchain, so it needs RUSTC_BOOTSTRAP=1, and three rules keep the verdict that of the stable compiler:
#    - -Zallow-features= refuses every #![feature], which RUSTC_BOOTSTRAP alone would let through.
#    - A failed or stuck run is repeated with the plain compiler, and only that second result counts.
#    - CI_RUSTC_THREADS unset, empty, 0 or 1 turns all of this off.
# 2. Lints. With CI_CLIPPY=true, clippy-driver checks the crates the command selects (cargo -p) with -Dwarnings, as cargo
#    clippy would. cargo clippy also lints the workspace crates below them. Here another part of the check has selected
#    and linted those, and linting goat2-contracts again would add 44 seconds to every part.
set -uo pipefail

rustc=$1
shift

crate_name=""
previous=""
for argument in "$@"; do
  if [ "$previous" = "--crate-name" ]; then crate_name=$argument; fi
  previous=$argument
done

command=("$rustc")
extra=()
if [ "${CI_CLIPPY:-}" = "true" ] && [ -n "${CARGO_PRIMARY_PACKAGE:-}" ] && [ -n "$crate_name" ]; then
  command=(clippy-driver "$rustc")
  extra=(-Dwarnings)
fi

# Questions about the compiler (rustc -vV, --print) and build scripts run as they are.
threads=${CI_RUSTC_THREADS:-0}
if [ -z "$crate_name" ] || [[ "$crate_name" == build_script_* ]] || ! [ "$threads" -gt 1 ] 2>/dev/null; then
  exec "${command[@]}" "$@" ${extra[@]+"${extra[@]}"}
fi

# Cargo reads the diagnostics from stderr. They are held back until the run is known to count.
diagnostics=$(mktemp) || exit 1
trap 'rm -f "$diagnostics"' EXIT
if RUSTC_BOOTSTRAP=1 timeout --kill-after=10 "${CI_RUSTC_PARALLEL_TIMEOUT:-420}" \
  "${command[@]}" "$@" ${extra[@]+"${extra[@]}"} "-Zthreads=$threads" -Zallow-features= 2>"$diagnostics"; then
  cat "$diagnostics" >&2
  exit 0
fi
"${command[@]}" "$@" ${extra[@]+"${extra[@]}"}
status=$?
if [ "$status" -eq 0 ]; then
  # Shown by the job: the parallel front end failed on a crate that the plain compiler accepts.
  echo "$crate_name" >>"${CI_RUSTC_FALLBACK_LOG:-/dev/null}"
fi
exit "$status"

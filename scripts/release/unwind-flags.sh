#!/usr/bin/env bash
# Rust flags that shrink the unwind tables of the shipped macOS arm64 binaries, and their off switch. Sourced by
# build-dev-app.sh (Nightly and Stable) and build-pen-rust.sh. Dev, test and phone builds never read it. Measurements and
# evidence for every platform: docs/design/devlog/2026-12-27-release-unwind-tables.md.
#
# To turn them off, set the default below to off. That is the whole rollback.
#
#   -Cforce-unwind-tables=no
#       rustc asks LLVM for a table row at every instruction of every function. A panic needs rows only at calls, and only
#       in functions that can unwind. With "no", LLVM writes just those. Panics still unwind, run destructors and are
#       caught. The cost is that a backtrace read from the tables can stop at a function that cannot unwind.
#   -Cllvm-args=--emit-compact-unwind-non-canonical
#       LLVM otherwise keeps every Rust function with a destructor out of Apple's compact form, because its personality
#       routine is neither C++'s nor Objective-C's, and writes a long DWARF entry in __eh_frame instead. The linker takes
#       up to three personality routines per binary. It needs the first flag: rows at every instruction do not fit the
#       compact form.
#
# Both are stable flags, so there is no RUSTC_BOOTSTRAP and no compiler wrapper. kache and rust-cache see them in
# RUSTFLAGS and key on them. The second is an LLVM option without a stability promise. When rust-toolchain.toml changes,
# build goat2-host for macOS and check that it links without unwind warnings, that __eh_frame stays under its ceiling
# (host-size-budget.json) and that a panicking task leaves the host serving.
#
# Left out on purpose: Linux arm64 (the first flag cut one crash trace of the real host from 74 frames to 24), Linux x64
# (it saves about 2% of .eh_frame) and Windows (rustc refuses it).

GOAT2_UNWIND_MACOS_ARM64="${GOAT2_UNWIND_MACOS_ARM64:-on}"

# unwind_flags_for <rust target triple>: the flags of that target, or nothing.
unwind_flags_for() {
  case "$1" in
    aarch64-apple-darwin)
      [ "$GOAT2_UNWIND_MACOS_ARM64" != on ] \
        || printf '%s' "-Cforce-unwind-tables=no -Cllvm-args=--emit-compact-unwind-non-canonical" ;;
  esac
}

# unwind_host_target: the triple of this machine when it is the target above, or nothing.
unwind_host_target() {
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) printf '%s' aarch64-apple-darwin ;;
  esac
}

# add_unwind_flags <rust target triple>: exports RUSTFLAGS with the target's flags added once. Fails when RUSTFLAGS
# already holds an unwind flag this target must not get.
add_unwind_flags() {
  local flag wanted
  wanted=" $(unwind_flags_for "$1") "
  for flag in ${RUSTFLAGS:-}; do
    case "$flag" in
      -Cforce-unwind-tables=* | -Cllvm-args=--emit-compact-unwind*)
        case "$wanted" in
          *" $flag "*) ;;
          *) echo "unwind-flags.sh: RUSTFLAGS holds $flag, which ${1:-this target} must not get" >&2; return 1 ;;
        esac ;;
    esac
  done
  for flag in $wanted; do
    case " ${RUSTFLAGS:-} " in
      *" $flag "*) ;;
      *) RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$flag" ;;
    esac
  done
  [ -z "${RUSTFLAGS:-}" ] || export RUSTFLAGS
}

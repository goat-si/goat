#!/usr/bin/env bash
# Tests remove_release_dsyms in scripts/build-dev-app.sh, the .dSYM cleanup after the release cargo build, on a fake
# target/release laid out the way cargo leaves it on macOS. rustc writes deps/<bin>-<hash>.dSYM and cargo makes
# target/release/<bin>.dSYM a relative symlink to it (cargo-util paths.rs, link_or_copy for a directory). Nightly
# 20261222.1 failed because that cleanup deleted the goat2-host symbols before the release workflow archived them.
# Runs the function taken from build-dev-app.sh itself, on any OS (bash, find, ln). Never builds anything.
# Also tests scripts/release/check-host-dsym.sh, which refuses symbols without line numbers. On macOS that part compiles
# a three-line C file.
#
# usage: scripts/test-release-dsym-cleanup.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
unset GOAT2_KEEP_HOST_DSYM

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
expect() { if [[ "$2" == "$3" ]]; then ok "$1"; else fail "$1: got '$2', want '$3'"; fi; }

FUNC="$(sed -n '/^remove_release_dsyms() {$/,/^}$/p' "$ROOT/scripts/build-dev-app.sh")"
[[ -n "$FUNC" ]] || { echo "FAIL: scripts/build-dev-app.sh has no remove_release_dsyms function"; exit 1; }
eval "$FUNC"

# fixture <dir> [host-dsym-kind]: a release folder with goat2-host's symbols ("link": cargo's symlink to deps, the
# default; "dir": a real folder, as a cache may restore it), a stale goat2-host build, a sibling binary's symbols, a
# real .dSYM a tool left, and files that are no .dSYM.
fixture() {
  local d="$1"
  rm -rf "$d"
  mkdir -p "$d/deps/goat2_host-1a2b.dSYM/Contents/Resources/DWARF" "$d/deps/goat2_host-0ld0.dSYM/Contents" \
    "$d/deps/goat2_screen_cell-3c4d.dSYM/Contents" "$d/goat2.dSYM/Contents" "$d/deps/not-symbols" "$d/build"
  echo dwarf > "$d/deps/goat2_host-1a2b.dSYM/Contents/Resources/DWARF/goat2_host-1a2b"
  echo bin > "$d/goat2-host"
  if [[ "${2:-link}" == dir ]]; then
    mkdir -p "$d/goat2-host.dSYM/Contents/Resources/DWARF"
    echo dwarf > "$d/goat2-host.dSYM/Contents/Resources/DWARF/goat2_host-1a2b"
  else
    ln -s deps/goat2_host-1a2b.dSYM "$d/goat2-host.dSYM"
  fi
  ln -s deps/goat2_screen_cell-3c4d.dSYM "$d/goat2-screen-cell.dSYM"
}

# What is left that is named *.dSYM (links included), relative to <dir>, sorted on one line.
dsyms_in() { (cd "$1" && find . -name '*.dSYM' -prune | sed 's|^\./||' | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//'); }
host_dwarf() { cat "$1/goat2-host.dSYM/Contents/Resources/DWARF/goat2_host-1a2b" 2>/dev/null || echo missing; }
others_kept() { [[ -f "$1/goat2-host" && -d "$1/deps/not-symbols" && -d "$1/build" ]] && echo yes || echo no; }

REL="$WORK/target/release"

# The cleanup before this fix, and the narrower one first proposed for it, both lose goat2-host's symbols.
fixture "$REL"
find "$REL" -maxdepth 2 -name '*.dSYM' -type d -prune -exec rm -rf {} + 2>/dev/null || true
expect "old cleanup deletes the folder cargo's goat2-host.dSYM link points to" "$(host_dwarf "$REL")" missing
fixture "$REL"
find "$REL" -maxdepth 2 -name '*.dSYM' -type d ! -path "$REL/goat2-host.dSYM" -prune -exec rm -rf {} + 2>/dev/null || true
expect "excluding only the link path still deletes its folder" "$(host_dwarf "$REL")" missing

# GOAT2_KEEP_HOST_DSYM=1 keeps goat2-host's link and folder and removes every other .dSYM.
fixture "$REL"
GOAT2_KEEP_HOST_DSYM=1 remove_release_dsyms "$REL"
expect "keep: goat2-host symbols still resolve through the link" "$(host_dwarf "$REL")" dwarf
expect "keep: only goat2-host's link and folder are left" "$(dsyms_in "$REL")" "deps/goat2_host-1a2b.dSYM goat2-host.dSYM"
expect "keep: binaries and other folders untouched" "$(others_kept "$REL")" yes

# The same through a release path with a symlink in it (the checkout reached through a link).
ln -s "$WORK/target" "$WORK/linked-target"
fixture "$REL"
GOAT2_KEEP_HOST_DSYM=1 remove_release_dsyms "$WORK/linked-target/release"
expect "keep through a linked path: goat2-host symbols kept" "$(host_dwarf "$REL")" dwarf
expect "keep through a linked path: the rest removed" "$(dsyms_in "$REL")" "deps/goat2_host-1a2b.dSYM goat2-host.dSYM"

# A real goat2-host.dSYM folder (no link) is kept too.
fixture "$REL" dir
GOAT2_KEEP_HOST_DSYM=1 remove_release_dsyms "$REL"
expect "keep a real folder: goat2-host symbols kept" "$(host_dwarf "$REL")" dwarf
expect "keep a real folder: the rest removed" "$(dsyms_in "$REL")" "goat2-host.dSYM"

# Without GOAT2_KEEP_HOST_DSYM=1 (unset, empty or another value) every .dSYM goes, links included.
for keep in unset "" 0 true; do
  fixture "$REL"
  if [[ "$keep" == unset ]]; then
    remove_release_dsyms "$REL"
  else
    GOAT2_KEEP_HOST_DSYM="$keep" remove_release_dsyms "$REL"
  fi
  expect "GOAT2_KEEP_HOST_DSYM=$keep: no .dSYM left" "$(dsyms_in "$REL")" ""
  expect "GOAT2_KEEP_HOST_DSYM=$keep: binaries and other folders untouched" "$(others_kept "$REL")" yes
done

# A missing release folder is no error.
if remove_release_dsyms "$WORK/absent"; then ok "a missing release folder is skipped"; else fail "a missing release folder failed"; fi

# check-host-dsym.sh: the kept symbols must name a line of goat2_host::main. nm and atos are stubs here, so this runs on
# any OS.
CHECK="$ROOT/scripts/release/check-host-dsym.sh"
STUBS="$WORK/stubs"
mkdir -p "$STUBS"
printf '#!/bin/sh\nprintf "%%s\\n" "$NM_OUT"\n' > "$STUBS/nm"
# atos knows a line only for the address in LINE_AT, when that is set.
cat > "$STUBS/atos" <<'EOF'
#!/bin/sh
for last; do :; done
if [ -n "${LINE_AT:-}" ] && [ "$last" != "$LINE_AT" ]; then echo "other (in goat2_host-1a2b) + 0"; else echo "$ATOS_OUT"; fi
EOF
chmod 755 "$STUBS/nm" "$STUBS/atos"
MAIN_SYMBOL="0000000100001000 t __ZN10goat2_host4main17h14d04330b364e748E"
# check_says <symbol lines> <atos answer>: what check-host-dsym.sh does with a goat2-host.dSYM that answers so.
check_says() {
  if NM_OUT="$1" ATOS_OUT="$2" PATH="$STUBS:$PATH" bash "$CHECK" "$REL/goat2-host" >"$WORK/check.log" 2>&1; then echo passes; else echo fails; fi
}
fixture "$REL"
expect "symbols with a line pass" "$(check_says "$MAIN_SYMBOL" "goat2_host::main::h14d0 (in goat2_host-1a2b) (main.rs:29)")" passes
expect "a name without a line fails" "$(check_says "$MAIN_SYMBOL" "goat2_host::main::h14d0 (in goat2_host-1a2b) + 0")" fails
expect "line 0 fails" "$(check_says "$MAIN_SYMBOL" "goat2_host::main::h14d0 (in goat2_host-1a2b) (main.rs:0)")" fails
# The real host lists tracing data of main, and main's closures, around the function.
AROUND_MAIN="0000000100000100 d __ZN10goat2_host4main10__CALLSITE17hd8636d1b57982365E
0000000100000200 t __ZN10goat2_host4main28_\$u7b\$\$u7b\$closure\$u7d\$\$u7d\$17h0123456789abcdefE
$MAIN_SYMBOL"
expect "main itself is looked up, not its data or closures"   "$(LINE_AT=0x0000000100001000 check_says "$AROUND_MAIN" "goat2_host::main::h14d0 (in goat2_host-1a2b) (main.rs:29)")" passes
expect "symbols without goat2_host::main fail" "$(check_says "0000000100001000 t _other" "other (main.rs:29)")" fails
rm -rf "$REL/goat2-host.dSYM"
expect "a missing .dSYM fails" "$(check_says "$MAIN_SYMBOL" "goat2_host::main (main.rs:29)")" fails

# The real tools on macOS: object paths shortened by -oso_prefix lose the lines, a prefix that matches nothing keeps them
# (crates/goat2-host/build.rs).
if [[ "$(uname -s)" == Darwin ]] && command -v clang >/dev/null && command -v dsymutil >/dev/null; then
  mac="$(cd "$WORK" && pwd -P)/mac"
  mkdir -p "$mac/deps"
  printf 'int f(void) __asm__("__ZN10goat2_host4main17h0E");\nint f(void) { return 0; }\nint main(void) { return f(); }\n' > "$mac/main.rs"
  clang -g -x c -c "$mac/main.rs" -o "$mac/deps/main.o"
  for prefix in "$mac/" /goat2-no-prefix/; do
    rm -rf "$mac/goat2-host" "$mac/goat2-host.dSYM"
    clang "$mac/deps/main.o" -Wl,-oso_prefix,"$prefix" -o "$mac/goat2-host"
    (cd / && dsymutil "$mac/goat2-host" -o "$mac/goat2-host.dSYM" 2>/dev/null) || true
    if bash "$CHECK" "$mac/goat2-host" >/dev/null 2>&1; then got=passes; else got=fails; fi
    if [[ "$prefix" == "$mac/" ]]; then want=fails; else want=passes; fi
    expect "real dsymutil, -oso_prefix ${prefix/#$mac/<build folder>}" "$got" "$want"
  done
else
  echo "skip: the real dsymutil cases need macOS"
fi

if [[ "$FAILS" -gt 0 ]]; then
  echo "$FAILS failure(s)"
  exit 1
fi
echo "all release .dSYM tests passed"

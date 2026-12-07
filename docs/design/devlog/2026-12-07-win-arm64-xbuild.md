# Windows arm64 host binaries cross-built on lidge

Lane: `goat2_win_arm64_xbuild`. Builds on the lidge `host_xbuild` job from the sibling lane
(`goat2_release_lidge_xbuild`, win-x64 + linux-arm64) and adds `aarch64-pc-windows-msvc`.

## Problem

The `win-arm64` leg of `goat2-release.yml` built its Rust host binaries natively on `windows-11-arm`:
"Build Rust host binaries" took 2224 s (run 47751750880), 2218 s (47716032240) and 1390 s (47679802088).
cargo-xwin on lidge built x64 in about 8 minutes but failed for aarch64:

| Probe run | Mode | Result |
|---|---|---|
| 47755074242 | cargo-xwin clang-cl (default) | ring 0.17.14: `clang: error: no such file or directory: '/imsvc'` |
| 47757053355 | `--cross-compiler clang` | ring passes; libsqlite3-sys: `'Windows.h' file not found` |
| 47761151856 | clang-cl + `clang` shim for ring | ring passes; psm 0.1.32 fails assembling `aarch_aapcs64.s` |
| 47762248726 | clang driver for all target C over the xwin SDK | success, cargo 11m28s (688 s) |

Causes (sources read at the pinned versions):

- ring 0.17.14 `build.rs` `configure_cc` swaps in plain `clang` for Windows aarch64 whenever the compiler is not
  plain clang, but keeps `CFLAGS_<target>`, where cargo-xwin 0.24.2 (latest; ring 0.17.14 is also latest) puts
  clang-cl-only `/imsvc DIR` pairs.
- `--cross-compiler clang` downloads the newest `trcrsired/windows-msvc-sysroot` release at build time (unpinned)
  with lowercase-only headers, hence `Windows.h`.
- psm 0.1.32 `build.rs` treats an MSVC-like compiler on a non-Windows host as "use the GNU assembly file" but only
  adds `-xassembler-with-cpp` and its `CFG_*` defines for a non-MSVC compiler, so clang-cl assembles the
  unpreprocessed file. x64's GNU file has no macros, which is why x64 passes.

## Decision

Stay in cargo-xwin's clang-cl mode (same pinned xwin SDK and linker setup as win-x64, case symlinks included) and
compile the target's C with the clang driver:

- `CC_aarch64-pc-windows-msvc=clang` on the build command; cc-rs reads the dashed name before the underscored one
  cargo-xwin sets. ring and psm then take their GNU-style paths.
- a `clang` shim first on PATH rewrites `/imsvc DIR` to `-idirafter DIR` (clang's own headers stay first, as with
  clang-cl) and `/clang:X` to `X` (the job's prefix maps). cargo-xwin links its `clang-cl` to the first `clang`
  on PATH, so the shim runs the real driver with `--driver-mode=cl` when called by that name.
- `-C link-arg=-defaultlib:oldnames`: plain-clang objects carry no oldnames directive (cargo-xwin's own clang mode
  adds the same flag).

No Cargo.lock change. Matrix field `c_driver: clang` gates it to win-arm64.

## Verification

- Probe 47762248726 (lidge): all three exes `PE32+ ... ARM64`; imports only system DLLs (no `vcruntime*`,
  `api-ms-win-crt-*`), so the CRT is static; zero build warnings.
- Shim argument rewriting checked locally with a fake driver (spaces in paths, clang-cl symlink name).
- `actionlint` (with shellcheck) clean.
- Release dry run 47766313378 (`workflow_dispatch` from this branch on top of the sibling's `de739130`, building
  goat2 `48779df28aa`, `publish=false`): "Cross-build host win-arm64" built in 977 s (cargo 15m44s while three
  other cargo builds shared lidge) and passed the job's checks (ARM64 PE32+, no dynamic CRT import, embedded
  `goat2-host` manifest, no absolute lidge path). "Desktop windows arm64" on `windows-11-arm` packaged those
  binaries and passed "Verify platform desktop and server release" (`verify-win-arm64.json` `ok: true`, smoke
  `goat2.exe --version` and `goat2-host.exe` version among its checks). No C-crate build warnings.
- The macOS leg of that run is refused by the `goat2-release-mac` environment for a non-goat2 branch (expected).

Leg time: "Build Rust host binaries" on `windows-11-arm` 1390-2224 s before; on lidge 688 s uncontended (probe)
and 977 s under contention. In the dry run the win-arm64 leg still took 40 min end to end because its cross-build
waited 19 min for a free lidge slot behind another release run.

NOT RUN: a tag or goat2-branch release run (the macOS leg and publish need one).


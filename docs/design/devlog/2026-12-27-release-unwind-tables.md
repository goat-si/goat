# Smaller unwind tables in the release binaries

Nightly and Stable builds for macOS arm64 pass stable compiler flags that shrink their unwind tables. Linux arm64 is
unchanged, because its flag cut a crash trace of the real host short. Windows and Linux x64 are unchanged, because nothing
tested there is worth shipping. The flags, their reasons and their off switch are in `scripts/release/unwind-flags.sh`.

## Published sizes

`goat2-host` of `goat2-v0.1.0-nightly.20261226.4` (`4dce056b7f4a`), in bytes.

| Target | File | Unwind tables | Exception tables |
| --- | ---: | --- | ---: |
| macOS arm64 | 410,515,280 | `__eh_frame` 41,545,580, `__unwind_info` 6,321,952 | 20,848,496 |
| Linux arm64 | 435,872,472 | `.eh_frame` 38,066,024, `.eh_frame_hdr` 4,701,828 | 27,922,352 |
| Linux x64 | 493,567,528 | `.eh_frame` 36,272,236, `.eh_frame_hdr` 4,705,452 | 26,554,064 |
| Windows arm64 | 504,408,064 | `.pdata` 13,625,168, `.xdata` 24,792,444 | 41,699,144 |
| Windows x64 | 632,445,952 | `.pdata` 20,719,416, `.xdata` 36,626,776 | 42,176,468 |

lld-link merges `.xdata` into `.rdata`, so the Windows `.xdata` and exception table sizes come from a parser that
follows every `.pdata` entry. They are not section sizes.

## What was tested on each platform

The test program uses serde, tokio, regex and a small C++ library, built with rustc 1.95.0 at opt-level `s`. Sizes are
`__eh_frame` or `.eh_frame` in bytes.

| Target | Default | `-Zuse-sync-unwind=yes` | `-Cforce-unwind-tables=no` |
| --- | ---: | ---: | ---: |
| macOS arm64, thin LTO, with the LLVM flag below | 184,904 | 30,600 | 30,600 |
| Linux arm64, no cross-crate LTO (Nightly) | 193,688 | 142,156 | 139,060 |
| Linux arm64, thin LTO (Stable) | 192,632 | 144,836 | 144,964 |
| Linux x64, no cross-crate LTO | 176,392 | 176,296 | 172,408 |

- **macOS arm64.** The pair is `-Cforce-unwind-tables=no` and `-Cllvm-args=--emit-compact-unwind-non-canonical`. By
  default rustc asks for a table row at every instruction, which Apple's compact form cannot express, and LLVM keeps Rust
  functions with destructors out of that form. Each flag lifts one of the two limits. The LLVM flag alone saved under 1%.
- **Linux arm64.** The first flag alone, because Linux has no compact form. Rejected on the real host, see below.
- **Linux x64.** LLVM writes the same rows either way: a file compiled with and without `-Zuse-sync-unwind=yes` has
  identical code, `.eh_frame` and `.gcc_except_table`. `-Cforce-unwind-tables=no` saves 2.3%. Forced frame pointers save
  11% of `.eh_frame`, but the code grows and the compressed size stays about the same.
- **Windows x64 and arm64.** The same comparison gives identical code, `.pdata` and `.xdata`. rustc refuses
  `-Cforce-unwind-tables=no` ("target requires unwind tables"). None of the unwind options in LLVM's hidden option list
  makes these tables smaller. The arm64 host has 1,703,146 `.pdata` entries against 587,727 frame entries on Linux
  arm64, probably because each cleanup block is a function of its own on Windows. Less cleanup code would shrink them.

anomalyco/opencode (MIT, `6a0362f7dfa8`) uses its unwind flags on macOS only, with `-Zuse-sync-unwind=yes`,
`RUSTC_BOOTSTRAP` and a compiler wrapper. The stable flag needs neither and no code was copied.

## The cost

Functions that cannot unwind may get no table entry. A backtrace read from the tables can stop at one of them: gdb, perf
in DWARF mode, and Rust's own `Backtrace`. In a case built for this on Linux arm64 without cross-crate LTO, the trace fell
from 17 frames to 8. The same case kept all frames on macOS and with thin LTO. No crate in this repository captures a
`Backtrace`. Catching a panic does not depend on those entries.

## Checks on the test program

A caught panic, 10 of 20 tokio tasks panicking, a panicking thread, a panicking blocking task, destructor counts and a C++
exception caught inside C++ gave the default build's results on macOS arm64, on Linux x64 (glibc 2.39) and in an arm64 Linux
virtual machine. kache 2.4.0 puts `-C` flags in its cache key (`src/cache_key.rs`), so it cannot return objects built
without them.

## The real macOS host

Observed 2026-12-27 on macOS 27.2 arm64, rustc 1.95.0. Both sides are `77b6ce0ab501` (#7532, which builds the release for
size) with the release job's cargo arguments, thin LTO, line tables and packed debug info. Only the two flags differ. Both
sides also used `profile.release.build-override.strip="none"`, a local workaround that is not in the release.

| `goat2-host`, bytes | Default | With the flags |
| --- | ---: | ---: |
| File | 301,378,864 | 266,468,976 |
| tar.gz (gzip -6) | 112,914,834 | 105,804,049 |
| `__eh_frame` | 33,348,232 | 59,992 |
| `__unwind_info` | 5,416,024 | 4,088,272 |
| `__gcc_except_tab` | 14,800,204 | 14,800,176 |
| `__text` | 203,583,532 | 203,573,740 |

| Other binaries, file bytes | Default | With the flags |
| --- | ---: | ---: |
| `goat2` | 35,953,680 | 31,825,680 |
| `goat2-pen-rust` | 16,437,216 | 14,109,024 |
| `goat2-acp-mcp-bridge` | 5,606,816 | 4,979,360 |
| `goat2-screen-cell` | 2,187,264 | 2,104,704 |
| `goat2-sandbox-exec` | 1,317,456 | 1,201,872 |

- Neither build printed a warning. The host step took 1,425 s and 1,290 s with 6 jobs. Machine load and cache state differed.
- **Panics.** A temporary, uncommitted hook on `/health` made the real host panic in a tokio task, a blocking task, a thread, a
  request handler, and under a `catch_unwind` below a function that cannot unwind. Every panic stayed where it happened, all
  destructors ran and `/health` answered 200 after each. The `RUST_BACKTRACE=full` traces had the same frames and names as
  the default build in all five cases (38, 28, 21, 63 and 65 frames).
- **C++ exceptions.** Five broken models through `goat2-host --memory-embed-worker` came back as normal errors and the worker
  kept answering. A debugger confirmed that one throws inside ONNX Runtime's shape inference and is caught there.
- **Start and stop.** With a scratch data folder and a free port the host answered `/health` with 200 and stopped with exit 0,
  also as an ad-hoc signed copy that passed `codesign --verify --strict`.
- **Diagnostics.** `sample` walked the stacks, with the main thread as deep as in the default build. The dSYM had the binary's
  UUID, and `atos` gave the name `goat2_host::main` but no source line. The default build has the same gap, which
  `2026-12-27-macos-dsym-line-numbers.md` explains and fixes.
- **Wiring.** The edited `scripts/release/build-pen-rust.sh` itself built `goat2-pen-rust` with a small `__eh_frame`. The edited
  `build-dev-app.sh` was only checked by its test.
- **Size check.** `host-size.ts check --target macos-arm64` fails on the default build and passes with the flags.

Seen on the default build, unrelated to the flags: the embedding worker can crash on exit when its stdin closes while a model
is still loading.

NOT RUN: Developer ID signing, notarization, a release workflow run, and any
linked or running Windows program.

## The real Linux arm64 host

Observed 2026-12-27. Both sides are `51514948284d` built as the Nightly release does (cargo-zigbuild for glibc 2.28, no
cross-crate LTO, `semantic-onnx-dynamic`), `goat2-host` only, with the same temporary panic hook as on macOS. They ran in an
arm64 virtual machine with glibc 2.39, unstripped, because a stripped Linux host prints no names. Sizes are after stripping.

| `goat2-host`, bytes | Default | With `-Cforce-unwind-tables=no` |
| --- | ---: | ---: |
| File | 295,310,344 | 282,954,216 |
| tar.gz (gzip -6) | 109,881,595 | 107,723,221 |
| `.eh_frame` | 33,312,392 | 21,106,700 |

| Panic in | Frames, default | Frames, with the flag |
| --- | ---: | ---: |
| tokio task | 46 | 46 |
| blocking task | 36 | 36 |
| thread | 29 | 29 |
| request handler | 72 | 72 |
| nested calls under a `catch_unwind`, below a function that cannot unwind | 74 | 24 |

Every panic was caught, all destructors ran and `/health` answered 200 after each, on both sides. In the last case the trace
stops at the function that cannot unwind. That function is ours, and everything above it is missing too. 16,639 functions of
this host lost their table entry, and a trace can stop at any of them. That is not worth 2.2 MB of download, so Linux arm64
stays on the default. The hook case is built to show this. How often a real crash would meet it is not known.

## When the toolchain changes

Build `goat2-host` for macOS and check that it links without unwind warnings, that `__eh_frame` stays under its ceiling in
`scripts/release/host-size-budget.json`, and that a panicking task leaves the host serving. The LLVM option has no stability
promise.

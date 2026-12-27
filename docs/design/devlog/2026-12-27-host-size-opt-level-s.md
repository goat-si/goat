# Host size, stage 1: build for size by default

## Goal

A smaller shipped `goat2-host` from release profile settings alone, without a slower host. `panic = "abort"` (stage 2) is a
measurement and does not ship.

Work class: C4 (release).

## Baseline

Observed on 2026-12-27 on macOS arm64 (15 cores), Rust 1.95, at `2b747c0bf5349c6d4c205d57186ee3ea63345319`. The numbers belong to
that commit. The branch was then rebased, and the binaries were not built again on the new base.

## How it was measured

One build at a time in one target folder, cleaned before each variant. The arguments, the deployment target 13.0 and the path
remapping are the macOS release leg's:

```sh
cargo build --release --locked -p goat2-host -p goat2-acp-mcp-bridge -p goat2-screen-cell -p goat2-sandbox \
  --config 'profile.release.package.goat2-host.opt-level="s"' --config 'profile.release.package.goat2-host.strip="symbols"'
cargo build --release --locked -p goat2-pen-cli --bin goat2-pen-rust
```

Variants were passed as `--config <file>`. Three differences from the release leg:

- `profile.release.build-override.strip = "none"` in every variant. On macOS 27.0 the plain command fails: Cargo strips proc macro
  libraries, and with deployment target 13.0 the result does not load ("mis-aligned LINKEDIT string pool", then `can't find crate
  for zeroize_derive`). The setting reaches build scripts and proc macros only.
- No line tables and no `.dSYM`, which the release leg adds and strips again.
- The binaries carry a commit stamp and no version, and they are not signed.

## Sizes

Bytes, thin LTO.

| Binary | A: before | B1: "s" by default, CLI at "s" | Chosen: "s" by default, CLI at 3 |
|---|---:|---:|---:|
| goat2-host | 414,056,880 | 301,383,888 | **301,431,600** |
| goat2-host as tar.gz | 156,442,446 | 112,905,105 | 112,927,111 |
| goat2 | 32,425,936 | 36,193,792 | 36,025,792 |
| goat2-screen-cell | 2,241,824 | 2,187,232 | 2,187,232 |
| goat2-pen-rust | 20,159,856 | 16,455,520 | 16,455,520 |
| goat2-acp-mcp-bridge | 6,355,024 | 5,606,848 | 5,606,848 |
| goat2-sandbox-exec | 1,398,928 | 1,317,440 | 1,317,440 |

Sections of `goat2-host` (`size -m`):

| Section | A | B1, CLI at "s" |
|---|---:|---:|
| __text | 304,204,648 | 203,579,972 |
| __const (__TEXT) | 23,021,896 | 21,469,512 |
| __eh_frame | 41,658,008 | 33,362,240 |
| __gcc_except_tab | 20,903,116 | 14,797,124 |
| __unwind_info | 6,337,856 | 5,417,360 |

## Speed

The real `goat2-host`, before and with the chosen profile, on a scratch data folder with 1,000 threads and a port the system chose.
Five alternating starts each, no build running. Medians, with the range of the five runs:

| Measure | A | Chosen |
|---|---:|---:|
| Start until `/health` answers | 387 ms (376 to 559) | 380 ms (364 to 2,935) |
| One `/health` request, median of 1,000 | 59.7 µs (58.5 to 61.0) | 60.4 µs (52.9 to 65.4) |
| CPU time while the search index fills | 3.69 s (3.46 to 3.84) | 3.69 s (3.65 to 3.84) |
| One `search_threads` request, median of 120 | 3.78 ms (3.47 to 3.93) | 3.55 ms (3.44 to 3.62) |

No slowdown shows. The 2,935 ms was the first start of that binary, probably the system's check of a new file. A had been started
once before.

Small programs built with each profile, 12 interleaved rounds. `repo_map` maps this repository's `crates` folder and
`startup_bench` writes, opens and re-indexes 1,000 threads. Medians against A, with the fastest runs compared in brackets. "Listed"
is the chosen exception list:

| Measure | A | "s" everywhere | "s" with the list |
|---|---:|---:|---:|
| Repository map, CPU time | 13.46 s | +8.6% (+9.4%) | +8.6% (-1.0%) |
| Repository map, cold, elapsed | 1.95 s | +7.9% (+9.1%) | +7.3% (+0.1%) |
| Thread store, CPU time | 0.339 s | +14.1% (+16.8%) | +0.7% (+2.3%) |
| Thread store, card index rebuild | 108 ms | +4.6% (+7.9%) | +2.6% (+5.9%) |
| Thread store, writing | 1,080 ms | +3.2% (+4.1%) | -0.2% (+0.5%) |

The list wins back the thread store's CPU time. A cold repository map may be about 7% slower than before: the medians say so and the
fastest runs do not. Two shorter runs gave a QuickJS cell +3.4% with "s" everywhere and -1.6% with the list, within their noise.

Build times are not comparable. kache served 133 of about 905 cacheable crates in A and 337 of about 883 in B1.

## Decisions

- `opt-level = "s"` is the default of `[profile.release]`. 68 CPU-heavy crates keep 3, listed by kind in `Cargo.toml`. The list
  as a whole wins back the thread store's CPU time (table above). Most entries are a caution based on what the crate does, and none
  was measured on its own.
- `goat2-host-cli` keeps opt-level 3. Against "s", `goat2` is 168,000 bytes smaller and `goat2-host` 47,712 larger. `goat2` itself grows by
  3.6 MB (11%) at either level. Its ceiling is 100 MiB.
- `codegen-units = 1` stays on the three crates that had it. Without it `goat2-host` is 5.5 MB and `goat2` 3.0 MB larger
  (follow-up below). It is not the build-time bottleneck.
- `panic` stays `unwind`, `strip` stays `symbols`, `lto` stays `thin`.
- The other form, "s" for workspace crates and 3 for every dependency (`package."*"`), was not chosen and its size is not measured.
  By the unit graph it also builds all proc macros and build scripts at opt-level 3.
- Cargo 1.95 resets `strip` to `debuginfo` in a package override that sets only `opt-level`. That does not change a library. The
  phone overrides name `strip` so that they match the old settings exactly.

## The phone library

`release-mobile` inherits the package list of `release`, so `[profile.release-mobile.package]` sets each listed crate back.
Proof: `cargo build --locked --profile release-mobile -p goat2-client-ffi --target <t> --unit-graph -Z unstable-options` before
and after, for the two iOS, four Android and the macOS targets. All 209 to 214 units built for the target have identical profiles
(opt-level "s", one codegen unit, thin LTO, unwind, no strip). A few build-time units for the build machine (`memchr`, `serde_json`
and four build scripts) move from opt-level 0 to "s".

## Why abort does not ship

Reported by the coordinator: one live log held 624 recovered worker panics from a UTF-8 slicing bug in `goat2-memory` (fixed in
`024fccb30ce`). With abort each one ends the host and every running thread. tokio's own recovery (a panic ends one task, and its
`JoinError` reaches the caller) covers every spawned task. These production sites in the host's dependency closure catch or read a
panic themselves, and would stop working:

| Site | What it keeps working today |
|---|---|
| goat2-thread-store/src/store/compact_queue.rs:198 | A failed compaction poisons one thread instead of leaving it marked as compacting |
| goat2-host-core/src/core/actor/preparation.rs:250 | A failed worktree preparation settles with Retry |
| goat2-host-engines/src/providers/auth.rs:747 | A failed sign-out releases the sign-in barrier |
| goat2-host-engines/src/providers/sign_in_check.rs:421 | A failed sign-in check ends as failed and releases the barrier |
| goat2-control/src/wire/gate.rs:727 | A failed dial is reported to its callers |
| goat2-host-ports/src/board/effects.rs:174 | One board listener's failure does not stop the others |
| goat2-host-screen/src/cursor/phases.rs:847, 854 | A lost agent cursor event does not stop the queue |
| goat2-host-secrets/src/keyring.rs:353 | A failed keyring call reads as "unavailable" |
| goat2-host-mcp-dispatch/src/chrome_authorizer.rs:258 | A failed check denies the Chrome action |
| goat2-mobile-transport/src/pen/direct_hints.rs:563 | A failed load starts with an empty hint store |
| goat2-host-ws/src/http_wire.rs:153 | A failed hash or encode sends the plain body |
| goat2-host-ws/src/mcp_oauth_loopback.rs:549 | A failed answer ends the sign-in |

Nine more sites only pass a panic on to the task that waits for it, which then ends alone:
goat2-engine-api/src/fs_gate.rs:463, goat2-host-checkpoint/src/checkpoint/capture.rs:223,
goat2-host-core/src/core/host_background.rs:770 and 789, goat2-host-device/src/device/phone_relay.rs:711,
goat2-host-engines/src/engine/acp/registry.rs:743, goat2-host-kit/src/coalesce.rs:167, goat2-host-ports/src/forge/ws.rs:281 and
goat2-host-worktree/src/worktree/blocking.rs:87. Guards that clean up on drop during a panic (for example `SyncWorkerGuard` in
goat2-host-bot/src/bot/pool_backpressure.rs) would not run either.

## Checks

- `node --test scripts/release/host-size.test.ts scripts/release/package-mac-release.test.ts`: 24 passed. Against the old
  `Cargo.toml` the rewritten profile test fails and the other 7 size tests pass.
- `pnpm check:ratchets`: passed (exit 0).
- The unit graph of the committed `Cargo.toml` equals the one of the measured `--config` form for the host and Pen builds.

- NOT RUN: the size of the `package."*"` form.
- NOT RUN: Linux and Windows builds, signing, notarization, an embedding benchmark, a crypto or compression benchmark, and a build
  of the phone library. The phone proof is the unit graph.
- Risk: Linux and Windows sizes are not measured. On macOS arm64 their LTO mode saves 28.4% (follow-up below). The ceilings in
  `scripts/release/host-size-budget.json` are unchanged, and the first nightly shows the real sizes.

## Follow-up measurements

Observed on 2026-12-27, after #7532 was merged. Same machine, same base `2b747c0bf534` and same arguments. None of these variants
is committed. The function count is the number of entries `dyld_info -function_starts` prints.

| Variant, thin LTO | goat2-host | tar.gz | goat2 | __text | Functions |
|---|---:|---:|---:|---:|---:|
| Before | 414,056,880 | 156,442,446 | 32,425,936 | 304,204,648 | 711,475 |
| Shipped form | 301,431,600 | 112,927,111 | 36,025,792 | 203,621,964 | 578,885 |
| Shipped form without `codegen-units = 1` | 306,942,192 | 114,744,349 | 38,996,704 | 207,369,572 | 594,649 |
| Shipped form with `panic = "abort"` | 211,366,032 | 84,183,470 | 27,015,472 | 166,615,460 | 459,432 |

The mode Linux and Windows nightlies use, built for macOS arm64. These are not Linux or Windows sizes.

| `LTO=false` | goat2-host | tar.gz | goat2 | goat2-pen-rust | goat2-screen-cell |
|---|---:|---:|---:|---:|---:|
| Before | 451,520,544 | 174,152,158 | 34,908,896 | 19,470,160 | 2,266,864 |
| Shipped form | 323,069,440 | 122,821,380 | 38,641,520 | 17,661,280 | 2,244,144 |

### Fat LTO

`goat2-host` alone, in the shipped form plus `lto = "fat"` and `codegen-units = 1` for every crate. The host-only build resolves the
same features as the full one.

| | Thin LTO, shipped form | Fat LTO |
|---|---:|---:|
| goat2-host | 301,431,600 | 195,976,944 (-35.0%) |
| tar.gz | 112,927,111 | 85,586,504 |
| __text | 203,621,964 | 146,966,140 |
| __eh_frame, __gcc_except_tab and __unwind_info | 53,580,156 | 24,012,124 |
| Functions | 578,885 | 232,890 |
| Peak memory of one rustc | 11.8 GB | 29.9 GB |
| Final compile and link of goat2-host | 195 s, beside goat2 | 810 s, alone |

- The whole fat build took 1,197 s. It does not compare with the thin builds, which built more binaries and had other cache states.
- The machine has 48 GB and did not swap. The other binaries were not built. A build that links several binaries with fat LTO at the
  same time would need several times that memory.
- Three alternating starts each, thin against fat: start 376 and 376 ms, `/health` 61.4 and 59.8 µs, search 3.82 and 3.48 ms, CPU
  time to fill the search index 3.66 and 3.56 s. No slowdown shows.
- Fat LTO with unwinding is smaller than thin LTO with `panic = "abort"`, and it keeps panic recovery.

### Which release runners could hold fat LTO

One rustc needed 29.9 GB on macOS arm64. The peak on Linux and Windows is not measured.

| Release build | Runs on | Memory | Room for a 30 GB rustc |
|---|---|---:|---|
| macOS arm64 | Self-hosted Mac Studio | 64 GB | Yes, depending on what else runs there |
| Linux x64, and the cross-build of Linux arm64 | Self-hosted runners labelled `lidge`, one shared machine with 32 threads | 121 GiB usable, all runners together limited to 104 GiB and slowed from 96 GiB | Yes by these numbers, to be measured |
| Windows x64 and arm64 | GitHub-hosted `windows-2025` and `windows-11-arm` | 16 GB each | No |

- The coordinator read the `lidge` numbers on the machine on 2026-12-27. 103 GiB were available while CI jobs ran. An earlier report gave
  this machine 32 GB and ruled Linux out. That was another machine.
- The Windows memory is GitHub's published size for public repositories. SignPath signs only what a GitHub-hosted runner built, so
  Windows cannot move to the shared machine.
- Linux nightlies set `CARGO_PROFILE_RELEASE_LTO=false`. Dependencies built that way carry no LLVM bitcode, and a fat step after them
  fails with "options `-C embed-bitcode=no` and `-C lto` are incompatible" (tried on a two-crate example with Rust 1.95).

### Build time of one codegen unit

The two builds had similar cache states (62 and 86 crates compiled). The dispatch crate took 98 s with one unit and 74 s without,
the CLI 36 and 68 s. `goat2-contracts` takes about 190 s and the final link of `goat2-host` about 200 s, so those two are the
bottleneck.

### Misaligned string pool

`dyld_info -validate_only` also reports it for `goat2-sandbox-exec` in every variant, the old profile included, and for `goat2-host`
in the two `LTO=false` builds. Those executables start on macOS 27.0. Only libraries that a process loads are refused, which here
means proc macros. The release Mac ran macOS 26.6.2 on this date. A release build there after an upgrade to macOS 27 would
probably fail like the plain command above.

- NOT RUN: fat LTO for the other binaries, on Linux or Windows, and in the release leg. A benchmark of fat LTO beyond the four
  measures above.

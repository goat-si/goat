# Static ONNX Runtime on glibc older than 2.38 (goat-si/goat#5544)

## Goal
On Linux with glibc older than 2.38 (Ubuntu 22.04, Debian 12) a source build of goat2-host with its default features
stops early with one readable error that names the working command, instead of compiling the whole crate graph and then
failing to link. That command (`--features goat2-host/semantic-onnx-dynamic`, what every shipped Linux and Windows build
uses) builds there, and its tests run. glibc 2.38+, macOS, Windows and release builds behave as before.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `e91104ef8ff5` (contains `a99696f0cce6`), 2026-12-13.
- Reported: issue #5544 (Devin, 2026-12-12): `cargo test --locked -p goat2-host --test ssh_connect_ws` on Ubuntu 22.04.5
  fails with rust-lld `undefined symbol: __isoc23_strtol` and `basic_string::_M_replace_cold`.
- Observed: the archive ort-sys 2.0.0-rc.15 downloads for x86_64-unknown-linux-gnu (dist `ms@1.31.0`) has 32 undefined
  references to `__isoc23_strto{l,ll,ll_l,ul,ull,ull_l}` (glibc 2.38) and to `basic_string<char|wchar_t>::_M_replace_cold`
  (GCC 13 libstdc++) (`nm -u libonnxruntime.a`). Ubuntu 22.04 has glibc 2.35 and GLIBCXX_3.4.30.
- Observed: the aarch64-unknown-linux-gnu archive of the same dist (SHA-256 matches ort-sys's `dist.tsv` pin) has the
  same undefined `__isoc23_strto*` and `_M_replace_cold` references (`readelf -Ws`), so the 2.38 floor holds for the
  native aarch64 builds the check also covers.
- Observed (RED, real Ubuntu 22.04.5 userland: official ubuntu-base 22.04.5 tarball, SHA-256 checked, glibc 2.35,
  GCC 11.4; pinned Rust 1.95; separate target dir): at `e91104ef8ff5`,
  `cargo test --locked --no-run -j 8 -p goat2-host --test ssh_connect_ws` compiled 293 crates and exited 101 with 13
  rust-lld `undefined symbol` errors (`__isoc23_strtol`, `__isoc23_strtoll`, `__isoc23_strtoull`, both `_M_replace_cold`).
- Observed (behavioural RED, same userland, `e91104ef8ff5`): `cargo check --locked -p goat2-memory --features
  semantic-onnx` exits 0 without a word, although no link of that configuration can succeed there.
- Inferred from code: `crates/goat2-host/Cargo.toml` turns on `semantic-onnx` by default; `crates/goat2-memory/Cargo.toml`
  enables ort `download-binaries` and adds `ort/load-dynamic` only for `semantic-onnx-dynamic`; ort-sys's build script
  (2.0.0-rc.15 `build/main.rs`, `build/vars.rs`, `build/download/mod.rs`) skips the download for `DOCS_RS`,
  `disable-linking` (load-dynamic), a set `ORT_LIB_PATH`/`ORT_LIB_LOCATION`, or a first-set
  `CARGO_NET_OFFLINE`/`ORT_SKIP_DOWNLOAD`/`ORT_OFFLINE` equal to `1`/`true`. The release workflows and
  `scripts/build-goat2-server-archive.sh` build Linux and Windows with `semantic-onnx-dynamic` and ship Microsoft's
  ONNX Runtime 1.31.1 (`scripts/release/release-types.ts` `GOAT2_ORT_NUGET_PIN`), whose `libonnxruntime.so` needs at
  most GLIBC_2.28 (observed with `readelf -V`).
- GOAT 1: this repository has no GOAT 1 source tree (only v1 protocol fixtures), so the comparison is NOT VERIFIED.

## Decisions
- Coordinator (origin thread, 2026-12-13), Option A: keep goat2-host's static default where it links; stop the build
  early with a clear message on glibc < 2.38; unit tests; document the old-glibc workflow; no new ci.yml job. Rejected:
  making Linux source builds dynamic by default (goat2-memory's real-inference tests would then need a runtime
  library on every Linux runner and machine).
- Detection: `gnu_get_libc_version()` through FFI in `crates/goat2-memory/build.rs` (no process start, spawn ratchets);
  strict `major.minor[.patch]` parse; unknown or malformed versions pass through to the linker.
- Gate (`crates/goat2-memory/src/static_ort_glibc.rs`): `semantic-onnx` on, `semantic-onnx-dynamic` off, target
  linux-gnu, `HOST == TARGET`, none of ort-sys's own skip conditions, host glibc known and < 2.38. The six non-Cargo
  variables get `rerun-if-env-changed`; a unit test proves every non-Cargo variable read is in that list.
- Emission: `cargo::error=`, one directive per line (Cargo 1.95 prints `error: goat2-memory@0.0.0: <line>` and fails).
  Trade-off: `cargo check`, Clippy and rust-analyzer of goat2-host on glibc < 2.38 now need the same feature (they
  passed before because they do not link); README, CONTRIBUTING and the build-and-test guide say so.
- Layout: the pure decision is `src/static_ort_glibc.rs`, included by build.rs with `#[path]` and compiled into the
  library only under `cfg(test)`. A `build/` folder was planned first, but the root `.gitignore` ignores every `build/`.
- Drift guard: a unit test pins `ort` and `ort-sys` 2.0.0-rc.15 in `Cargo.lock`; a bump fails it with the command to
  re-measure the archive's glibc floor.
- Limits (written in the module doc): the host glibc stands in for the link sysroot, so same-triple builds against
  another sysroot are judged by the host; glibc 2.38 does not prove GCC 13's libstdc++; ort-sys features unified from
  elsewhere (`pkg-config`) are invisible to goat2-memory's build script.
- Reviews: architect (gpt-6.1-terra xhigh) proposal D1-D7 and a reflection (MISALIGNED, 1 P1 + 4 P2, all folded in);
  A-Gate (gpt-6.1-terra xhigh) round 1 FAIL (1 P1, 3 P2, 1 P3) and round 2 FAIL (1 mechanical P1), both resolved before
  Build. C-Gate on `37ff5c22eb`: grok-4.7 xhigh PASS and claude-opus-5-5 xhigh PASS, no P0/P1. Fixed forward in
  `6b670097f7`: the `bekko_rss` remedy names goat2-host-memory's own `semantic-onnx` as well (grok P2; checked with
  `cargo check -p goat2-host-memory --example bekko_rss --features semantic-onnx,goat2-memory/semantic-onnx-dynamic`);
  `rerun-if-env-changed` only on static builds (opus P3); "Linux and Windows releases" in goat2-host's comment (opus P3).
  Rebutted: grok P3 said cargo-zigbuild's `<triple>.2.28` never reaches the check; cargo-zigbuild strips the suffix
  before Cargo runs (the release workflow builds `--target "${RUST_TARGET}.2.28"` and reads `target/$RUST_TARGET/release`),
  so `TARGET` equals `HOST`; the module doc now says so. Kept: the build.rs env/FFI/print wiring has no automated test
  (opus P2); the Ubuntu 22.04 runs below are its proof, and a fixture-crate harness is a possible follow-up.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_issue5544_static_ort_glibc` | issue #5544 lane | build-script diagnostic, tests, docs | `830c364a3946` (code), `37ff5c22eb23` (devlog), `6b670097f7` (review fixes), devlog update on top (2026-12-13) |

## Verification Proofs
Ubuntu 24.04 lane machine (glibc 2.39), commit `830c364a3946`:
- Tests first: `cargo test --locked -p goat2-memory --lib static_ort_glibc` before the decision code existed -> exit 101,
  41 unresolved-item errors (compile-level RED). After: exit 0, 13 passed.
- `cargo test --locked -p goat2-memory --features semantic-onnx` -> exit 0, 182 passed (static ONNX Runtime links and the 8
  real-inference `onnx_backend` tests pass: the check does not fire on 2.39). Without features: 169 passed.
- `cargo clippy --locked -p goat2-memory --all-targets -- -D warnings` with no features, `--features semantic-onnx` and
  `--features semantic-onnx-dynamic` -> exit 0 each. `cargo check --locked -p goat2-host --all-targets` -> exit 0.
  `cargo fmt --all -- --check` -> exit 0.
Ubuntu 22.04.5 userland (glibc 2.35), commit `830c364a3946`, same target dir as the RED runs:
- `cargo test --locked --no-run -j 8 -p goat2-host --test ssh_connect_ws` -> exit 101 in seconds with five
  `error: goat2-memory@0.0.0:` lines naming `--features goat2-host/semantic-onnx-dynamic`; no linker-origin line
  (`rust-lld: error:`, `error: linking with`, `collect2:`), goat2-host never compiled.
- `cargo check --locked -p goat2-memory --features semantic-onnx`: exit 101 with the diagnostic; with `ORT_SKIP_DOWNLOAD=1`
  exit 0 without it; unset again exit 101 with it (a cached failure does not stick); `--features semantic-onnx-dynamic`
  exit 0.
- `ORT_DYLIB_PATH=<Microsoft ONNX Runtime 1.31.1 libonnxruntime.so from scripts/release/fetch-server-runtime.ts>
  cargo test --locked -p goat2-memory --features semantic-onnx-dynamic onnx_backend` -> exit 0, 13 passed, the 8
  real-inference tests included.
- `cargo test --locked --no-run -j 8 -p goat2-host --features goat2-host/semantic-onnx-dynamic` -> exit 0: all 148 goat2-host
  test and bin executables compile and link (the error message's command, minus running them).
- `cargo test --locked -p goat2-host --test ssh_connect_ws --features goat2-host/semantic-onnx-dynamic` -> exit 0, 1 passed.
- The issue's audited command with the feature and `--no-fail-fast` (`tailnet_peers_ws`, `code_join_magicdns_ws`,
  `ssh_connect_ws`, `remote_projects_mcp_apps`, `remote_ui_thread_start`, `phone_ws`): 56 passed, 1 failed. The failure,
  `phone_ws::phone_workspace_rebind_requires_known_sibling`, is "cannot list repository worktrees": Ubuntu 22.04's git
  2.34.1 rejects `git worktree list --porcelain -z` (exit 129; `-z` arrived in git 2.36), which
  `crates/goat2-host-worktree/src/worktree/inventory_core.rs` runs. Not ONNX-related (see Open Gaps). The first run also
  hit "Too many open files": the sandbox's soft descriptor limit was 1024 against the host's 1048576; matching the host
  made `remote_ui_thread_start` pass 24/24.
Repository gates on the branch: `python3 scripts/check-layers.py --manifests` (ok, 61 crates),
`node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), `pnpm check:ratchets` (exit 0).
After the review fixes, commit `6b670097f7`: the 13 unit tests, Clippy `-D warnings` in all three feature sets and
`cargo fmt --check` pass on Ubuntu 24.04; on the Ubuntu 22.04.5 userland the default command again stops with five
diagnostic lines and no linker-origin line, and the goat2-memory check cycle again gives 101 / 0 (ORT_SKIP_DOWNLOAD=1) /
101 / 0 (dynamic).
NOT RUN: a macOS or Windows build of the changed build script (none here; those hosts take the non-glibc branch, which
the unit tests cover through the build facts). NOT RUN: the whole goat2-host suite on Ubuntu 22.04 (the six audited
targets above ran). NOT RUN: Debian 12 or aarch64 Ubuntu 22.04 (same check, glibc 2.36 / native aarch64 covered by unit
tests only).

## Open Gaps
1. Ubuntu 22.04's git 2.34 has no `git worktree list -z`, so goat2-host's worktree inventory fails there
   (`phone_workspace_rebind_requires_known_sibling` above). Separate from #5544; needs its own issue and a decision on
   the supported git floor.
2. Scripts that run cargo for goat2-host themselves with its default features (`scripts/mesh-start.sh`,
   `scripts/mesh-30.sh`, `scripts/device-real-e2e.sh`, `scripts/part1-demo.sh`, `scripts/lane-merge.sh`,
   `scripts/ci-rust-tests.sh`) stop with the new message on glibc < 2.38; documented, unchanged under Option A.
3. `cargo check`, Clippy and rust-analyzer of goat2-host on glibc < 2.38 now need the dynamic feature (they passed
   before because they do not link); documented in README, CONTRIBUTING and the build-and-test guide.
4. When ort is bumped, `glibc_floor_was_measured_for_the_locked_ort` fails on purpose: re-measure the new archive's
   glibc floor and update `STATIC_ORT_MIN_GLIBC`.

# Build and test

## Dev builds stay small

- The workspace dev profile builds without debug info (no `.dSYM` on macOS). Do not add `RUSTFLAGS` or profile
  overrides that bring it back; for one run with file:line backtraces use
  `CARGO_PROFILE_DEV_DEBUG=line-tables-only cargo test -p <crate>`, then `cargo clean -p <crate>`.
- Each worktree keeps its own `target/`; never set a shared `CARGO_TARGET_DIR`. Incremental compilation stays off.
- One pnpm store per machine; install with pnpm only, never with npm, in this repo.
- Scratch output goes to `~/.cache/goat2/scratch/<task>/`, overwritten per run, never `mktemp` build folders.
- Run `scripts/disk-preflight.sh` before `cargo test --workspace`, a release build, `pnpm install`, the dev-app build
  or Playwright; on exit 1 stop and report the free space.

## What to run for a change

| Change | Run |
|---|---|
| docs or skills only | `pnpm check:ratchets` |
| web flat (lift stays in apps/web/src) | `node apps/web/scripts/check-web-flat.mjs`, `node --test apps/web/scripts/check-web-flat.test.mjs` |
| TypeScript | `pnpm -r typecheck`, `pnpm check:ratchets`, the touched package's tests (`pnpm --filter <pkg> test`) |
| UI | the TypeScript row, `pnpm check:i18n`, and a render checked against the [design system](design-system.md) |
| one Rust crate | `cargo fmt --check`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo test -p <crate>` |
| a `goat2-host-*` crate | the above plus `cargo test -p goat2-host` (it re-exports them) and `cargo check --workspace --all-targets --locked` |
| contracts | `cargo test -p goat2-contracts`, regenerate `packages/contracts-rs`, `pnpm -r typecheck` |
| `pen/` (protocol contract, test vectors, installers) | `cargo test -p goat2-pen-proto -p goat2-pen-net -p goat2-mesh`, `node --test scripts/release/pen-install-trust.test.ts` |

The landing gate inside `scripts/lane-merge.sh` uses the same scope; it lands and pushes, so it is not a local check (see [landing](landing.md)).

## Checking web UI in GOAT's browser

A GOAT tab reaches the fake host's hook states through `?fake=<scene>&demo=<presets>` and watches a Playwright spec
through `pnpm --filter @goat2/web e2e:ui <spec>`; the CLI spec run stays the gate. `node scripts/goat-browser-e2e.ts` runs the
light/dark x desktop/mobile matrix over the demo scenes (or `--base-url` a scratch host) and writes `verdict.json` plus
screenshots for PR evidence; `--goat-cell` prints the same matrix for `goat_screen_run` (`tab.emulate`/`network`/`analyze`). Presets and ports:
[apps/web/README.md](../../../../apps/web/README.md#checking-the-demo-host-in-goats-browser).

## Tests that start a child process

A test that starts a fake child and then bounds it with a deadline must first wait (bounded) for the child to prove
it started (pid file, ready line), and only then arm the deadline. Never read a child's output after a fixed sleep.
Prove a new test of this kind with 50 runs under CPU load (`RUST_TEST_THREADS=4` plus busy loops) on an idle lane
machine, never on the owner's daily machine.

A test that spawns a host, fake host or helper builds the child environment with `cleanHostTestEnv(overrides)` (TS)
or `goat2_engine_api::process::scrub_host_runtime_env` (Rust), never `{ ...process.env }`.

## Platform notes

- Linux release binaries link against glibc 2.28: never call a newer glibc symbol directly (for example use
  `libc::syscall(libc::SYS_gettid)`, not `libc::gettid()`).
- Linux source builds on glibc older than 2.38 (Ubuntu 22.04, Debian 12): the prebuilt static ONNX Runtime behind
  goat2-host's default `semantic-onnx` needs glibc 2.38 and GCC 13's libstdc++, so goat2-memory's build script stops
  the build with a `cargo::error` (goat-si/goat#5544). Add `--features goat2-host/semantic-onnx-dynamic` to every
  cargo command that builds goat2-host (`check`, `clippy` and rust-analyzer's `cargo.features` too); other packages
  that turn on `semantic-onnx` add `goat2-memory/semantic-onnx-dynamic` to the features they pass (goat2-host-memory's
  `bekko_rss`: `--features semantic-onnx,goat2-memory/semantic-onnx-dynamic`); tests that run ONNX
  inference then need `ORT_DYLIB_PATH` set to the pinned 1.31.1 `libonnxruntime.so` (README "Build & test"). Scripts
  that run cargo for goat2-host themselves with its default features (`scripts/mesh-start.sh`, `scripts/mesh-30.sh`,
  `scripts/device-real-e2e.sh`, `scripts/part1-demo.sh`, `scripts/lane-merge.sh`, `scripts/ci-rust-tests.sh`) stop
  the same way there: run them on glibc 2.38 or newer.
- macOS: tests that compare paths canonicalize both sides; a home or data folder can be a symlink onto another volume.
- iOS and Android: drive devices through GOAT Phone Use, reuse `GOAT Dev iPhone` / `GOAT Dev iPad` / `goat-dev`, and
  shut everything down at the end (`AGENTS.md` section 8).
  Pair them to an isolated seeded GOAT Dev host with `node scripts/mobile-paired-e2e.ts --platform ios|android`
  ([test-goat-mobile](../../test-goat-mobile/SKILL.md)); `node --test scripts/mobile-paired-e2e.test.ts` and
  `--platform none` check the harness itself.

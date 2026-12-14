# Stage 1 engine startup and mobile release checks

## Scope and decisions

Base `f9f9aaaad904` matched the clean checkout and freshly fetched `origin/goat2`.
The release freeze leaves merging, opt-in labels and simulator evidence outside this branch.

- `fac9432976` caches successful versions for capped Claude launches and direct OpenCode CLI selection. The cache discriminates launch context without retaining raw environment values and checks executable identity again before returning. GOAT 1 at `916b5ccc1b2`, `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2214`, rereads the version to handle upgrades. Authentication, catalog, external server and initialization probes remain live.
- `fac9432976` overlaps one Codex app-server launch with session preparation at `crates/goat2-host-core/src/core/actor/permit.rs:819`. The trigger is the admitted first input of a fresh user thread. An empty composer starts nothing. The engine sends no protocol data until the normal start. A claim checks the thread, generation, hooks, executable and launch. Drop or a three-second deadline reaps the unclaimed process. There is no refill timer.
- `f102924b92` moves Z1 into `crates/goat2-client-ffi/src/zstd_bridge.rs`. The scaffold depends on this implementation. The registered Expo module is GoatPenRs on both platforms. The direct adapter uses a matching grant, and the Rust ingress is available to Stage 4. At the base, `apps/mobile/modules/goat-pen/go/socket.go:458` refuses Z1 before Expo receives bytes, including a direct Pen route. The coordinator assigned production Pen activation to Stage 4. No changes to the Go reader.
- `cc69d6faa1` requires matching libraries, bindings, dictionary and source stamps for distribution. App-level Xcode and Gradle checks also run when Debug prebuild excluded the module. Regenerate older native projects to install these checks.

## Observed checks

- The Claude launch regression counted two version processes before the fix. The fixed test counted one across two starts and two after a timestamp change. OpenCode ran three probes before the fix and two after a failure and retry. The prewarm integration test failed without the new factory hook. Focused Codex tests then passed, including real process-group removal after a ready signal and virtual expiry.
- `cargo test --locked -p goat2-client-ffi -p goat2-pen-rs` passed, including deterministic synchronous Swift and Kotlin binding generation. Before the change bindgen lacked the Z1 offer export. A local WebSocket fixture called the built Linux UniFFI library and decoded the same 8,425 bytes from raw Z1 (81 bytes), dictionary Z1 (74 bytes) and plain JSON. This does not measure device performance.
- `pnpm --filter @goat/mobile test --maxWorkers=6 link-state.test.ts penSocket.binary.test.ts directWsZstd.test.ts withGoatPenRs.test.mjs withAndroidSelfUpdate.test.mjs linking.test.ts client-core.test.ts` passed 141 tests with one macOS-only skip. Three new release tests failed before strict mode was wired. The release CLI exited 2 on both missing platforms even with the flag set to zero. Debug defaulted to auto.
- `node --test scripts/mobile-testflight.test.ts` passed 41 tests. `pnpm typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` and touched-crate Clippy with `--all-targets -- -D warnings` passed. Final aggregate results and review belong to the exact-head handoff.
- NOT RUN: Release Hermes simulator and screenshot on Linux. The assigned simulator lane must provide this evidence before merge.
- NOT RUN: native distribution builds and a live Pen Z1 session. The current Pen transport cannot carry that session.

## Review correction

Astra flagged launcher indirection at `2a8674ef85`. A new Claude test reproduced an unchanged
script launching a downgraded CLI with Agent still enabled. Executable detection now excludes
scripts and unknown formats. The new downgrade test passes, including the explicit Agent denial.
The OpenCode scripted-selector test also observes a downstream generation change. Native launch
caching and mid-probe rejection still pass. A native executable that delegates internally cannot
be distinguished from the CLI by file metadata alone.

The first aggregate run passed 2,333 Rust tests with 10 existing live or environment-specific
ignores. The Codex expiry and adoption tests each passed 50 runs under CPU load. A second run
of the eight-crate Windows GNU all-target check passed with the wrapper change. The Expo Xcode
template retained one leading check after two generations and the extracted shell parsed.

## Mobile thread audit

At `14fef4e7cf`, all eight touched crates passed the locked test run (2,335 passed, 10 existing
ignores). The wider mobile suite flagged the four new Expo entries in the freeze guard. The
direct adapter now bounds request ids and wire bytes before a synchronous native call. The guard
records the execution thread and bounded work for both platforms. The focused suite including
the freeze guard passed 145 tests with one macOS-only skip.

# PR #6838 Rebase onto `origin/goat2` — Mobile Root Paging, Priority Rescue, Cross-Machine Launcher Counts & `#6830` Native iOS Alignment

- **Branch**: `fix/mobile-root-paging-and-launcher-counts`
- **Base (`origin/goat2`)**: `6db8cf3491bfdf08685ea629f5b4380f61df451e` (includes `#6830`..`#6850`: Native iOS TestFlight wave `#6830`, Native Android Beta wave `#6833`, Full CI fixes `#6837`, streaming finish `#6839`, dream tests `#6840`, agent-iphone alpha.21 `#6841`, host-ports `#6842`, RPC reaper `#6843`, CI compression `#6845`/`#6848`/`#6849`, regex linearity PRs `#6805`/`#6808`/`#6809`, live-visual iframe `#6850`)
- **Pre-rebase PR tip**: `12e4555be88bfd7efea8522c008aedefbdff5b3e` (based on `c198f3fec`)
- **Rebased commits (all DCO-signed `JUN <jun@lidgeai.com>`)**:
  1. `25ec092d3` — `fix(mobile,host): isolate top-level roots, rescue priority/ancestors, and fix cross-machine launcher & show-more counts`
  2. `b89815e24` — `fix(mobile,host,ios): address independent review P0/P1/P2 findings across host, cache, RN, and native iOS`
  3. `b3783780a` — `fix(mobile,host,ios): align PR #6838 with #6830 Swift seams, freeze guard, and ratchets`
  4. This devlog commit

## 1. 4-Layer Vertical Wiring Table (P-Phase)

| Layer | Owned Files & Wiring | Verification |
|---|---|---|
| **Core** | `goat2-client-cache` (SQLite v2→v3 partial indexes, materialized `shell_launcher_counts`/`shell_project_counts`, `get_shell_cards`), `goat2-client-core` (`CardIndexes`), `goat2-client-ffi` (UniFFI), `goat2-host-ws` (`project_pages.rs` split into `project_pages_cross.rs`/`project_pages_hidden.rs`/`project_pages_terminal.rs`, `cards_remote.rs` child release/promotion) | `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, `cargo test` (`2,242` passed, `0` failed) |
| **Contracts** | `goat2-contracts` (`launch_pages/2`, `crossMachineLaunchChildren`, `omittedCount`), `packages/contracts-rs` schemas & generated TS, `@goat2/client`, `@goat2/client-runtime` | `goat2-contracts` tests + `@goat2/client` (`280/280`, `2,662` tests) + `@goat2/client-runtime` (`427/427`, `5,173` tests) |
| **UI / Bridges** | `apps/mobile` (`rustShellQueries.ts` split into `rustShellQuerySummary.ts`/`rustShellLiveSync.ts`, `threadListV2.ts` split into `threadListV2Actions.ts`/`threadListV2LaunchFold.ts`, `lib/fleetMachineKey.ts`, Expo Swift/Kotlin `getShellCards` + `freezeGuard.test.ts`), `apps/mobile-ios` (`LiveGoatCoreClient*`, `ThreadListPartition.swift`, `ThreadListPager.swift`, `LaunchFoldModels.swift`, `PreviewThreadListActions.swift`) | `@goat/mobile` typecheck + `1,265/1,265` test files (`12,525` passed, `2` skipped) + Swift seam audit + `#6849` fast static check |
| **Defaults / Gates / Devlog** | `launch_pages/2` backward-compatible with `launch_pages/1`, `ThreadSearchQuery.rootOnly` defaults `false`, `pnpm check:ratchets` (0 regressions, 0 unwired seams), `check-discipline` (0 findings), this devlog | Fresh ratchets, discipline, Neon C-Gate review `PASS (0 P0, 0 P1)` |

## 2. Conflict Resolutions & `#6830` Semantic Alignment (A/B-Phase)

1. **Textual conflict (`apps/mobile-ios/Sources/Protocols/LiveGoatCoreClientFrames.swift:519-539`)**: Merged `#6830`'s `forkedFromObj` lineage extraction with PR #6838's `launchedByVia`/`launchedByEnvironmentID` and guarded both `"subagent"` and `"fork"` fallbacks on non-empty `parentThreadID != nil` / `forkedFromThreadID != nil` (preserving `parent` → `forkedFrom` → `launchedBy` precedence).
2. **`#6830` Swift split alignment (caught by independent Neon Swift seam audit)**:
   - `apps/mobile-ios/Sources/Protocols/LiveGoatCoreClientFrames+ThreadList.swift`: forwarded `launchedByVia` and `launchedByEnvironmentID` in `backPatchProviderDrivers` and `markCardLocallyRead`.
   - `apps/mobile-ios/Sources/Features/Threads/ThreadListPartition.swift`: aligned `viewScoped` with `#6830`'s `ThreadProjectOption.noProjectKey` (`isScratchProject`) and `(life.isWaiting && thread.status == .ready)` active-work predicate.
   - `apps/mobile-ios/Sources/Protocols/LiveGoatCoreClientProjections.swift`: aligned cold-start `extractShellCardLineage` with `#6830`'s `kind == "bot"` rule and `forkedFrom` extraction.
   - `apps/mobile-ios/Sources/Protocols/LiveGoatCoreClient.swift`: filtered `frames.liveThreads(environmentID: nil)` by `summary.machineID == machineFilter` so relayed fleet peer cards work accurately in single-machine `searchThreads`.
   - `apps/mobile-ios/Sources/Features/Threads/PreviewThreadListActions.swift`: preserved all 8 lineage fields in `ThreadSummary.withNothingUnseen`.
3. **Freeze Guard & Ratchet Compliance (zero ceiling raises)**:
   - Registered `goat-pen-rs/android` and `goat-pen-rs/ios` `async-own-queue getShellCards` entries in `apps/mobile/src/freezeGuard.test.ts`.
   - Moved `threadMachineKey` to `apps/mobile/src/lib/fleetMachineKey.ts` (re-exported by `apps/mobile/src/features/fleet/threadMachine.ts`) and imported it from `../../lib/fleetMachineKey` in `threadListV2LaunchFold.ts` (`frontend-layer-violations: 0 / 0`).
   - Split `crates/goat2-host-ws/src/ws/project_pages.rs` (`1,743` → `995` lines) into `project_pages_cross.rs`, `project_pages_hidden.rs`, and `project_pages_terminal.rs` (`rust-file-lines-over-1000: 134 / 134`).
   - Split `apps/mobile/src/features/threads/threadListV2.ts` (`1,040` → `910` lines) into `threadListV2Actions.ts`, and `apps/mobile/src/state/rustShellQueries.ts` (`1,510` → `853` lines) into `rustShellQuerySummary.ts` + `rustShellLiveSync.ts` (`mobile-file-lines-over-1000: 26 / 26`).

## 3. Fresh Verification Results (C-Phase, on `b3783780a` over `origin/goat2 = 6db8cf349`)

- `cargo fmt --check`: **PASS**
- `CARGO_BUILD_JOBS=2 TMPDIR=/tmp cargo clippy --locked -p goat2-contracts -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi -p goat2-host-ws --all-targets -- -D warnings`: **PASS** (0 warnings)
- `umask 077 && TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-contracts -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi -p goat2-host-ws`: **PASS** (`2,242 passed, 0 failed, 1 ignored`)
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client test`: **PASS** (`280/280` test files, `2,662 passed`)
- `pnpm --filter @goat2/client-runtime typecheck && pnpm --filter @goat2/client-runtime test`: **PASS** (`427/427` test files, `5,173 passed`)
- `pnpm --filter @goat/mobile typecheck && pnpm --filter @goat/mobile test`: **PASS** (`1,264/1,265` in parallel run + `src/hermesRuntimeSafety.test.ts` `5/5` standalone = `1,265/1,265` test files, `12,525 passed`, `2 skipped`, `0 failed`)
- `pnpm check:ratchets`: **PASS** (`host-core-src-lines: 91459 / 91495`, `rust-file-lines-over-1000: 134 / 134`, `mobile-file-lines-over-1000: 26 / 26`, `frontend-layer-violations: 0 / 0`, `audit-unwired-seams`: 0 regressions, `check:regex-linear`: PASS against `6db8cf3491b`)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (`0 finding(s)`)
- Native iOS fast static check (`#6849`) & `git diff --check origin/goat2..HEAD`: **PASS** (`xcstrings=378`)
- Independent Neon C-Gate review (`invoke_subagent`): **`VERDICT: PASS (0 P0, 0 P1)`**

## 4. `NOT RUN:` Items

- `NOT RUN: apps/mobile-ios` macOS `swift build --build-tests -Xswiftc -warnings-as-errors` / `swift test` and iOS Simulator screenshots (Linux host without Xcode; coordinator/native lane on macOS will run and attach screenshots).
- `NOT RUN: apps/mobile` / `native/android` Kotlin/Gradle device compilation and Android runtime smoke (Linux scratch clone without Android SDK/emulator).

# P1 quick-win batch 1 (#6583, #6594, #6752, #6753)

## Goal and baseline

Base: `origin/goat2` at `29c157bf3f1c64081eb0536d65432ff00ae585b1` on branch `fix/p1-batch-grok-video-tab-focus-pen-pairing-strict-guards`.

Fixes four P1 issues with fail-first regression tests and full `$cxc-loop` P→A→B→C→D discipline:
- `#6583` (`c6e48cdc8b`): Grok CLI Video model discovery, primary `Error:` extraction, and confined `<grok_home>/sessions` video collection.
- `#6594` (`204b82d041`): Focus bot chat composer after opening a new tab via the `+` button.
- `#6752` (`ee478374de`, C4): Noise-authenticated `POST /api/pen/pair/cancel` on host, atomic approve/cancel race handling (with fail-toward-revoking rollback and replacement restore), bounded poll hold (`x-goat-pair-hold-ms`), and cancel-before-close across Rust transport, RN, native iOS, and native Android.
- `#6753` (`424bac0aea`): Render mobile `Settings > Agent behavior > Strict input guards` read-only (`On`/`Off`/`Mixed`) with host desktop app guidance, matching `PhoneFramePolicy::LocalUiOnly`.
- C-Gate review fixes (`7bdfea33f2`): Resolved all Round 1 (2 P0, 6 P1, 4 P2, 3 Nit) and Round 2 (1 P1) findings from the independent Neon C-Gate reviewer; Round 3 confirmed **0 P0 / 0 P1 / 0 P2 / 0 Nit**.

## Design decisions & 4-layer vertical wiring

- **#6583 (Media Gen / Grok CLI)**: Replaced hardcoded `-m auto` in both `grok_cli_video.rs` and `grok_cli.rs` with `grok_launch::resolve_model` (queries `grok models`, prefers `auto` only if listed, else `(default)`, else first valid slug, else omits `-m`). Added `grok_launch::extract_primary_error_snippet` (redacts secrets first, prefers last `Error:`/`Fatal:` line over leading `warning:` lines). Confined `<grok_home>/sessions` collection checks `is_non_symlink_dir` on root and every directory segment before `canonicalize`/`read_dir`, isolates scans to `session_id` when known, and reads via `read_confined_file_under_root` + `sniff_video_mime`.
- **#6594 (Web / BotChatTabs)**: After `bot_chat_tab` (`op: "open"`) succeeds and remembers the new tab, schedules a `requestAnimationFrame` focus onto `[data-bot-chat-column] [data-goat2-composer-editor="true"]` (or `[data-testid="composer-editor"]`), guarded against stealing focus from outside `[data-bot-chat-column]` or after a tab/bot switch. Zero new `useEffect` hooks.
- **#6752 (Host Mesh/WS + Mobile Transport + RN/iOS/Android)**:
  - Host `phone_pairing.rs` binds `ConnState` (`Idle | Started { pairing_id, decided } | Cancelled`) to each Pen `ServicePairing` Noise stream, mounts `POST /api/pen/pair/cancel` behind `pairing_origin_middleware`, and clamps optional `x-goat-pair-hold-ms` to `100ms..=25s` so cancel never stalls 25 s behind an in-flight poll.
  - Host `phones.rs` serializes `cancel_pairing(pairing_id, noise_pub)` with `answer()` under `self.change`, tracks `in_flight_answer` + `cancelled_by_phone` + `accepted_by_pairing` (including `replaced` phones), fails toward revoking on `save()` failure (matching `Phones::remove`, journaling room revocations, tombstoning offline trust, cleaning `sign_key_binds`), and restores any replaced phone if a replacement approval is cancelled.
  - `ServicePair::request` bounds both `self.conn.lock()` and HTTP exchange by one `Instant::now() + timeout` deadline and sends `x-goat-pair-hold-ms: 2000` on `GET /api/pen/pair/result`.
  - RN (`pairingFlow.ts`, `penPairing.ts`), native iOS (`Core/RPC/LiveGoatCoreClient.swift`, `Core/RPC/LiveGoatCoreClient+MachinesAndPairing.swift`, `Core/Transport/LiveGoatCoreClientPairing.swift`, `Core/Transport/GoatCorePenPairingService.swift`), and native Android (`core/transport/LiveGoatCoreClientPairing.kt`) send `POST /api/pen/pair/cancel` before closing on cancel/supersede (off UI thread on iOS/Android), close post-200/pre-commit and post-commit cancel races atomically, and never cancel a committed 200 pairing.
- **#6753 (Mobile Settings)**: Replaced tappable `SettingsSwitchRow` for `cuaStrictInputGuards` in `SettingsServerControlsRouteScreen.tsx` with a read-only `ListRowLayout` (`On` / `Off` / `Mixed`) stating it is changed on the host desktop app, preserving `PhoneFramePolicy::LocalUiOnly`.

## Verification

- `cargo fmt --check`: PASS (0 diffs).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked -p goat2-host-media-gen -p goat2-host-mesh -p goat2-host-ws -p goat2-mobile-transport --all-targets -- -D warnings`: PASS (0 warnings).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-media-gen`: PASS (59 passed, 0 failed).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-mesh --lib phones::tests::`: PASS (38 passed, 0 failed).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ws --lib phone_pairing::tests::`: PASS (6 passed, 0 failed).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-host-ws --test route_wire_classification`: PASS (4 passed, 0 failed).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-mobile-transport --lib svc::pairing::tests::`: PASS (25 passed, 0 failed).
- `pnpm --filter @goat2/web exec vitest run src/bot-home/BotChatTabs.test.tsx src/bot-home/BotChatTabShortcuts.test.tsx`: PASS (2 files, 12 passed, 0 failed).
- `apps/mobile` (`Node 26.12.1`): `penPairing.test.ts` PASS (34/34); `SettingsServerControlsRouteScreen.test.tsx` PASS (13/13).
- `packages/pen-protocol`: `pnpm test` PASS (18 files, 466 passed, 0 failed).
- Typechecks: `@goat2/web typecheck` PASS, `@goat/mobile tsc --noEmit` PASS, `@goat2/pen-protocol tsc --noEmit` PASS.
- `pnpm check:ratchets`: PASS (`host-core-src-lines` = 91459 / 91495, `rust-file-lines-over-1000` = 134 / 134, unwired seams 0/0).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings).
- Independent Neon C-Gate Review (`invoke_subagent`, 3 rounds): PASS (0 P0 / 0 P1 / 0 P2 / 0 Nit).

## Open gaps

NOT RUN:
- Native iOS `swift test` (`M3IntiOSPairingSupersedeSecurityTests.swift`): Linux host (`swift` toolchain / Xcode unavailable).
- Native Android `./gradlew test` (`M3IntAndroidCutoverDialTest.kt`): Android SDK / Gradle offline cache not provisioned on this Linux host.
- `go test ./...` in `pen/`: `pen/` Go sources were not modified.
- Live `grok 1.0.116` binary execution and live desktop/mobile UI E2E against a paired phone (covered by deterministic offline mocks and unit/integration tests).

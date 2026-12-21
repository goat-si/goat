# Over-budget WS replay latest-first (`replayGap` / `historyBackfill`) & Hide notification previews

Two disjoint P1 reliability and privacy upgrades on `feat/ade-replay-gap-backfill-and-hide-notif-previews` (based on `origin/goat2` `a468adbc3d59c2c8c3e689b3cc3305157636627c`).

## 1. Over-budget WS replay latest-first (`replayGap`) & on-demand `historyBackfill`

### Problem
When a reconnecting client's missed log lines exceeded the replay event or byte budget (`REPLAY_MAX_EVENTS` / `REPLAY_MAX_BYTES`, or a tighter client `maxBytes` cap), the host ignored `budget.max_bytes` during cursor resume and emitted `thread_reset(too_far_behind)` without a structured omitted-range descriptor. Clients had to discard cached prefix lines and had no bounded range-backfill frame to recover older missed slices deterministically.

### Design & Implementation
- **Additive wire contracts (`crates/goat2-contracts`, `packages/contracts-rs`):**
  - Added `ReplayGap { fromSeq, toSeq, omittedCount, cursor }` with bidirectional safe-integer and invariant validation (`1 <= fromSeq <= toSeq`, `1 <= omittedCount <= toSeq - fromSeq + 1`, `cursor.seq == toSeq`) and forward-compatible unknown-field tolerance.
  - Added optional additive `replayGap?: ReplayGap` to `HostFrame::ThreadCaughtUp`.
  - Added optional additive `allowReplayGap?: boolean` to `ClientFrame::SubscribeThread`.
  - Added `ClientFrame::HistoryBackfill` (`reqId`, `threadId`, `machine?`, `fromSeq`, `beforeSeq`, `limit`, `maxBytes?`) and `HostFrame::HistoryBackfill` (`machine?`, `reqId`, `threadId`, `lines`, `hasMore`, `nextBeforeSeq?`), plus `history_backfill: OWNER` in `REMOTE_THREAD_OPS` and peer capability `ui_thread_history_backfill/1`.
- **Host WS replay & backfill (`crates/goat2-host-ws/src/ws/replay_gap.rs`, `replay.rs`, `connection/dispatch.rs`, `peer/thread.rs`, `remote_thread.rs`, `phone_policy.rs`, `client_compression.rs`):**
  - Extracted latest-first bounded scanning (`scan_latest_after_bounded`), `TooFarBehind` latest-budget trimming (`trim_to_latest_budget`), `TailBudget`, and bounded `[fromSeq, beforeSeq)` slicing (`local_history_backfill`) into sibling module `replay_gap.rs` (keeping `replay.rs` at 940 lines, under the 1000-line ratchet).
  - With `allowReplayGap: true` on non-branched cursor resumes, over-budget missed ranges immediately deliver the latest window fitting within `budget.max_bytes` (always admitting at least one newest line to prevent deadlocks) plus `replayGap` without sending `thread_reset`.
  - Legacy clients (absent/`false` `allowReplayGap`) preserve `thread_reset(too_far_behind)` semantics while also receiving the additive `replayGap` on linear resets.
- **Client runtime & shared store (`packages/goat2-client`, `packages/client-runtime`):**
  - Added `advanceReplayGap` (`threadSync.ts`), tracked `replayGap` and `backfillReqId` in `hostStore.ts`, and wired `applyHistoryBackfill` + `backfillGoat2ReplayGap` + `loadEarlierGoat2ThreadHistory` (with automatic `read_page` fallback for older hosts returning `bad_frame` or `remote_outdated`) in `threadProjection.ts` and `threadMethod.ts`.

## 2. Hide notification previews privacy setting

### Problem
Outbound phone alerts (`HostFrame::PhoneAlert.preview`) and desktop/web notification banners included sensitive message or approval summary snippets by default with no opt-in redaction setting.

### Design & Implementation
- **Settings & access classification (`crates/goat2-contracts`, `crates/goat2-host-ports`, `packages/contracts`):**
  - Added `REDACTED_NOTIFICATION_PREVIEW = "New update from GOAT"` and opt-in `HostNotificationSettings.hide_previews: bool` (default `false`, omitted on wire when `false` for zero breaking fixture churn).
  - Updated `SETTINGS_SCHEMA` `"notifications"` entry (remains `person_only`, `readable_by_agent: false`, in `PERSON_ONLY_KEYS`), added `notifications` schema to `ServerSettings` / `ServerSettingsPatch` in `packages/contracts`, and classified `SETTINGS_ACCESS.notifications` as `person`.
- **Host push redaction (`crates/goat2-host-ports/src/push/preview.rs`, `doorbell.rs`):**
  - Added `redact_alert_preview(preview, hide_previews)` and re-read `gate.notification_settings().hide_previews` freshly right before `publish_alert` in both `admit()` and `fall_back_to_phone()` so sensitive snippets are replaced by `"New update from GOAT"` while preserving `thread_id`, `bot_id`, `request_id`, `event_id`, `kind`, and content-free push relay delivery.
- **Web coordinator & Settings UI (`packages/goat2-client`, `apps/web`):**
  - Redacted banner `body` to `REDACTED_NOTIFICATION_PREVIEW` in `apps/web/src/notifications/coordinator.ts` when `hidePreviews === true` while keeping `threadId` routing and click-to-open delivery intact.
  - Added the `Hide notification previews` switch row (`id="hide-notification-previews"`) in `apps/web/src/NotificationSettingsScreen.tsx` (`HostDeliverySection`) with 0 new `useEffect`s, 0 manual memos, 0 React Compiler bailouts, `recessed-precision-web-invariants` 0/0, and all 9 web i18n locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`) updated.

## Verification

- Independent Neon A-Gate audit (`REVISE` findings P0-1, P1-1..P1-4, and P2 guardrails incorporated prior to build).
- Independent Neon C-Gate diff & security audit: Round 1 `REVISE` (3 P1 + 3 P2 findings fixed in commit `57524344479563a83a3a9da765cbcc8228ad9d27`: base snapshot attachment on trimmed `TooFarBehind` resets, `hostStore.ts` `page` clearing `replayGap` + pausing live trim during `backfillReqId`, `mergeReplayGap` across consecutive same-epoch over-budget reconnects, non-advancing guard, and `(limit+1)` backfill page sizing) -> Round 2 **APPROVE** (P0: 0, P1: 0, P2: 0).
- Targeted Rust tests:
  - `cargo test --locked -p goat2-host-ws --lib replay_gap` (3 passed)
  - `cargo test --locked -p goat2-host-ws --lib too_far_behind_resets` (1 passed)
  - `cargo test --locked -p goat2-host-ws --lib fold_settled_turns_is_opt_in` (1 passed)
  - `cargo test --locked -p goat2-contracts --lib hide_previews` (1 passed)
  - `cargo test --locked -p goat2-contracts --lib replay_gap` (1 passed)
  - `cargo test --locked -p goat2-contracts --test generated` (7 passed)
  - `cargo test --locked -p goat2-host-ports --lib hide_previews` (1 passed)
  - `cargo test --locked -p goat2-host-ports --lib redact_alert_preview` (1 passed)
  - `cargo test --locked -p goat2-host-mcp-dispatch --lib settings_schema` (1 passed)
- Targeted JS/TS tests:
  - `packages/client-runtime`: `vp test run src/goat2/replayGapBackfill.test.ts` (3 passed)
  - `packages/goat2-client`: `vp test run src/threadSync.test.ts src/settings.test.ts src/quietHours.test.ts` (22 passed)
  - `packages/contracts`: `vp test run src/agentSurface/settingsAccess.test.ts` (11 passed)
  - `apps/web`: `pnpm --filter @goat2/web exec vitest run src/notificationSettings.test.tsx src/notifications/quietHoursCoordinator.test.ts` (19 passed)
- Static & hygiene gates:
  - `cargo fmt --check` (pass)
  - `cargo clippy --locked -p goat2-contracts -p goat2-host-ports -p goat2-host-ws -p goat2-host-cli -p goat2-client-ffi -p goat2-parity --all-targets -- -D warnings` (pass)
  - `pnpm --filter @goat2/{contracts,contracts-rs,client,client-runtime,web} typecheck` (pass)
  - `pnpm check:i18n` (9 locales, 0 missing keys, 0 problems)
  - `pnpm check:ratchets` (all ratchets pass, 0 ceiling raises; `recessed-precision-web-invariants` 0/0, `device-action-and-frame-parity` 0/0, `rust-file-lines-over-1000` 133/134)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings)
  - `crates/goat2-host/`: untouched (+0L)

NOT RUN: Whole-package 10k-test sweeps, desktop/mobile native builds, live multi-machine mesh E2E, full cross-platform CI.

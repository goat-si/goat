# 2026-12-18 — Bot Sprint W1-D: Webhook Presets, Controls, Capture Mode & Deliveries UI (`B-03` + `B-01/B-04` Web UI)

- **Lane:** W1-D (`feat/bot-sprint-w1-d-webhook-ui`)
- **Base commit:** `441e3b2f407aeee39322b0aab0322c057985158b` (`origin/goat2`)
- **Work class:** C3 (Web UI + host adapter + additive W1-A wire contract bridge + 9-locale i18n + visual proof)
- **Write scope:** `apps/web/src/settings/routines/**`, `apps/web/src/settings/RoutinesSettingsPage.tsx`, `apps/web/src/settings/RoutinesSettingsPage.test.tsx`, `apps/web/src/i18n/translations/*/settings.routines.json`, `docs/design/devlog/2026-12-18-bot-sprint-w1-d-webhook-ui.md`
- **Explicitly untouched:** Rust crates (`crates/**`), `packages/goat2-client/src/shared/scheduledTaskWebhook.ts` (conflict-free merge after W1-A), `ActiveWaitsPanel`, `GateScriptSection`, `TeamRoutinesPanel` (W1-E).

## P — Plan & Architecture

1. **Unhide Webhooks:** Add `"webhook"` to `CREATABLE_SCHEDULE_TYPES` in `apps/web/src/settings/routines/globalSettings.ts` and update `globalSettings.test.ts`.
2. **Webhook Preset Catalog & Filter Helpers (`webhookPresets.ts`):**
   - Six jargon-light 1-click presets: `Simple URL`, `Bearer Token`, `GitHub`, `Slack`, `Standard Webhooks / Svix`, `Custom HMAC`.
   - 5-operator JSON-Path filter builder (`equals`, `notEquals`, `startsWith`, `in`, `exists`) + `event_type` shortcut (`body.event_type`), importing base filter types from `@goat2/client/scheduled-task-webhook` without editing that file.
   - Additive W1-A compatibility parsers for `list_webhook_deliveries`, `test_webhook_task`, `replay_webhook_delivery`, `rotate_webhook_secret`, `capture_mode` / `captureMode`, `StandardWebhooksSvix`, and `BearerOrPathSecret`.
3. **Create Flow (`RoutineCreatePanel.tsx` + `WebhookPresetPicker.tsx` + `WebhookFilterBuilder.tsx`):**
   - Neutral Recessed Precision preset tiles (`INV-01..INV-10`, `1.75px` monochrome SVG icons, zero side stripes, zero emoji).
   - Progressive disclosure for `Custom HMAC` header/prefix/encoding fields.
   - Inline 5-operator filter builder with 1-click `event_type` shortcut and client-side validation preserving user input on failure.
4. **Routine Card Controls & Drawer (`RoutineRowCard.tsx` + `WebhookRoutinePanel.tsx` + `WebhookDeliveriesDrawer.tsx`):**
   - 1-click copy for Webhook URL, masked Secret, and `Authorization: Bearer` header.
   - Rotate Secret action with inline confirmation and busy guard.
   - Capture Mode (0-LLM) toggle (`role="switch"`) and verified sample payload preview (`--surface-code-well`).
   - 1-click Test Event button with inline verification feedback.
   - Recent Deliveries drawer showing status (`✓`/`✗` SVG), reason, timestamp (`tabular-nums`), expandable payload preview, and 1-click Replay.
5. **Delegation Plan (A/B/C):**
   - Slice 1 (`xai/grok-4.7`, `high`/`default`): `globalSettings.ts`, `globalSettings.test.ts`, `webhookPresets.ts`, `webhookPresets.test.ts`.
   - Slice 2 (`kimi/k3.1-pro`, `high`): `WebhookIcons.tsx`, `WebhookDeliveriesDrawer.tsx`.
   - Coordinator integration: `types.ts`, `hostAdapter.ts`, `useRoutinesController.ts`, `copy.ts`, 9-locale `settings.routines.json`, `WebhookPresetPicker.tsx`, `WebhookFilterBuilder.tsx`, `WebhookRoutinePanel.tsx`, `RoutineCreatePanel.tsx`, `RoutineRowCard.tsx`, `RoutinesSettingsPage.tsx`, `routines.css`, comprehensive tests, and live rendered screenshots.
   - Independent C-Gate (`gpt-6.3-astra`, `high`/`default`): full review via `task.create(role: "review")` + `continueFrom` until 0 P0/P1 findings.

## Progress Log

- **2026-12-18 (Setup):** Cloned fresh `origin/goat2` (`441e3b2f407a`) on internal SSD scratch checkout (avoiding unmounted/stalled external volumes). Baseline routines Vitest suites pass (`34/34` tests in 3 files).
- **2026-12-18 (Delegation):**
  - Slice 1 (`xai/grok-4.7`, `high`/`default`) landed `0b771fea6`: unhid `"webhook"` in `globalSettings.ts`, implemented 6 presets + 5-operator filter parser + `event_type` shortcut + secret masking + W1-A camelCase/snake_case wire parsers in `webhookPresets.ts` (`40/40` tests passing).
  - Slice 2 (`kimi/k3.1-pro`, `high`) landed `95f002224`: unified `1.75px` monochrome SVG `WebhookIcons.tsx` and accessible `WebhookDeliveriesDrawer.tsx`.
- **2026-12-18 (Integration & Visual Proof):**
  - Wired `types.ts`, `hostAdapter.ts`, `useRoutinesController.ts`, `copy.ts`, all 9 locale `settings.routines.json` files (92 new webhook keys each), `WebhookPresetPicker.tsx`, `WebhookFilterBuilder.tsx`, `WebhookRoutinePanel.tsx`, `RoutineCreatePanel.tsx`, `RoutineRowCard.tsx`, `RoutinesSettingsPage.tsx`, and `routines.css`.
  - Fixed React Compiler `try/finally` bailouts (`0` bailouts across all 6 touched JSX components), CJK IME Enter guard (`goat2(ime-enter-guard)`), and functional state updaters in `WebhookFilterBuilder.tsx` (red → green on batched filter adds).
  - Captured and inspected real Chromium Light & Dark screenshots (`webhook-create-presets-light.png`, `webhook-card-capture-light.png`, `webhook-deliveries-drawer-dark.png`); refined preset grid to balanced 3×2 layout (`minmax(240px, 1fr)`) and removed orphan wrap on Capture Mode hint.
  - Targeted routines Vitest suite: `8/8` files, `83/83` tests green.
- **2026-12-18 (Astra 6.3 C-Gate Round 1 → Fixes):**
  - Astra 6.3 (`gpt-6.3-astra`, `high`/`default`) returned `CHANGES_REQUIRED` on `b454f4ce7` with 0 P0, 6 P1, 3 P2, 2 P3 findings.
  - Fixed all 6 P1 + 3 P2 + 2 P3 findings:
    - P1-1: Added `maskWebhookUrl` so private path/query tokens are masked in DOM while 1-click Copy copies the raw URL; removed HMAC-to-Bearer credential fallback so `Copy Bearer header` requires an actual bearer credential.
    - P1-2: Failed closed on empty/unconfirmed `rotate_webhook_secret` replies; cleared obsolete `secret`/`bearerToken` on rotation before applying new credentials.
    - P1-3: Preserved `maxDeliveryAgeMinutes`, `dedupe`, `allowChecksWithoutPullRequest`, `signature.required`, `signature.secretRef`, and `timestampHeader` losslessly in `parseSchedule`/`toWireSchedule` (fixing Slack `timestampHeader` on create too); failed closed on unconfirmed `captureMode` responses.
    - P1-4: Extended controller refresh predicate to poll while any webhook routine has `captureMode === true` so external 0-LLM captured samples arrive on an idle page.
    - P1-5: Added controller-level `inFlightWebhookRef` mutex map surviving card unmount/remount so deferred test/replay/rotate/capture mutations cannot double-fire.
    - P1-6: Separated delivery verification from outcome (`signatureVerified: false` always fails even with `accepted`) and failed test event results whenever `delivery.ok === false` or `capturedSample.verified === false`.
    - P2/P3: Added monotonic delivery sequence guard against late list overwrites; handled `Escape` from trigger + single-shot drawer focus on open; preserved scalar filter whitespace matching GOAT 1 (`packages/contracts/src/scheduledTask.ts`); cleared copy timer on unmount via React 19 ref cleanup; replaced hardcoded fallback colors in `routines.css` with pure semantic tokens.
  - Split webhook host-adapter tests into `webhookHostAdapter.test.ts` (keeping `hostAdapter.test.ts` at 723 lines). Fresh routines Vitest suite: `9/9` files, `87/87` tests green; `0` i18n, `0` oxlint, `0` React Compiler bailouts.
- **2026-12-18 (Astra 6.3 C-Gate Round 2 → Fixes):**
  - Astra 6.3 Round 2 verified all 6 Round 1 P1 fixes pass in memory and returned `CHANGES_REQUIRED` with 0 P0, 3 P1 groups, 2 P2, 2 P3 findings.
  - Fixed all Round 2 findings:
    - P1-A: Typed `WebhookRoutineUi.test.tsx` mocks explicitly (`Promise<RoutinesMutationResult<...>>`) and reconciled `webhookSecretRotation` / `webhookSecret` parsing in `webhookPresets.ts` + `webhookHostAdapter.test.ts` so `CommandValue.secret` (`ManagedSecretEntry`) never collides; full non-incremental `apps/web` `tsc` green.
    - P1-B: Preserved newly rotated one-time copyable credentials in `useRoutinesController.ts` (`transientCredentialsRef`) across same-rotation Capture Mode polling refreshes, clearing immediately on URL/preview change, server secret replacement, deletion, or unmount.
    - P1-C: Inspected raw nested `delivery` / `capturedSample` objects for explicit failure/rejection flags (`ok: false`, `verified: false`, `signatureVerified: false`, failed/filtered status/outcome) BEFORE requiring display metadata in `parseWebhookTestEventPayload`.
    - P2/P3: Hardened `setWebhookCaptureMode` in `hostAdapter.ts` to reject mismatched/conflicting task IDs and propagate confirmed top-level `captureMode` onto parsed tasks; strengthened late-list DOM assertion in `WebhookRoutineUi.test.tsx`; guarded post-unmount clipboard timer creation with `mountedRef` + returned focus to trigger on drawer close; removed remaining inline hex/1px fallbacks in `WebhookRoutinePanel.tsx`.
  - Fresh routines Vitest suite: `10/10` files, `105/105` tests green; `pnpm check:ratchets` exit 0.
- **2026-12-18 (Astra 6.3 C-Gate Round 3 → Fixes):**
  - Astra 6.3 Round 3 (`443ec75d7`) verified all Round 2 fixes pass and returned `CHANGES_REQUIRED` with 0 P0, 2 P1 groups (`useRoutinesController.ts`), 3 P2, 1 P3 findings.
  - Fixed all Round 3 findings:
    - P1-1: Added `storeEpochRef`, `rotationGenerationRef`, and `isSameSession` (`latestStoreRef` / `latestHostClientRef`) in `useRoutinesController.ts`; scoped dedupe keys to `${epoch}:${key}` and cleared `inFlightWebhookRef` + `rotationGenerationRef` on store swap/unmount; immediately invalidated prior copyable `secret`/`bearerToken` while a second rotation is pending; compared `bearerToken` in `reconcileRoutineCredentials` so a server-replaced bearer clears cached credentials and old bearers can never resurface.
    - P1-2: Centralized `seedRoutineTransientCredentials` (called on `handleCreateRoutine` and `handleRotateWebhookSecret`) and `reconcileRoutineCredentials` (called on list loads, polling refreshes, `handleToggleCaptureMode`, `handleChangeBot`, `handleToggleEnabled`, and `handleRunNow`) so same-generation masked responses preserve one-time credentials.
    - P2: Rejected conflicting top-level `captureMode` vs nested `scheduledTask.captureMode` in `hostAdapter.ts`; applied `hasExplicitFailureSignal(raw)` at top level in `parseWebhookTestEventPayload` so `{ ok: true, outcome: "rejected_signature" }` fails closed; replaced per-payload `as unknown as CommandValue` casts in `webhookHostAdapter.test.ts` with an explicit typed `MockWireReply` helper documenting the W1-A wire contract.
    - P3: Removed remaining hardcoded hex color fallbacks and bare `1px` border literals across `WebhookRoutinePanel.tsx`, `WebhookDeliveriesDrawer.tsx`, `WebhookPresetPicker.tsx`, and `WebhookFilterBuilder.tsx`.
  - Fresh routines + inspector Vitest suite: `10/10` files, `107/107` tests green; `oxlint` 0 warnings/0 errors; React Compiler 0 bailouts.
- **2026-12-18 (Astra 6.3 C-Gate Round 4 → Fixes):**
  - Astra 6.3 Round 4 (`c486b3a93`) verified all Round 3 P1s pass and returned `CHANGES_REQUIRED` with 0 P0, 1 P1, 2 P2 findings (`useRoutinesController.ts`).
  - Fixed Round 4 P1 + actionable P2:
    - P1: Guarded `handleToggleCaptureMode`, `handleChangeBot`, `handleToggleEnabled`, and `handleRunNow` against stale pre-rotation task snapshots using per-task `rotationGenerationRef` — when a rotation advances while an earlier mutation was in flight, only that operation's confirmed narrow fields (e.g., `captureMode`) are applied onto the current task without replacing the newer rotated URL/secret/bearer or clearing `transientCredentialsRef`.
    - P2: Added `rotatingTaskIdsRef` in `useRoutinesController.ts`; starting a rotation immediately clears `webhookUrl`, `secret`, and `bearerToken` (restoring `previousUrl` on failure or when the host keeps the same URL on success), and `reconcileRoutineList`/`reconcileRoutineCredentials` strip prior `webhookUrl`/`secret`/`bearerToken` on any poll that starts and finishes mid-rotation so prior path-secret URLs or bearers cannot re-enable.
  - Added regression test in `useRoutinesController.test.tsx` reproducing both delayed Capture OFF vs Rotate and mid-rotation polling.
- **2026-12-18 (Astra 6.3 C-Gate Round 5 → Fixes):**
  - Astra 6.3 Round 5 (`00ae6513d`) verified 20/24 overlapping permutations pass and returned `CHANGES_REQUIRED` with 0 P0, 1 P1, 2 P2 (`useRoutinesController.ts`).
  - Fixed Round 5 P1 + actionable P2:
    - P1: Captured `startedDuringRotation = rotatingTaskIdsRef.current.has(id)` at request start in `handleToggleCaptureMode`, `handleChangeBot`, `handleToggleEnabled`, and `handleRunNow` AND advanced `rotationGenerationRef` on BOTH rotation start and rotation completion (matching the double-bump invariant of `mutate`), covering all 24/24 overlapping request/response orderings.
    - P2: Validated `isSameSession` + `rotationGenerationRef` BEFORE deleting `rotatingTaskIdsRef` on both success and catch paths so a stale store A rotation settling after swapping to store B can never remove store B's active rotation marker.
  - Added regression test in `useRoutinesController.test.tsx` covering reverse overlapping order (Rotate starts → Capture OFF starts → Rotate finishes → Capture OFF finishes) and cross-store pending rotation marker isolation.
- **2026-12-18 (BOT-VERIFIER-ASTRA Findings on PR #6343 → Fixes):**
  - Fixed all 5 concrete verifier items with regression tests:
    1. Per-task `taskMutationGenRef` + `taskInFlightCountRef` (`beginTaskMutation`/`endTaskMutation`) in `useRoutinesController.ts` across ALL task mutations (`handleChangeBot`, `handleToggleEnabled`, `handleRunNow`, `handleRotateWebhookSecret`, `handleToggleCaptureMode`, `handleSendWebhookTestEvent`) so an older overlapping owner/task snapshot can never flip a confirmed `captureMode: false` back to `true`.
    2. Added `parseWebhookReplayPayload` in `webhookPresets.ts`, wired fail-closed replay validation in `hostAdapter.ts`, and added defense-in-depth failed-delivery rejection in `WebhookRoutinePanel.tsx` so rejected/unconfirmed replays never display `"Delivery queued for replay."`.
    3. Added `hasMismatchedWebhookTaskId` in `webhookPresets.ts` and rejected top-level or nested cross-task `scheduledTaskId` mismatches in `hostAdapter.ts` (`rotateWebhookSecret` & `replayWebhookDelivery`).
    4. Added `readStrictBoolean` fail-closed alias precedence in `webhookPresets.ts` so conflicting flags like `{ ok: true, verified: true, signatureVerified: false }` always fail closed across test events, deliveries, replays, and captured samples.
    5. Updated `apps/web/src/CardPreviews.browser.test.tsx` (`bounds webhook metadata`) to preserve URL masking and assert masked URL rendering + zero raw token leak + zero horizontal overflow.
- **2026-12-18 (Stacked Directly on W1-A `#6383` `bot-sprint/w1-a-webhooks` @ `609bd0f3b1`):**
  - Merged `origin/bot-sprint/w1-a-webhooks` cleanly into `feat/bot-sprint-w1-d-webhook-ui` (0 merge conflicts).
  - Removed `sendWebhookExtensionCommand` (`as unknown as CommandBody`) and `as unknown as ScheduledTaskSchedule` casts in `hostAdapter.ts`; extracted pure codec helpers into `webhookHostCodec.ts` to keep every file well under the 1000-line ratchet.
  - Wired 100% against real W1-A `CommandBody` / `CommandValue` / `ScheduledTaskView` / `ScheduledTaskWebhookDelivery` contracts:
    - `rotate_webhook_token` returning `scheduledTask` (`webhookAuth` + `webhookPath` URL token extraction for `url_token` mode only, never for HMAC modes).
    - `update_scheduled_task` with strict `deny_unknown_fields` `ScheduledTaskSchedule` (`signature.scheme`: `"hmac" | "github" | "slack" | "standard_webhooks"`, write-only `captureMode`, no unknown top-level fields).
    - `list_webhook_deliveries` (`{ scheduledTaskId }` without `limit` wire field; reads `webhookDeliveries` + cross-task `taskId` guard + client-side slice).
    - `test_webhook_task` & `replay_webhook_delivery` reading `webhookDeliveryId` + follow-up `list_webhook_deliveries({ scheduledTaskId, deliveryId })` detail lookup (with `x-goat-replay-of` header support and fail-closed verification/outcome checks).
  - Hardened `parseWebhookReplayPayload` in `webhookPresets.ts` to reject explicit negative acknowledgments (`queued: false` / `accepted: false` / `replayed: false`) fail-closed even when nested delivery or `ok: true` is present.
  - Replaced `MockWireReply` / `Record<string, unknown>` casts in `webhookHostAdapter.test.ts` with real `@goat2/contracts-rs` `CommandValue` / `CommandBody` types verified by `tsc`.
- **2026-12-18 (BOT-VERIFIER-ASTRA Real Rust/Web P1 Integration Fixes — 4 items):**
  1. **Signed Preset Create Secret (`RoutineCreatePanel.tsx`, `WebhookPresetPicker.tsx`, `webhookHostCodec.ts`):** Added write-only password input + random generator (`whsec_<base64>` for Standard Webhooks / Svix, `whsec_<hex>` for HMAC) + draft copy button whenever a signed preset is selected; validates non-empty and Svix base64 before submit, sends `schedule.signature.secret`, and clears input immediately on submit/preset switch.
  2. **Token Rotation vs Signing Secret Replacement (`WebhookRoutinePanel.tsx`, `hostAdapter.ts`, `webhookControllerActions.ts`):** Separated Token/Bearer modes (`Rotate token` → `rotate_webhook_token`) from signed HMAC modes (`Replace signing secret` → write-only `update_scheduled_task` with `schedule.signature.secret`, omitting `captureMode` to avoid clobbering concurrent capture disarms, never calling `rotate_webhook_token`). Added 23 i18n keys across all 9 locales.
  3. **Negative Ack Precedence & Exact Delivery Detail Match (`webhookPresets.ts`, `hostAdapter.ts`):** Failed closed on `accepted: false`, `queued: false`, `replayed: false`, `ok: false` BEFORE detail lookup in `replayWebhookDelivery` & `sendWebhookTestEvent`, and removed the 1-element fallback in `fetchWebhookDeliveryDetail` to require exact `(taskId, deliveryId)` match.
  4. **Capture Sample & Drawer Payload Detail Hydration (`webhookControllerState.ts`, `useRoutinesController.ts`, `WebhookDeliveriesDrawer.tsx`, `WebhookRoutinePanel.tsx`):** Hydrates `captured` delivery detail by exact `deliveryId` on armed → disarmed polling transitions and initial load (cached in `capturedSamplesRef`), and hydrates body-less list rows on demand when clicking "Show payload" in the Recent Deliveries drawer. Added end-to-end W1-A wire integration suite in `WebhookW1AIntegration.test.tsx`.
- **2026-12-18 (BOT-VERIFIER-ASTRA Re-Audit Final 3 Fixes + Refreshed PR Screenshots):**
  1. **No `Math.random` Secret Fallback (`webhookHostCodec.ts`, `RoutineCreatePanel.tsx`, `WebhookRoutinePanel.tsx`, `copy.ts`, 9 locales):** `generateWebhookSigningSecret` returns `null` (fail closed) whenever `globalThis.crypto?.getRandomValues` is missing or throws; both create and replace-signing-secret buttons surface a localized error (`settings.routines.webhook.generateSecretUnavailable`) while manual secret entry remains fully functional.
  2. **Clear Secret on Any Preset Change (`RoutineCreatePanel.tsx`, `WebhookPresetPicker.tsx`):** Switching presets (`nextPreset !== webhookPreset`), including signed → signed transitions (e.g. GitHub → Slack → Standard Webhooks), clears the draft signing secret unconditionally.
  3. **Generation + `deliveryId` Capture Hydration Dedupe (`useRoutinesController.ts`, `webhookControllerState.ts`):** Tracks per-task monotonic hydration generation (`captureHydrationGenRef`) and per-delivery in-flight detail promises (`${effectEpoch}:${taskId}:${deliveryId}` in `inFlightCaptureDetailRef`) so armed → disarmed transitions immediately invalidate slower prior detail fetches, never suppress a newer `deliveryId`, and drop stale responses on settle. Added mounted regression tests for all 3 items in `WebhookW1AIntegration.test.tsx`.
- **2026-12-18 (BOT-VERIFIER-ASTRA W1-A Owner-Request Alignment + Latest W1-A `326f1cbcd` Sync):**
  - Merged latest `origin/bot-sprint/w1-a-webhooks` (`326f1cbcd`, 0 conflicts).
  - Separated owner-initiated delivery source (`whtest-` / `whreplay-`, matching W1-A `webhook_model.rs:150-159` & `runner/webhook.rs:69` where `signature_verified: false` is intentional) from external sender verification:
    - Owner deliveries judge outcome by `outcome` / `firingAccepted` / explicit negative acks (`ok`/`accepted`/`queued`/`replayed === false`), display honest `"Owner test"` / `"Owner replay"` badges (and `"Test event queued from host (owner request; sender signature not checked)."`), and preserve captured owner samples (`"Captured sample payload"` + `"Owner test"` badge) without ever claiming `"Verified"`.
    - External (`whdel-...`) deliveries with `signatureVerified: false`, refused firings, failure outcomes, and all explicit negative acks remain strictly fail-closed.
    - Added 4 localized keys across all 9 locales and real-W1-A-shaped `whtest-` / `whreplay-` unit + mounted integration tests (`webhookPresets.test.ts`, `WebhookW1AIntegration.test.tsx`).

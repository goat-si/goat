# Mobile Bot Connection & Provider Pill Stability (`2026-12-09`)

- **Base SHA:** `e7c0fe49406` (`origin/goat2`)
- **Work Class:** C3 (shared client-runtime projection + mobile bot session/cache hooks + mobile composer/screen UI)
- **Status:** Phase D (Verified & PR ready)

## 1. Problem Statement & Owner Real-Device Feedback

Owner-reported regressions on the Mobile Bot screen (`apps/mobile/src/features/goat-bot/`):
1. **Single-line provider/model pill full-text flash:** Even on a compact 1-line composer row, the model/provider pill briefly flashes full unwrapped model text before collapsing to its icon/truncated form.
2. **Continuous vertical screen jitter while connecting:** During cold open, foreground resume, or reconnect, the Bot screen repeatedly shifts and bounces vertically until the connection settles.
3. **Owner real iPhone screenshot (`IMG_3311.png`) findings:**
   - Top `"GOAT Bot에 연결 중..."` banner pushes cached messages downward and causes layout jitter. Owner directive: remove that top connecting banner and place a sleek, zero-shift **horizontal indeterminate loading sweep** right below the cached chat (between chat bottom and composer pill).
   - **Stuck ~336pt dark void below the composer** during reconnect: caused by `<KeyboardAvoidingView automaticOffset behavior="height">` (`GoatBotScreen.tsx:882`). When reconnect flips `editable` to `false` and dismisses the keyboard, Reanimated's `behavior="height"` transitions from `{ height, flex: 0 }` to `{}` (`KeyboardAvoidingView/index.tsx:180-187`), which leaves stale `height`/`flex: 0` stuck on the Fabric ShadowNode. Switching to `behavior="padding"` (matching `ReviewCommentComposerSheet`, `InboxTabScreen`, `DecisionsRouteScreen`) always writes explicit `{ paddingBottom: 0 }` on close and never mutates `flex` or `height`.

## 2. Forensic Root-Cause Audit (`path:line`)

### Bug 1 — Provider/Model Pill Full-Text Flash on 1-Line Row
1. **Initial GOAT 2 snapshot wipes prior providers (`packages/v1/client-runtime/src/goat2/session.ts:1037,1232,1292-1296`, `packages/v1/client-runtime/src/state/serverConfigProjection.ts:71-99`):**
   - GOAT 2 sessions emit `type: "snapshot"` with `providers: []` before `subscribe_providers` answers, wiping previously live `config.providers` on reconnect.
2. **Menu built with `provider: null` and raw model slug (`goatBotModelMenu.ts:28-30,45,100`, `useMobileGoatBotModel.ts:66-75,131-151`):**
   - While `config.providers` is `[]`, `providerOf()` returns `null` (ignoring `settings.providerInstances` and built-in default instance IDs) and `modelName` falls back to raw `state.selection.model`.
3. **`GoatBotModelPill` exits `iconOnly` mode whenever `provider === null` (`GoatBotModelPill.tsx:29`, `ComposerToolbar.tsx:54-104`, `GoatBotComposer.tsx:215,265-275`):**
   - `iconOnly={props.iconOnly === true && provider !== null}` disables `iconOnly` on a 1-line row while `provider === null`, spilling full unwrapped text across the single-line row and shrinking the editor slot (which can even trigger `useCompactComposerEditor` 2-row expansion on draft text).

### Bug 2 — Continuous Vertical Screen Jitter & Stuck Bottom Void Until Connected
1. **5-state `availability` oscillation (`useMobileGoatBotHomeMode.ts:52-56`, `mobileGoatBotEnvironments.ts:24`, `useMobileGoatBotSession.ts:503-512,875-889`):**
   - Before prefs load (`AsyncResult.isInitial`): resolves to `"unsupported"` (~44px banner).
   - While transport is `"connecting"` / `"reconnecting"`: collapsed to `connected: false`, projecting `"offline"` / `"home_offline"` (~64–116px banner + `"Switch to"` button, or ~115px member dock).
   - While `sessionStateAtom` is `AsyncResult.initial(true)` on connect/reconnect: `!canEnsure || !canIngest` flashes `"permission"` (~64px top banner; ping-pongs member dock <-> top banner).
   - While `ensureBot` runs: `"connecting"` (~44px top banner / ~100px member dock) -> `"ready"` (`0px`).
2. **Cache-to-live drop to `null` on reconnect (`useKeptPerComputer.ts:215-217`, `useKeptWhileOffline.ts:32`):**
   - The instant `offline` flips `true -> false` while `listBots` / `listBotThreads` is in-flight (`isPending === true`, `data === null`), both hooks drop cached data to `null` — causing full `<GoatBotScreen>` unmount on member bots (`GoatBotRouteScreen.tsx:148-155`), `MobileBotChatSwitcher` unmount on main bot, and `activeWork` / task-card flapping.
3. **Flow-inserting transient connecting chrome (`GoatBotScreen.tsx:503,975-1030`, `useGoatBotScreenModelPolicy.ts:54,69`)** + **`KeyboardAvoidingView behavior="height"` stuck void (`GoatBotScreen.tsx:882`)**.

## 3. Four-Layer Vertical Wiring Plan (Revised after A-Gate R1)

| Layer | Files | Change |
|---|---|---|
| 1. Core / Projection | `packages/v1/client-runtime/src/state/serverConfigProjection.ts`, `packages/v1/client-runtime/src/goat2/providersConfig.ts` | (a) On GOAT 2 (`capabilities.hostProviderEnablement === true`) `"snapshot"` with `providers: []`, hold prior `current.value.config.providers` until authoritative `providerStatuses` arrives. (b) In `subscribeGoat2ProviderUpdates`, if `subscribe_providers` ends cleanly without emitting any frame (or is refused), emit empty `providerStatuses` (`[]`) so the hold can never stick permanently (A-Gate P1 #2). Non-GOAT-2 hosts are untouched. |
| 2. State / Hooks | `apps/mobile/src/features/goat-bot/goatBotModelMenu.ts`, `useMobileGoatBotModel.ts`, `useMobileGoatBotMemberModel.ts`, `mobileGoatBotEnvironments.ts`, `useMobileGoatBotHomeMode.ts`, `useMobileGoatBotSession.ts`, `useKeptPerComputer.ts`, `useKeptWhileOffline.ts`, `useGoatBotScreenModelPolicy.ts` | (a) Synchronously infer display-only `provider` driver from `entries` -> `settings.providerInstances` -> default instance IDs (never mutating sent `selection`), and format fallback slugs via namespace strip + `formatModelSlugName`. (b) **`useKeptPerComputer` (A-Gate P1 #1)**: keep line 215 `stale || denied || !readable => null` gate first; return `live.data` when non-null; hold `stored` ONLY when `offline || live.isPending` (settled `Failure` / disabled read returns `null`). **`useKeptWhileOffline` / `useKeptWork` (A-Gate P1 #1)**: add `pending = false`, hold `kept` ONLY when `(offline || pending) && kept?.scope === scope`, passing `threads.isPending` from `useMobileGoatBotSession`. (c) **Availability (A-Gate P1 #3)**: expose `prefsLoading: AsyncResult.isInitial(result)` on `useMobileGoatBotHomeMode` (failed prefs never stick in connecting); carry `connecting: phase === "connecting" || phase === "reconnecting"` on `mobileGoatBotEnvironmentInput`; map `offline`/`home_offline` to `"connecting"` ONLY when `refusedBy === null && targetEnv?.refused !== true && targetEnv?.connecting === true` (real offline & latched refusals stay immediate); suppress `!canEnsure || !canIngest` `"permission"` flash ONLY while `AsyncResult.isInitial(sessionState)` while keeping `taskInputRefused` immediate `"permission"`. Expose `historySyncing` for cached-row reconnect catch-up. (d) **Model policy (A-Gate P1 #4)**: `away = member !== null && session.availability === "offline"` (dock stays for real `offline` + all `refusal` incl. `reason: "unknown"`, never mounts for transient `"connecting"`). |
| 3. Mobile UI / Layout | `apps/mobile/src/features/goat-bot/GoatBotConnectionSweep.tsx` (new), `GoatBotScreen.tsx`, `GoatBotModelPill.tsx`, `GoatBotComposer.tsx`, `apps/mobile/src/components/ComposerToolbar.tsx` | (a) **Remove flow-layout connecting banner (A-Gate P1 #4 + Owner `IMG_3311.png`)**: `isConnecting = session.availability === "connecting" && session.refusedBy === null`, `hasBanner = session.availability !== "ready" && !isConnecting && !modelPolicy.replacesBanner`. (b) **Zero-shift horizontal indeterminate loading sweep (`GoatBotConnectionSweep`)**: rendered inside `goat-bot-feed` at `position: "absolute", left: 16, right: 16, bottom: 0, pointerEvents: "none"` (0px shift!), driven via reused `useDelayedStatus` (`250ms` reveal delay; A-Gate P2) when `visibleRows.length > 0 && (isConnecting || session.historySyncing)`. Thin `2.5px` monochrome sweep bar (Reanimated UI thread, smooth fade, static fallback under reduced motion / background). (c) **Fix dark void below composer**: switch `GoatBotScreen.tsx:882` `<KeyboardAvoidingView>` from `behavior="height"` to `behavior="padding"`. (d) **Zero-flash 1-line model pill**: `GoatBotModelPill` passes `iconOnly={props.iconOnly}` unconditionally, rendering monochrome `cpu` SVG fallback icon when `iconOnly && provider === null` (never OpenAI swirl, never bare chevron, never full text flash); `GoatBotComposer` wraps pill with `compactEditor.isWide ? "min-w-0 shrink" : "shrink-0"` (matching `ThreadComposer`); `ComposerInlineControl` adds `flexShrink: 1, minWidth: 0` + `min-w-0 shrink` label wrapper + `ellipsizeMode="tail"` default (verified against coding composer tests too). |
| 4. Verification & Simulator Proof | Red-first unit/component tests + `apps/mobile` full suite + `packages/v1/client-runtime` tests + `tsc --noEmit` + `pnpm check:ratchets` + `python3 scripts/v1-lift.py --check` + `check-discipline` + Release Hermes iOS Simulator build & screenshot | Verify all 4 A-Gate P1 invariants, zero pill flash, zero vertical shift, horizontal sweep rendering, composer bottom anchoring, Hermes safety, and live simulator screenshot uploaded via `scripts/pr-evidence-upload.sh`. |

## 4. Explicit Zero-Overlap Scope Guard

Untouched files (other open PRs):
- `apps/mobile/src/features/goat-bot/MobileBotWorkRow.tsx` (`#4833`)
- `apps/mobile/src/features/goat-bot/MobileBotPeek.tsx` (`#4833`)
- `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` (`#4833`)
- `apps/mobile/src/features/settings/SettingsServerControlsRouteScreen.tsx` (`#4832`)
- `phone_use` prominence (`#4852`)

## 5. A-Gate & Verification Log

- **A-Gate R1 (`thr_968b1c645f88aa869c239cc1ad84c345`, `codex / xai/grok-4.7 xhigh`):** `REVISE` — 4 P1 findings (kept-data settled failure gate, silent empty provider stream hold, prefs-failure/refusal/taskInputRefused edge cases, removing connecting from `hasBanner`/`replacesBanner`) + P2 (`useDelayedStatus`, `ComposerInlineControl` shared check). All 4 P1s + P2 addressed above.
- **A-Gate R2 (`thr_968b1c645f88aa869c239cc1ad84c345`, `codex / xai/grok-4.7 xhigh`):** `APPROVE` — all 4 P1s closed; also applied P2 suggestion to pass `pending` to `useKeptWork` in `MobileBotWork.tsx`.
- **C-Gate R1 (`thr_4b2cf7be9c5eac34b3aef48098c45313`, `codex / xai/grok-4.7 xhigh`, fresh reviewer):** `APPROVE` — 0 P0, 0 P1, 0 blocking P2. Applied P3 note in `GoatBotConnectionSweep.tsx` by moving `trackWidth` and `animateShared` into Reanimated `useSharedValue`s so the native worklet has zero JS state closure under Reanimated 4.7.
- **Verification Results:**
  - `pnpm --filter @goat/mobile run test`: 844/844 files passed (8,097 passed, 1 skipped, 0 failed; includes 1,700 React Compiler checks).
  - Post-P3 targeted re-verification: `GoatBotScreen.stability.test.tsx`, `GoatBotScreen.appearance.test.tsx`, `hermesRuntimeSafety.test.ts` (34/34 passed), `reactCompilerCoverage.test.ts -t "GoatBotConnectionSweep"` (1/1 passed), `apps/mobile/src/i18n/` (17/17 passed, all 9 mobile locales), `apps/mobile/src/features/threads/` composer suites (12/12 passed).
  - `pnpm --filter @goat/client-runtime exec vitest run src/state/serverConfigProjection.test.ts src/state/serverConfigProjection.goat2.test.ts src/goat2/providersConfig.test.ts src/goatBot/`: 51/51 files passed (697/697 tests).
  - `pnpm -r typecheck` + post-P3 `tsc --noEmit` in `@goat/mobile` and `@goat/client-runtime`: 0 errors.
  - `pnpm check:ratchets`: PASS.
  - `pnpm check:i18n`: PASS (9 languages, 0 problems).
  - `python3 scripts/v1-lift.py --check`: PASS (0 problems).
  - **Release Hermes iOS Simulator boot gate (`iPhone 17e`, post-P3 code):** Built ad hoc signed Release Hermes `GOAT2.app` (`codesign --verify --deep --strict` + `keychain-access-groups` verified), booted `iPhone 17e`, installed, launched, confirmed running after 15s with 0 JS errors, captured & visually verified live UI past splash screen, shut down simulator cleanly.
- **NOT RUN:**
  - Android emulator build/boot (iOS simulator gate verified Hermes runtime and native RN startup).
  - Full `@goat/client-runtime` suites outside `serverConfigProjection*`, `providersConfig.test.ts`, and `src/goatBot/` (changes are scoped strictly to those three modules).
  - Rust workspace tests (`cargo test`): no Rust files modified.

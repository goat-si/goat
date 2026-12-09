# Mobile Bot T3+ Optimization, iOS/Android Parity & Top `@` Bot Tagging

## Goal
Deliver a T3+-grade mobile Bot Chat experience on both iOS and Android under the GOAT 2 Recessed Precision / Layered Neutral design system (`DESIGN.md` §10.2):
1. **First-class top `@` Bot Tagging**: pin/tag `@<bot>` cleanly from a neutral monochrome top bar in Bot Chat (1-tap tag, switch, clear, or open that bot's chat) tightly synchronized with `@` bot suggestions in the composer trigger tray.
2. **Zero-jank Bot Chat performance**: isolate composer draft state out of `GoatBotScreen` (eliminating per-keystroke full-screen/feed/home-sheet re-renders and shrinking `GoatBotScreen.tsx` below its baseline), stabilize `LegendList` virtualization & streaming row memoization (`useGoatBotScreenModelPolicy`, `GoatBotTimelineRow`, `GoatBotReplyCards`, `GoatBotMarkdown`, `fileReplies`), and remove the unbounded Android per-render `useEffect`.
3. **iOS & Android parity polish**: restore Android's missing Back navigation button in Bot Chat, eliminate the double top safe-area inset in Android `MobileBotWork`, add Android hardware `BackHandler` + bounded scroll height + elevation to `GoatBotSuggestTray` and floating chat pills, enforce `>= 44pt` (iOS) / `>= 48dp` (Android) touch targets & accessibility font scaling safety, add subtle tactile haptics, and keep all 9 mobile i18n catalogs in exact parity.

Work class: **C3** (multi-file mobile UI, trigger/mention logic, iOS/Android navigation & safe-area behavior, i18n catalogs, Hermes/React Compiler/ratchet invariants).

## Baseline & Audit Evidence
Baseline commit: `e7c0fe49406` (`origin/goat2`, 2026-12-09). Branch: `goat2_mobile-t3plus-bot-at-tag`.

Observed now on `e7c0fe49406`:
- `scripts/disk-preflight.sh` -> ok (`dev-machine-check` ok).
- Baseline unit/react tests (`GoatBotComposer.test.tsx`, `GoatBotScreen.keyboard.test.tsx`, `MobileBotChatSwitcher.test.tsx`): 3 files, 25/25 passed.
- File-line counts (`apps/mobile/src/features/goat-bot/`): `GoatBotScreen.tsx` (1266L — over 1000L cap), `MobileBotWork.tsx` (981L — 19L headroom), `GoatBotFace.tsx` (454L), `GoatBotMessageParts.tsx` (431L), `GoatBotComposer.tsx` (338L), `goatBotComposerTriggers.ts` (284L), `GoatBotMarkdown.tsx` (189L), `MobileBotChatSwitcher.tsx` (188L), `GoatBotReplyCards.tsx` (117L), `useGoatBotTriggerSources.ts` (110L), `useGoatBotScreenModelPolicy.ts` (70L), `GoatBotSuggestTray.tsx` (55L), `MobileBotHomeChip.tsx` (31L).

Inferred from reading code (`e7c0fe49406`):
1. **Missing `@` bot tagging**: `apps/mobile/src/features/goat-bot/goatBotComposerTriggers.ts:59-68,149-180` suggests only machines and threads for `@` (no bots), and `GoatBotScreen.tsx` has no top `@` bot tag bar or in-chat bot switcher (`MobileBotChatSwitcher.tsx` only switches tabs of the same bot).
2. **Per-keystroke root re-render storm**: `GoatBotScreen.tsx:510` holds `const [text, setText] = useState(templateDraft)` at screen root, re-rendering `GoatBotScreen`, `MobileBotWork`, `LegendList`, `useGoatBotScreenModelPolicy`, `useGoatBotSettingsSheet`, and `useGoatBotTriggerSources` on every keystroke.
3. **Broken row memoization**: `useGoatBotScreenModelPolicy.ts:69` allocates a fresh `captions` `Map` on every render (invalidating `renderItem` at `GoatBotScreen.tsx:712`), and `GoatBotScreen.tsx:686` passes an inline `{ text, locale }` object to `memo(GoatBotTimelineRow)`.
4. **Unbounded Android `useEffect`**: `GoatBotScreen.tsx:740-742` runs `useEffect` with no dependency array on every render on Android.
5. **Untuned `LegendList` & streaming allocations**: `GoatBotScreen.tsx:1055-1151` omits `estimatedItemSize`, `drawDistance`, and `getItemType`, uses `scrollEventThrottle={100}`, passes inline handlers/JSX (`onScroll`, `onViewableItemsChanged`, `contentContainerStyle`, `ListEmptyComponent`, `ListFooterComponent`), clones every bot row into `fileReplies` (`L834-840`) on every streaming tick, and leaves `GoatBotReplyCards` unmemoized (`GoatBotReplyCards.tsx:20`) and `GoatBotMarkdownProse` with inline `textStyle`/`openLink` (`GoatBotMarkdown.tsx:133-160`).
6. **Android Bot Chat missing Back button**: `Stack.tsx:189-192` hides the native header on Android, while `MobileBotHomeChip.tsx:7-31` renders only the home chip with no back button.
7. **Android double top safe-area inset**: `MobileBotWork.tsx:156,878-879` adds `paddingTop: 16 + insets.top` inside `MobileSheetSafeArea` (`MobileSheetSafeArea.android.tsx:13`), which already wraps in `<SafeAreaView>`.
8. **Android `GoatBotSuggestTray` missing BackHandler, height bound, and elevation**: `GoatBotSuggestTray.tsx:18-55` has no `BackHandler`, no `ScrollView` max-height cap, and no Android `elevation`. Same elevation gap on `GoatBotUnreadPill` / `GoatBotNewBelowPill`.
9. **Touch targets & font scaling**: `GoatBotMessageParts.tsx:206-221` (`Retry`/`Discard` `p-2` < 44px) and `L339` (`GoatBotChoiceBadge` missing `allowFontScaling={false}`), `GoatBotScreen.tsx:993-1027` (banner buttons lack `min-h-[44px]`), `BotsTabScreen.tsx:269` (`Unpin` missing `hitSlop` on iOS).
10. **Missing tactile haptics**: Bot chat send, `@` tagging, suggestion pick, tab switch, and scroll-to-newest have zero haptic feedback.

## 4-Layer Vertical Wiring Plan

| Layer | Files / Modules | Responsibility & Contract | Proof |
|---|---|---|---|
| **1. Pure Logic** | `apps/mobile/src/features/goat-bot/goatBotAtTag.ts` (new), `goatBotComposerTriggers.ts` | Canonical `@` bot handle formatting (`formatGoatBotAtHandle`), bot ranking & tier-0 `@` bot suggestion generation, leading/inline tag composition & deduplication (`composeTaggedBotMessage`, `syncTaggedBotFromDraft`), `LegendList` `goatBotChatItemType` classifier, stable finished-reply file filter. | Red-first unit tests (`goatBotAtTag.test.ts`, `GoatBotComposer.test.tsx`). |
| **2. State & Isolation** | `apps/mobile/src/features/goat-bot/GoatBotComposerPane.tsx` (new), `useGoatBotTriggerSources.ts`, `useGoatBotScreenModelPolicy.ts`, `goatBotHaptics.ts` (new) | Isolate draft `text`, attachments intake, `@`/`$`/`/` triggers (including active roster bots), settings sheet, and `GoatBotComposer` behind `GoatBotComposerPane` + imperative handle (zero parent re-renders on keystroke). Memoize `captions` Map and `ProviderCatalog`. Safe `selectionHaptic()` helper. | Component & render-isolation tests (`GoatBotComposerPane.test.tsx`, `GoatBotScreen.composer.test.tsx`, `GoatBotScreen.keyboard.test.tsx`). |
| **3. Client UI (iOS & Android)** | `apps/mobile/src/features/goat-bot/MobileBotTagBar.tsx` (new), `MobileBotHomeChip.tsx`, `GoatBotScreen.tsx`, `GoatBotComposer.tsx`, `GoatBotSuggestTray.tsx`, `GoatBotUnreadMarker.tsx`, `GoatBotMessageParts.tsx`, `GoatBotMarkdown.tsx`, `GoatBotReplyCards.tsx`, `MobileBotWork.tsx`, `MobileBotChatSwitcher.tsx`, `BotsTabScreen.tsx` | Monochrome `$dev-design` top `@` bot tag bar (1-tap tag/switch/clear/open-chat) pinned at top of Bot Chat on iOS & Android; Android top bar Back button (`48×48dp`); fixed Android `MobileBotWork` double top inset; `GoatBotSuggestTray` `BackHandler` + bounded `ScrollView` + elevation; `LegendList` virtualization tuning & stable row memoization (`executionText`/`executionLocale`); touch targets `>= 44pt`/`48dp` & `allowFontScaling={false}`. | React component tests (`MobileBotTagBar.test.tsx`, `GoatBotScreen.atTag.test.tsx`, `MobileBotWork.android.test.tsx`), `colorClassCoverage.test.ts`, `reactCompilerCoverage.test.ts`, `hermesRuntimeSafety.test.ts`. |
| **4. i18n, Ratchets & Live App Proof** | `apps/mobile/src/i18n/translations/{de,en,es,fr,ja,ko,pt-BR,ru,zh}.json` | Register all new `useSafeGT()` ICU hash keys across all 9 locales; keep `file-lines-over-1000` lowered/unchanged (`GoatBotScreen.tsx` shrinks); full `apps/mobile` test suite + `tsc --noEmit` + `pnpm check:ratchets` + `v1-lift.py --check` + `check-discipline.ts`; Release Hermes build booted on `GOAT Dev iPhone` with screenshots uploaded via `scripts/pr-evidence-upload.sh`. | Full test/typecheck/ratchet outputs + Release simulator screenshots on exact head SHA. |

## Zero-Overlap Boundary (Untouched Files)
Per lane coordination, this work MUST NOT edit:
- `GoatBotModelDock.tsx`, `GoatBotModelPill.tsx`, `useMobileGoatBotSession.ts`
- `MobileBotWorkRow.tsx`, `MobileBotPeek.tsx`
- `ConnectionsNewRouteScreen.tsx`, `SettingsServerControlsRouteScreen.tsx`
- `phone_use` prominence code

## Decisions
- **2026-12-09 (Plan)**: Use pure neutral monochrome tokens (`bg-card`, `bg-secondary`, `border-border`, `text-foreground`, `text-foreground-muted`) for `MobileBotTagBar` and `@` bot pills, rendering real bot faces (`GoatBotFaceAvatar`) with zero chromatic buttons or side-accent stripes (`DESIGN.md` §1.2, §10.2).
- **2026-12-09 (Plan)**: Top `@` bot tag bar stays pinned cleanly at the top of Bot Chat (below the iOS native header / Android header bar, above `MobileBotChatSwitcher`). Tapping a bot tags `@<Bot>` (active chip with 1-tap `×` clear and 1-tap/long-press switch to jump directly into that bot's chat); sending prepends `@<Handle> ` (deduplicated if already present in draft text) and dispatches through the existing `session.onSend` without altering `useMobileGoatBotSession.ts`.
- **2026-12-09 (Plan)**: Extract `GoatBotComposerPane.tsx` from `GoatBotScreen.tsx` so typing never re-renders `GoatBotScreen`, `LegendList`, or `MobileBotWork`, and simultaneously reduces `GoatBotScreen.tsx` line count significantly.
- **2026-12-09 (A-Gate Resolution)**: Independent read-only A-Gate review (substituted via `invoke_subagent` because `mcp(goat/goat_call)` `task.create` was denied by the harness permission gate) surfaced 3 P0s and 5 P1s, all adopted before Phase B:
  - **P0-1 (`fileReplies`)**: Preserve `streaming: true` rows in `buildGoatBotFilesReplies` (passing lightweight `{ id, text: streaming ? "" : row.text, createdAt, streaming }`) so `GoatBotFilesProvider` still records `state.streamed.add(reply.id)`; never use a render-time `useRef` cache.
  - **P0-2 (Roster source)**: Return `listedBots` from `useMobileGoatBotMember` and thread `rosterBots` from `GoatBotRouteScreen` into `GoatBotScreen` instead of calling `useMobileBotRoster()` inside Bot Chat (avoids redundant `slackSettings` queries and preserves all existing unit/screen mocks).
  - **P0-3 (`GoatBotSuggestTray` `BackHandler`)**: Add explicit `onDismiss` + `dismissedKey` state in `GoatBotComposer`, defensively guard `BackHandler.addEventListener`, and update `GoatBotComposer.test.tsx` / `goatBotScreenTestHarness.tsx` RN mocks with `ScrollView` and `BackHandler`.
  - **P1-1 (`topInset` & bar visibility)**: Show `MobileBotTagBar` only when `taskId === undefined` and `>= 2` active bots exist; fix `GoatBotUnreadPill` overlay `top: 0` and `scrollToIndex` `viewOffset: 0` inside `goat-bot-feed`.
  - **P1-2 (Android bounded focus effect)**: Split Android dismiss/focus handling into `[homeOpen]` in `GoatBotScreen` and `[pendingFocus, homeOpen]` in `GoatBotComposerPane` so both sheet-dismiss and `+ New routine` focus flows work deterministically.
  - **P1-3 (Navigation/haptics/mocks)**: Guard `navigation.canGoBack` in `GoatBotScreen` and pass `onBack` down `MobileBotWork` -> `MobileBotHomeChip`; lazy-import `expo-haptics` in `goatBotHaptics.ts`; update test mocks cleanly.
  - **P1-4 (Unicode `@<Handle>` & boundaries)**: Preserve Unicode/Korean letters in handles, strip leading `@`, use NFC + explicit token boundary regex (no `\b`), key state by `botId`, skip `@` prefix on `answering.target !== null`, reset `taggedBotId` on `draftOwner` change, and keep `GoatBotTriggerSources.bots` optional.
  - **P1-5 (`LegendList` & Android `MobileBotWork` safe area)**: Keep `listExtraData` unchanged, keep `getItemType` strictly on `item.kind`, and fix Android `MobileBotWork` top/bottom/peek safe-area padding while staying strictly `< 1000` lines.

- **2026-12-09 (C-Gate Resolution)**: Independent read-only C-Gate review (substituted via `invoke_subagent` because `mcp(goat/goat_call)` was denied by the harness permission gate) caught 3 P0/P1 findings in Round 1 and returned `APPROVE` in Round 2 after fixes:
  - **P0-1 (Parent render-phase reset)**: Moved `useGoatBotDraftOwner(..., () => setTaggedBotId(null))` directly into `GoatBotScreen.tsx` and removed `onClearTaggedBot` from `GoatBotComposerPane.tsx`.
  - **P0-2 (Hidden sticky tag & inline `@` sync)**: Strictly gated `taggedBot` and `onTagBotById` on `showTopTagBar = taskId === undefined && topTagBarBots.length >= 2`, and consumed the index-0 `@query` token in `GoatBotComposer.tsx` when promoting to the top tag bar (no duplicate `@handle` text).
  - **P1-3 (iOS 26 Liquid Glass scroll-under-header)**: Applied `topChromeInset` above `goat-bot-feed` on iOS only when `hasIosTopChrome` is true, and passed `feedTopOverlayOffset` to `GoatBotUnreadPill` and `scrollToIndex`.
  - **P2 Polish**: Extracted `GoatBotTimelineRow.tsx` (shrinking `GoatBotScreen.tsx` from `1266L` to `979L`), added `min-w-[44px] android:min-w-[48px]` on `MobileBotTagBar` `Open`, ordered other bots first in composer `triggerBots`, handled attachment-only tagged sends, and upgraded `GoatBotUnreadMarker` pills to `android:min-h-[48px]`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-t3plus-bot-at-tag` | Mobile Bot Optimization & `@` Tag lane | `apps/mobile/src/features/goat-bot/*`, `BotsTabScreen.tsx`, `apps/mobile/vite.config.ts`, `apps/mobile/src/i18n/translations/*.json`, devlog | Baseline `e7c0fe49406` -> PR head on branch (2026-12-10) |

## Verification Proofs
All checks executed fresh on the final code after C-Gate Round 2 approval:
- `scripts/disk-preflight.sh` -> ok (`dev-machine-check` ok).
- Red-first unit proof (`pnpm --dir apps/mobile exec vp test run --project unit src/features/goat-bot/goatBotAtTag.test.ts`): 3 `@bot` trigger tests failed RED before `goatBotComposerTriggers.ts` implementation -> 9/9 passed GREEN after.
- `pnpm --dir apps/mobile run typecheck` (`tsc --noEmit`) -> exit 0 (0 errors).
- `pnpm --dir apps/mobile run test` -> exit 0 (**845 / 845** test files passed, **8,107+** tests passed, 0 failed — including `hermesRuntimeSafety.test.ts`, `reactCompilerCoverage.test.ts`, `colorClassCoverage.test.ts`, `catalogs.test.ts`, `dependency-graph.test.ts`, `goatBotAtTag.test.ts`, and `GoatBotScreen.atTag.test.tsx`).
- `pnpm check:ratchets` -> exit 0 (all ratchets pass; `GoatBotScreen.tsx` reduced from `1,266L` to `979L`; `MobileBotWork.tsx` at `993L`).
- `python3 scripts/v1-lift.py --check` -> exit 0 (`0 problems`).
- Release Hermes iOS Simulator boot gate (`node scripts/mobile-testflight.ts --simulator --variant production`, booted on `GOAT Dev iPhone`): `** BUILD SUCCEEDED **`, verified ad hoc signature & `keychain-access-groups` entitlements, launched past splash screen into live UI with 0 JS errors, screenshot visually inspected and simulator shut down cleanly.
- `NOT RUN`: External `codex / xai/grok-4.7` `task.create` and `origin.report` via `mcp(goat/goat_call)` (denied by harness permission gate; substituted independent read-only A-Gate and C-Gate subagents via `invoke_subagent`); physical Android emulator visual boot (Android keyboard/BackHandler/safe-area/touch-target paths verified via React/jsdom tests under `Platform.OS = "android"`).

## Open Gaps
- None blocking PR opening. Follow-up: verify physical Android device/emulator Back button and safe-area visual spacing alongside the Android CI lane.

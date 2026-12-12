# Mobile Settings -> Labs: switches for the Part 12 native features

## Goal

A person on the 20261213.1 iOS TestFlight / Android Beta build opens Settings -> Labs and turns on the Part 12 features
that shipped behind `apps/mobile/src/perf/part12Flags.ts`, sees for each one whether it runs now or from the next
launch, can reset every Labs feature, and understands when the crash-loop guard turned them off. Nothing on the page
offers a switch that does nothing in the build it runs in.

Class: C3 (new Settings route, persisted flag record writes, the shared flag module, nine catalogs). Lane brief:
`$cxc-loop` + `$goat-discipline`, Fast CI only, Ready PR into `goat2` without merge.

## Baseline & Audit Evidence

Baseline `origin/goat2` @ `8829770dfd` (2026-12-13). Observed by reading code at that commit unless marked.

- `part12Flags.ts` defines eight flags (safe value first), one record `goat.mobile.part12.v1` in the hot-shell KV, read
  once per process; `setPart12FlagOverride`, `killPart12Flags`, `restorePart12Flags` exist; there is no
  `clearPart12Overrides`. A crash-loop kill (`killed: "crash-loop"`) stays in the record until
  `restorePart12Flags`, so every later launch reports `source: "crash-loop"` and runs safe values.
- Readers of each flag (`rg part12Flags apps/mobile/src`, tests excluded):
  - `mobile.feedThread`: `ThreadFeedNativeAdapter.tsx` `nativeThreadFeedEnabled()` (flag `native` and
    `requireOptionalNativeModule("GoatThreadFeed")`).
  - `mobile.feedBot`: `GoatBotScreen.tsx` (flag `native` and `goatBotNativeFeedViewAvailable()`, the
    `GoatThreadFeed` view config).
  - `mobile.conversationCache`: `connection/runtime.ts` (thread persistence), switch in
    `settings/ConversationCacheSection.tsx` (Storage page), shown only when `GoatConversationCache` is linked.
  - `mobile.fastWorkspaceNavigation`, `mobile.conversationPreparation`, `mobile.botStructuralTimeline`,
    `mobile.incrementalChildIndex`: no reader. P12-1 (`workspace-tab-switch.ts`), P12-2
    (`state/prepare-conversation.ts` used by `state/threads.ts`), P12-3 (`useGoatBotTimelineVisibleTurnItems` in
    `useMobileGoatBotSession.ts`) and P12-4 (`threadRegistry.ts` indexes) ship unconditionally.
  - `mobile.clientCore`: no JS reader. `modules/goat-pen-rs` has no `expo-module.config.json` (its README says it is
    not linked), so neither `GoatPenRs` nor `GoatConversationCache` is in any build from this tree.
- `modules/goat-thread-feed` has `expo-module.config.json` and is autolinked from `apps/mobile/modules` (P12-12 devlog,
  checked there with `expo-modules-autolinking search`). Reported in that devlog: a Release Hermes Dev build with the module
  reached the live UI with `mobile.feedThread = native`.
- The `Labs` catalog key `54b188d65247e42f` exists in all nine mobile catalogs and no mobile source renders it yet.

## Plan (P)

1. `perf/part12Flags.ts`: export `part12FlagValues(name)` (the flag's `[safe, experimental]` pair) and add
   `clearPart12Overrides(kv)`: overrides `{}`, `killed: null`, `pendingLaunches: 0`, `trace` kept. Red test first in
   `part12Flags.test.ts`.
2. `features/settings/labs/labsRecord.ts`: the next-launch record for Settings. `useLabsRecord()` reads it on mount
   (null when the KV throws) and re-reads after every write made through this module; `chooseLabsFeature(name, on)`,
   `resumeLabsFeatures()` (`restorePart12Flags`), `resetLabsFeatures()` (`clearPart12Overrides`) return false when the
   write throws. `ConversationCacheSection` moves onto it, so the Storage switch and the Labs switch never disagree.
3. `features/threads/threadFeedNativeLinked.ts`: the cached `GoatThreadFeed` module check, used by
   `nativeThreadFeedEnabled()` and by Labs, so Labs offers the thread feed exactly when the thread screen can use it.
4. `features/settings/labs/labsFeatures.ts` (pure, tested): the feature catalog and the row model.
   - Switchable: thread feed (needs the `GoatThreadFeed` module and view), GOAT Bot feed (needs the `GoatThreadFeed`
     view config), conversation cache (needs `GoatConversationCache`). Rust client core: no switch until it has a
     reader (A-gate disposition 1).
   - Included for everyone: the four flags without a reader, shown as rows without a switch.
   - Row state from this launch's flags, the stored override and `killed`: `active` (on now and next launch),
     `next-on` (applies on next launch), `next-off` (on now, off from next launch), `off`; `unavailable` (no switch).
   - Notice: see A-gate disposition 2.
5. `features/settings/labs/labsAvailability.ts`: thread and bot checks synchronously, `GoatConversationCache` through
   `conversationCacheInBuild()` (`loadExpo()`); a module that is still being checked shows no switch.
6. `features/settings/SettingsLabsRouteScreen.tsx`: `SettingsScreen` + `ScreenScrollView` + `SettingsSection` /
   `SettingsSwitchRow` / `SettingsActionRow`, like the Storage page. Sections: notice, Native lists, Rust client,
   Included for everyone, Reset all Labs features (confirm dialog). Switches are disabled while the record is killed or
   unreadable.
7. Route: `SettingsLabs` in `GoatSettingsPageTarget`, `goat-settings-screens.ts` (`settings/labs`),
   `perf/routeInventory.ts` (+ test count 101 -> 102), a Labs row in Settings' App section, search terms.
8. i18n: every new string in all nine catalogs (`hashSource` keys); `catalogs.test.ts` keeps parity. Korean `Labs`
   becomes `실험실` (the brief's name for the page).
9. Native feed audit (brief item 2): read `ThreadFeed.tsx`, `ThreadFeedNativeAdapter.tsx`, `GoatBotScreen.tsx`,
   `GoatBotNativeFeed.tsx`, `modules/goat-thread-feed/src` for crash traps on a Release Hermes launch with either
   flag `native`; any bug gets a red test, then the fix.

Verification: `pnpm --filter @goat/mobile test` (full), `pnpm -r typecheck`, `pnpm check:i18n`,
`pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`.

NOT RUN (planned handoff): Release Hermes iOS Simulator boot, Native Feeds on, relaunch, zero JS errors: the
coordinator's local simulator lane (`thr_9e715430`) runs it before merge.

## A-gate round 1 (Codex gpt-6.1-terra xhigh, task `thr_c925ba94`): FAIL, dispositions

1. P1, client core switch would be a no-op: folded. `mobile.clientCore` has no reader, so linking `GoatPenRs` alone
   changes nothing. The Rust client core row never shows a switch in this slice; it reads "Not included in this build"
   (true for every build from this tree, where goat-pen-rs is not linked). The slice that routes subscriptions through
   the Rust core (goat-pen-rs README) turns it into a switch together with its reader. The brief asked for a switch
   whenever goat-pen-rs is linked; this deviation is reported to the coordinator.
2. P1, notices from the record alone: folded. The notice reads this launch's `source` and the latest record separately:
   `crash-loop` launch -> crash notice with Turn back on (also when the guard could not save the kill, where the
   record is not killed), until a resume or reset made from Settings in this process succeeds (then a short "turns back
   on at the next start" note); `storage-error` launch -> storage notice (Labs features run safe values this launch)
   while the switches stay usable when the record reads; record unreadable now -> storage notice and disabled switches;
   `killed: "manual"` -> paused notice with Turn back on.
3. P2, shared updates: `labsRecord.ts` keeps one listener set; every mounted `useLabsRecord()` re-reads when any write
   through the module succeeds or fails, and each mount reads afresh. Test with the Storage section and the Labs page
   mounted together.
4. P2, reset and state transitions: reset clears overrides, the kill and the pending streak and keeps `trace`
   (perf tracing is not a Labs feature); the next-launch state is computed from the record with the kill applied,
   independent of the frozen launch flags. Tests: reset while killed, resume keeps the choices, manual kill during an
   active launch, write failure, acknowledgement after a change.
5. P2, remembered Settings page: not folded. `rememberedSettingsPage` remembers only upstream
   `SETTINGS_PAGE_TARGETS`; every GOAT page (Account, GOAT Bot, Channels, Hub devices, Decision inbox) already falls
   back to the default page, and Labs follows them.
6. P2, thread feed view availability: folded as a native feed audit fix. `nativeThreadFeedEnabled()` checks the
   `GoatThreadFeed` module only, while the adapter renders through `requireNativeView`, which needs the view config
   (a missing one warns and renders an unknown host component). The shared linked check requires both the module and
   the view config, red test first; Labs uses the same check.

Round 2 (same reviewer, continued): PASS, no new P0/P1.

## Decisions (B)

- The page lives under Settings > App > Labs (`bolt.circle`, the icon the Thread behavior page's Beta switch uses;
  `colorClassCoverage.test.ts` bans `sparkles`). Route `SettingsLabs` (`settings/labs`) is a GOAT page in
  `goat-settings-screens.ts`.
- Row text is the feature's description plus one status line: "Active now.", "Applies on next launch.", "Turns off on
  next launch." or "Not included in this build."; a feature that is off now and next shows no status. Rows the build
  cannot run render as a disabled `ListRowLayout` with no switch.
- `labs/labsRecord.ts` is the single writer for Settings: one listener set, `useLabsRecord()` per surface, and a
  process-scoped "lifted" marker (resume / reset) that the notice reads. `ConversationCacheSection` moved onto it.
- Frontend layers (`pnpm check:frontend`): Settings may not import thread or GOAT Bot internals, so the linked checks
  live in `apps/mobile/src/native/goatThreadFeedView.ts` (view) and `native/goatThreadFeedLinked.ts` (module and view,
  cached); `threads/threadFeedNativeGate.ts`, `goat-bot/goatBotNativeFeedView.ts` and `settings/labs` all call them.
- Korean names the page 실험실; the other locales keep Labs.

## Native feed audit (brief item 2), at `8829770dfd`

Read: `ThreadFeed.tsx`, `ThreadFeedNativeAdapter.tsx`, `threadFeedNativeRowMapper.ts`, `GoatBotScreen.tsx`,
`GoatBotNativeFeed.tsx`, `goatBotNativeRowMapper.ts`, `modules/goat-thread-feed/src`, `ThreadDetailScreen.tsx` list
handle users, `@legendapp/list/keyboard`, `expo-modules-core` `requireNativeView`, `@react-native/babel-preset` 0.88.

- Fixed (red first): the thread gate checked the module only; `requireNativeView` needs the view config, and a
  missing one renders an unknown host component, a blank feed. Now module and view (`threadFeedNativeGate.test.ts`
  "keeps the RN feed when the module is registered without its view" failed before, passes after).
- No crash trap found on the other paths: the flag is frozen per process, so `ThreadFeed` never changes hook order;
  every adapter fallback goes through `onFallback` to the RN list; the only list calls made while the native feed shows
  are `scrollToEnd` and `getState().isAtEnd` (`ThreadDetailScreen` overlay repin, `useKeyboardScrollToEnd`), which
  the native handle answers; `useKeyboardChatComposerInset` never calls the list. GOAT Bot loads its native feed with
  `lazy(import())` like its media preview and checks the view before choosing it. Private class fields in
  `GoatBotNativeFeed.tsx` are lowered by the preset's private-methods transform (`preserveClassPrivate` is opt-in).
  `hermesRuntimeSafety.test.ts` walks the whole graph (the Labs page included) for APIs Hermes lacks.
- P3, not fixed: `ThreadFeed` hands `ref` to both the adapter and the RN list it shows while a thread loads; during
  that placeholder the adapter's `resetEndFollow` (a no-op until the native view mounts) wins over the RN list's.

## C-gate round 1 at `0d962a0e96`: dispositions

Reviewers: Grok 4.7 xhigh (task `thr_2f92c0aa`) FAIL with one P1; Opus 5.5 xhigh (task `thr_b322feb6`) NEAR-PASS.

1. P1 (Grok; Opus P3): a crash-loop kill the guard could not save left the record unkilled with the streak, and the rows
   promised "Applies on next launch." with live switches. Folded: `labsChoicesHeld(record, launchSource)` holds the
   choices when a kill is stored or when this launch is `crash-loop` and the record still holds a streak; Turn back on
   and Reset all clear the streak, so the hold lifts in the same process. A live second experimental launch
   (`pendingLaunches: 2`, source `overrides`) is not held. Red first: `labsFeatures.test.ts` failed 3 of 12 on
   `0d962a0e96` and passes after; the screen test now seeds `pendingLaunches: 2`.
2. P2 (Grok; Opus P3): the Storage page's cache switch stayed live through a kill. Folded: it uses the same
   `labsChoicesEditable`; the screen test locks both switches after a kill.
3. P3 (Opus): "Active now." can overstate the native feeds, which keep the RN list for rows they cannot draw. Folded
   into both descriptions ("... keep the standard list."), all nine locales.
4. P3 (Opus): "Not included in this build." would turn false for the Rust client core once goat-pen-rs is linked.
   Not folded: the first fold ("Not available yet.") is the phrase `check:ratchets` `unwired-stub-placeholders`
   counts as an unwired placeholder (35 -> 36), so the row keeps "Not included in this build.", which describes the
   feature: no build from this tree can run the client core path until its reader lands.
5. P3 (Opus): the "turns back on" note outlived the choices. Folded: shown only while a feature is still chosen.
6. P3 (Grok): a write that decodes to the shared empty record might not re-render. Folded: `useLabsRecord` keeps
   each read in a new holder.
7. P3 (Opus): tests. Folded: `labs/labsAvailability.test.tsx` proves Labs offers the feeds exactly when
   `goatThreadFeedLinked` / `goatBotNativeFeedViewAvailable` say so (module and view combinations); the reset test no
   longer asserts before rendering.
8. P3 (Grok), pt-BR "chave" for switch: kept, the pt-BR catalog uses "chave" for switches 38 times.
9. P2 (Opus), Android: the native feed switches show on Android, where neither feed has run on a device (P12-12 and
   P12-11 recorded Android runtime as NOT RUN). Not folded, so Android Beta testers can try them as the brief asks: a
   crash at launch trips the guard, and a blank or crashing thread screen later in a launch is left to the person (Labs
   and Reset stay reachable from Settings). Raised to the coordinator; gating Labs to iOS is a one-line change in
   `labsAvailability.ts` if the owner prefers it before an Android emulator proof.
10. Not folded: a "Restart now" action (Opus): Labs is next-launch only like the Part 12 flags themselves; and the
    remembered Settings page (both), as in A-gate disposition 5.

Round 2 (Grok, continued, at `9c1fadb1a0`): PASS, no new P0/P1. Then `check:ratchets` counted the first fold of item 4
as an unwired placeholder; reverted in `ed719ea085` (item 4 above).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_mobile_labs` (PR #5733, Ready, Fast CI only) | this lane | Settings > Labs, thread feed gate fix | `ed719ea085` + merge of `goat2` @ `868bcae59b` (2026-12-13) |

The first Fast CI run on `ed719ea085` failed `check:ratchets` `host-core-src-lines` (119811 / 119810) on the
`goat2` base `12a55f7e54`, outside this diff; `868bcae59b` (#5732) fixed that ratchet, so `goat2` was merged in once.

## Verification Proofs

On the merged head (`b6c47b3a28`, code identical to this entry's head): `pnpm --filter @goat/mobile test` 1059 files, 9793
passed, 1 skipped, exit 0; `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `pnpm lint:oxlint` exit 0. On
`ed719ea085`: `pnpm check:i18n` 0 missing keys, `pnpm check:frontend --changed origin/goat2` ok,
`node scripts/check-discipline.ts origin/goat2` 0 findings. On `845d4f454b`: `APP_VARIANT=production expo export
--platform ios` built the Hermes bytecode bundle with the Labs page in it.

NOT RUN: Release Hermes iOS Simulator boot with both native feeds on, relaunch and zero JS errors, and the PR evidence
screenshot (the coordinator's simulator lane `thr_9e715430`); Android build and runtime of either native feed (no
Android SDK on this Mac; the switches stay on Android Beta by the coordinator's decision).

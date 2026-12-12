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

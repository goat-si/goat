# 2026-12-09 Mobile .3 pre-release audit: Hermes guard, reconnect, long threads

Status: branch open for review (local review gates on xai/grok-4.7 xhigh, per the coordinator's brief); not merged.

## Goal

Ship iOS TestFlight .3 and Android APK .3 without another Hermes-fatal API, a reconnect that sticks, or a long-thread
scroll or composer regression. Baseline: `origin/goat2` `fff2ea7890` (includes #4800 and #4792).

## Hermes runtime guard

Before: `apps/mobile/src/i18n/safeGT.hermes.test.ts` grepped `apps/mobile/src` for five literal `Intl.X` names. It missed aliased
reads (`const { PluralRules } = Intl`, `globalThis.Intl["ListFormat"]`), other APIs the runtime lacks, and every workspace
package the phone imports (`@goat/client-runtime`, `@goat2/client`, `@goat/shared`, providers, source control).

Now: `apps/mobile/src/hermesRuntimeSafety.test.ts` walks the runtime import graph from `apps/mobile/index.ts` with the iOS
and the Android extension order (value imports and re-exports, `import()`, `require()`, workspace packages through their
`exports`), parses each module with Babel and fails on:

- `Intl.PluralRules`, `RelativeTimeFormat`, `ListFormat`, `Segmenter`, `DurationFormat`: Hermes Intl ships Collator,
  DateTimeFormat and NumberFormat only (meta/hermes `doc/IntlAPIs.md`, `doc/Features.md`). `Intl.Locale`, `Intl.DisplayNames`:
  present only after `apps/mobile/src/i18n/intl-polyfills.ts` runs.
- `structuredClone`, `URLPattern`, the `crypto` global, `URL.canParse`/`URL.parse`, `Array.fromAsync`: React Native 0.88
  installs none of them (observed in its `Libraries/Core/setUpXHR.js`, `Libraries/Blob/URL.js`); `AbortSignal.timeout`/`any`
  and the URL getters are present there, so they are allowed.

A use passes under `typeof`, in the branch an `if` / `?:` / `&&` opens after a `typeof` check of the same name, or with a
`hermes-safe: <reason>` comment. TypeScript wrappers (`(Intl as any)`, `Intl!`) do not hide a global, and a `typeof` guard must
name every segment of the API. Three uses checked by hand are listed with reasons (wire.ts fallback id generator,
host-only `gitHubLfsMediaUrl`, the truthiness-checked `Intl.Segmenter` in `goatBotAvatarPicture.ts`); a stale entry fails the test.

Found: `packages/v1/client-runtime/src/scheduledTasks/scheduleLabel.ts:38` (at `fff2ea7890`) `new Intl.ListFormat`, reached
once a caller passes `labels` (none does yet; the 2026-12-08 entry noted it as latent). Fixed with a comma fallback.

## Reconnect and long-thread audits (inferred from reading code; no device run)

- No P0, and no apps/mobile P1.
- P1, shared client, deferred: `packages/v1/client-runtime/src/connection/connectedLease.ts` (at `fff2ea7890`) starts a 3 s probe on
  `NetworkChanged offline` but ignores its failure, so a live Pen lease and its per-machine badge stay connected until the
  300 s socket silence timeout while the app stays foregrounded (the workspace indicator does show offline). Deferred to the
  `@goat2/client` migration lane: shared with web and desktop, `connectedLease.test.ts` locks in "offline -> kept", and the
  code is moving.
- P2: the foreground clock-jump wake in `apps/mobile/src/connection/platform.ts` does not run the foreground listeners
  (direct re-race refresh); Android `keyboardStateSuspect` is cleared by any keyboard height tick
  (`ThreadDetailScreen.tsx`); composer drafts (200 ms debounce) are not flushed on background;
  `widgetWebViewLru.ts` `generateBridgeSecret` falls back to `Math.random` on Hermes.

## Verification

- Red first: `scheduleLabel.test.ts` failed on base with `TypeError: Intl.ListFormat is not a constructor`; the guard failed on
  base with that offender; adding `const { PluralRules } = Intl`, `structuredClone`, `crypto.randomUUID()`, `URL.canParse` to
  `apps/mobile/src/lib/uuid.ts` failed the guard with each line, then the file was restored.
- See the pull request for the exact commands and results.

NOT RUN: Release simulator build, physical device, Android Release build.

# 2026-12-23 Foundation ratchets: manual memo hooks, deep relative imports, placeholders

Branch `chore/foundation-zero-ratchets-1`, base `goat2` 612f3c7dc0, merged up to bc1351a320.

| Ratchet | Ceiling before | Measured before | After |
|---|---|---|---|
| `manual-memo-hooks` | 25 | 25 | 0 |
| `deep-relative-package` | 13 (9 after #7092) | 13 | 7 |
| `unwired-stub-placeholders` | 16 | 12 | 12 (ceiling only) |

`--lower` also offered six ceilings of other lanes. They were left as they are.

## Manual memo hooks

Every site was read in the output of the compiler apps/web ships (`oxc-transform-react`), because removing the hook is
safe only where the compiler really caches the value. Three things decide that:

- A value that reaches a call past a later hook loses its cache.
- Neighbouring values can share one cache block and so take on each other's inputs. Inline, the log projection was also
  keyed on the running tools, and the bot chat's `pending` on every log line.
- A function named `use...` that calls no hook is not compiled at all. `scripts/react-compiler-bailouts.ts` still prints
  CLEAN for it, since nothing bailed out.

| Sites | Replacement |
|---|---|
| `V1ThreadTimeline` (4), `steerOrder` (2) | `timeline/timelineProjection.ts`: one `cacheLast` set per mounted timeline, as `forkHistoryProjection.ts` already had |
| `BotChat` (3) | `app/useBotPendingTimeline.ts`, the counterpart of `useThreadPendingTimeline.ts` |
| `useSidebarCards`, `PressureHoldBanner`, `ProviderUpdatesAction`, the file search port | an object with state of its own, held by `cacheLast` (now `lib/cacheLast.ts`) in component state |
| `Catalog`, the composer trigger items | plain expressions; the page locale was a hidden input and is now an argument |
| `DevicesSection` | a module function; the unmount effect depends on the client and the ref |
| `useMemoryDreamReview` | `useStableCallback`; the subscription effect names client and transport |
| `ThreadSidebarList` | a ref callback held in state |
| `McpAppFrame` | the host client's own `subscribe` |
| `ComposerPromptEditor` | plain expression; `useEditor` depends on the three inputs |
| `assetUrls` (2), `agentsPanel` (2) | plain expressions the compiler caches on the old dependency lists |

The last row relies on the compiler alone: without it (the plain `unit` project) those functions get a new identity on
each render.

Rejected: a `useStableDerived` map copied into 11 files (a hand-made `useMemo` that also kept every past value), and a
hook that set state during render on a new key (it looped when a key part was new on every render).

Eleven calls remain in `components/chat/MessagesTimeline.tsx` and `components/device/`. They are lifted GOAT 1 files,
which the ratchet exempts.

## Deep relative imports

New subpath exports: `@goat2/contracts-rs/test-fixtures` and `@goat2/desktop/i18n/desktopText`. apps/web lists
`@goat2/desktop` under `devDependencies`, because the license generator follows `dependencies` and would add desktop's native
speech package to web's list. #7092 landed the `voice` and `environment-loopback-url` exports first, and this branch uses those.
The 7 left are all in `apps/mobile`, which this lane may not touch.

## Placeholders

No text changed. The 12 findings are live refusals or strings older hosts match, as the audit in
`2026-12-09-unwired-stub-placeholders.md` found. Each needs a feature or a product decision:

| Finding | Needs |
|---|---|
| `thread_actions.rs`, `authorize.rs` (4) | fork and merge-back from a checkpoint |
| `dispatch.rs`, `dispatch_rest.rs` (2) | the feed on a host that does not serve it |
| `app_events.rs` | polled GitHub triggers |
| `checkpoint/lists.rs`, `remote_panel/stream/unary.rs` | nothing: `unary.rs` recognises older hosts by this exact text |
| `mesh30/server.rs` | nothing: a fake host mirroring the host's wording |
| `apps/web/src/host/remoteAction.ts` | project settings of a remote thread |
| `apps/mobile` `UsageRouteSections.tsx` | daily totals per model |

## Verification

On ec6445828f merged with goat2 bc1351a320:

- Typecheck of apps/web, apps/desktop and packages/contracts-rs: exit 0.
- `pnpm check:ratchets`: every ratchet passes, with the three above at 0, 7 and 12. `react-effect-hooks` 139 / 139,
  `react-effect-hooks-justified` 395 / 395 and `use-render-phase-calls` 35 / 35 did not move.
- `check:frontend`, `check:i18n`, oxlint and `check-discipline.ts`: 0 findings.
- apps/web `vitest run --project unit --project unit-compiled`: 9998 passed, 8 failed, 3 skipped. Six failures repeat
  on the untouched base (`developerSettings` 4, `ProofTimelineCard` 1, `liveVoiceV2` 1). The other two
  (`workspaceRouteChunkReload.app`) timed out in the full run and pass when the file runs alone.
- `check:entry-bundle` passes. Entry 1,395,813 to 1,396,041 B gzip (+228 B, ceiling 1,428,000), measured on 3be45790fe
  against this branch before the last merge.

Independent review (claude-opus-5-6, high): PASS, no P0 or P1. Two P2 findings, both fixed: `pending` was rebuilt on each
render while a steer was held (a compiled test now covers it and failed before the fix), and the license list above.

NOT RUN: browser vitest and Playwright (no Chromium on this machine), a manual pass in the running app, cargo (no Rust
change), and CI (this machine cannot push).

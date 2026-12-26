# Antigravity shows its Gemini quota only

Branch `fix/agy-quota-gemini-only`, base `goat2` at `8bb2f7c8a7`. Owner request 2026-12-26: Antigravity quota shows Gemini
only, and the account number in the model picker shows the Gemini weekly quota only.

## Fault

`agy /usage` reports two pools with two windows each: `gemini-weekly`, `gemini-5h`, `3p-weekly` and `3p-5h`
("Claude and GPT models"). The screens took the smallest number of all four. An account with 86% of its Gemini week left
read "4%" because its Claude and GPT week was nearly used up.

## Rules

- **Window list:** for the driver `antigravity`, a screen lists Gemini windows only. A window is Gemini when its id or its
  label starts with "gemini".
- **One number** (thread details pill, account pill and menu): the Gemini weekly window, the tightest one when there are several.
  Without a weekly window it is the tightest Gemini window. Without any Gemini window there is no number.
- Which windows may give the number is decided before any reset time is read: the Gemini weeks when one is reported. The account
  number then drops those whose reset has passed, as it does for every driver, and shows the tightest week that still runs. When
  none runs it shows nothing, never the 5-hour number. The thread details pill shows a passed window with "reset
  now", as it does for every driver. Its summary is therefore missing only when the window list is empty.
- **Whether an account can take work** is a separate question from the number shown. It reads the windows that meter the picked
  model, so a used up Gemini 5-hour window still stops a Gemini chat, and a used up Claude and GPT pool no longer stops one.
  Gemini Argon and Gemini Carbon read their own windows. When the account reports none for that family, every Gemini window
  counts. An alias that names no family reads every window. Windows with `modelIds` stay with `modelLimited`.
- The native apps' rows count as Antigravity when `provider` or `driver` is `antigravity`, or when neither is there and the
  `providerInstanceId` is. A row named only `gemini` or `google` keeps every window.
- Every other driver behaves as before.

## Wiring

| # | Place | Role | Change |
|---|---|---|---|
| 1 | `crates/goat2-engine-acp/src/usage_antigravity.rs:241` | producer of the four windows | none, account health and routing need all four |
| 2 | `packages/shared/src/usageModelRouting.ts:18-34` | which pool meters a model | moves to row 3 |
| 3 | `packages/goat2-client/src/shared/antigravityQuota.ts` (new) | the rules above | `shownQuotaWindows`, `summaryQuotaWindows`, `quotaWindowsForModel`. It is in `@goat2/client` because the web seam may not import `@goat2/shared` in more files |
| 4 | `apps/web/src/details/threadDetailsQuota.ts:65-90` | remote Pen 2 thread | shown windows, plus the summary window |
| 5 | `apps/web/src/details/threadDetailsQuota.ts:101-137` | local thread | shown windows, plus the summary window |
| 6 | `apps/web/src/details/V1ThreadDetailsPopover.tsx:168` | passes the quota on | passes the summary window |
| 7 | `apps/web/src/components/chat/ThreadDetailsTelemetry.tsx:266` | pill number | the summary window when given, else the tightest one |
| 8 | `apps/web/src/providers/accounts.ts:101` | `accountRemaining`, number in the account pill and menu | summary windows |
| 9 | `apps/web/src/providers/newChatAccount.ts:21` | can a new chat start here | new `accountFull(e, model, now)` |
| 10 | `apps/web/src/providers/accountChanges.ts:130` | can a limited thread move here | `accountFull` |
| 11 | `apps/web/src/agents/usageSelection.ts:33` through `useProviderUsage.ts:73-94` and `V1ThreadComposer.tsx:262` | composer limit notice | takes the driver, reads shown windows |
| 12 | `apps/web/src/providers/AccountCardList.tsx:91`, `UsageSection.tsx:92-97` | Settings, Providers | shown windows |
| 13 | `packages/usage-model/src/limits.ts:277-292` | `buildQuotaView` for Usage and Fleet | shown windows, which also decide "exhausted" |
| 14 | `apps/web/src/usage/fleetAccountQuota.ts:298` | same account on two machines | compares the raw `winner.entry.usage.windows` for Antigravity, because row 13 filters `winner.section` |
| 15 | `packages/shared/src/usageLimits.ts:430`, `ThreadDetailsUsage.logic.ts:45`, `fleetTelemetry.ts:773` | lifted views without a live route today | shown windows |
| 16 | `crates/goat2-client-core/src/domains/usage_queue/usage_ledger.rs:524` | limits for the native apps | Gemini windows for a row named `antigravity` |

## Edge cases and how the tests reach them

| Case | Expected |
|---|---|
| Gemini 86% week and 43% 5-hour, Claude and GPT 4% and 2% | number 86%, list of two Gemini windows |
| no weekly Gemini window | tightest Gemini window |
| Claude and GPT windows only | no number, no pill, no window list |
| weekly window past its reset, 5-hour current | account number: none. Thread pill: the weekly number |
| Gemini 5-hour used up, week open, Gemini model | not a target for a new chat or a move |
| the same with Gemini Carbon, with and without its own windows | reads its own window when there is one, else the Gemini ones |
| Claude and GPT used up, Gemini model | still a target |
| another driver with the same windows | unchanged |
| two machines whose only running reset is in the Claude and GPT pool | still one card in Usage |

A new chat that nobody picked a model for takes the first model with room, as it already did when the host reported a limit for
one pool. With the Gemini 5 hours used up and room in the other pool, that is a Claude or GPT model of the same account.

## Checks

Vitest for `apps/web`, `packages/shared` and `packages/usage-model`, the browser tests of the details popover and the
model picker, `cargo test -p goat2-client-core`, web typecheck, `pnpm check:ratchets`, `node scripts/check-discipline.ts`,
`git diff --check`, a production web build and Light and Dark screenshots from it.

## Verification

| Check | Result |
|---|---|
| New tests on the old code | failed as intended: account number 2 instead of 86, four windows instead of two, local and remote |
| Vitest `apps/web` for providers, details, usage, agents, composer, components, fleet | 344 files, 2458 tests passed, with a 30 s limit per test |
| Vitest `packages/shared` usage files, `packages/usage-model`, `packages/goat2-client` shared files | passed |
| Browser tests of the two details popovers and the telemetry strip, in Chromium | 29 passed |
| Playwright `usage.spec.ts` and `multi-account.spec.ts` | 16 passed |
| `cargo test -p goat2-client-core` | passed |
| Typecheck of `apps/web` and the three packages, discipline, parity, `git diff --check` | clean |
| Production web build of the base and of this branch, same demo readings | pill `2% 5h` became `86% 7d`, account `2%` became `86%`, Light and Dark |

These also fail on the base: the ratchet `host-core-src-lines` (88070 of 88000), `packages/shared` `threadFindText.test.ts`, and
`staleReading.test.ts` at its 5 s limit (it passes with a longer one).

NOT RUN: a live Antigravity account, a real Pen 2 peer, the packaged app, the native apps.

## Open gaps

- The Swift and Kotlin apps also parse some usage rows on their own (`UsageLimitsPane.swift:573`,
  `LiveGoatCoreClient+Usage.swift:740`, `LiveGoatCoreClientUsageAndCatalog.kt:421`, `SettingsLiveSubscriptions.kt:237`).
  Those paths do not go through the shared Rust code and still list both pools. Next step: the same filter in each, with
  screenshots from a device.
- `limitBoard` (`packages/shared/src/usageLimitsBoard.ts:112`) still judges an account by every window. Only a test mounts the view
  that uses it.
- Usage answers for agents (MCP) keep every window on purpose.

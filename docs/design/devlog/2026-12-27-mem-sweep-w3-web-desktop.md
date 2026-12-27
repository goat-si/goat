# Memory sweep, wave 3: web, desktop and client

## Goal
Close what the renderer memory sweeps of 2026-12-23 and the Perf-R6 series left open, on the current code: two defects in the
local cache and the browser tab throttle, text without a display limit, first-frame JavaScript nobody sees in the first frame, and
effects on the streaming, sidebar and thread switch paths. Nothing a person sees in the first frame arrives later than before.

Out of scope: browser and artifact zoom, the old provider picker and provider settings, the `@goat2/shared` seam imports (other
lanes), and Rust.

## Baseline & Audit Evidence
Base `origin/goat2` @ `c1a0d191f8` (2026-12-27). Observed there:

| Item | State on the base |
|---|---|
| Several machines reset at once, the first catch-up ends the hold on cache saves | open, reproduced by a test (`hostClient/frames.ts`: one flag for all machines, cleared by any catch-up) |
| A parked page that reloads itself more often than every 90 s is never throttled | open, reproduced by a test (`Manager.ts`: every page load registers the guest again, which counted as use) |
| `foldSettledTurns` opt-in on the web | already done: `commandDispatch.ts` `planThreadSubscribe` sends it on every thread subscribe |
| 64 KiB display limit for tool output | already done for command, fetched and card output. Open for tool inputs and the error of a failed edit |
| Subscriptions to the whole client snapshot | none: the `whole-snapshot-subscription` guard counts 0 |
| `bots with a worker panel` first frame | 2,334,780 B gzip. The 2,599,940 B in the brief is the figure of 2026-12-23, before #7359 |
| `react-effect-hooks` | 105, under a ceiling of 126 |
| `use-render-phase-calls` | 35, at its ceiling |

## Decisions
1. **Each machine is waited for on its own.** `machinesDropped` in `hostClient/state.ts` names the machines whose cards a reset
   dropped. A catch-up releases a machine when its cursor entry is past 0 or gone (it left the mesh). The host reports 0 for a
   machine it has sent nothing of since the reset (`crates/goat2-host-ws/src/ws/cards_remote.rs` `RemoteMachine.delivered`), also
   in the catch-up of another machine or of a local push.
2. **The wait is limited to 20 s.** A machine without cards stays at 0 for good. The limit is shorter than the 120 s of the lazy
   cache write, so the write that a reset's catch-up asks for can go out. `machinesReplaying` keeps its meaning (the next catch-up
   ends it, as the contract says), because sending to a machine waits on it.
3. **A page load is not use.** `AgentTabIdleThrottle.guestRegistered` takes the guest's id. The same guest again changes neither the
   idle time nor the throttle; since `TabLife` lifts the throttle on every registration, a resting tab gets it back. A new guest, a
   step, a read and a person's input count as before.
4. **Tool inputs have the limit of tool output.** `StructuredValue` and named inputs in `V2ItemInspector.tsx` draw the last 64 KiB
   with a notice, and Copy takes all of it. Cut JSON is not highlighted.
5. **What the host, a paste or an attachment brings up loads on demand.** The account dock, the code join dock and gate, the
   briefing card, the secret tray and the image compressor are their own chunks. A small component in the entry reads the same stores
   and mounts the chunk when there is something to show. All but the gate join the idle preload after the first frame.
   `entryIsolation.ts` and `entryIsolation.test.ts` keep them out of the entry and of the bot chat's static graph.
6. **Ceilings follow the measured size plus about 2%.** They had about 290,000 B to spare, so they no longer caught anything.

Not done: the icon table (`lib/solar/solar.generated.ts`) is one module, so the bot start also loads glyphs only later screens draw.
That is about 6,600 to 10,000 B gzip, estimated from the sources. It needs a hand-kept list of first-frame icons.

## Results
`node apps/web/scripts/check-entry-bundle.mjs`, gzip bytes. Before is `origin/goat2` @ `b4d9f070cf`, after is that commit merged into this
branch (`b6857c063d`):

| Budget line | Before | After | Change | Old ceiling | New ceiling |
|---|---|---|---|---|---|
| entry | 1,201,038 | 1,191,043 | -9,995 | 1,428,000 | 1,215,000 |
| bots | 2,336,407 | 2,311,975 | -24,432 | 2,593,000 | 2,342,000 |
| bots with a split thread | 2,470,276 | 2,446,445 | -23,831 | 2,919,000 | 2,479,000 |
| bots with a worker panel | 2,350,025 | 2,325,613 | -24,412 | 2,603,000 | 2,356,000 |
| threads | 2,666,969 | 2,650,628 | -16,341 | 2,934,000 | 2,687,000 |
| threads with a terminal drawer | 2,705,453 | 2,689,081 | -16,372 | 2,960,000 | 2,727,000 |

On the starting base `c1a0d191f8` the worker panel state went from 2,334,780 to 2,309,482 B. The ceilings were set from that measurement.
On the final head `6bf8f65065`, with `e7866e5738` merged in, it is 2,324,891 B and the entry is 1,190,174 B.

| Ratchet | Before | After | Ceiling |
|---|---|---|---|
| `react-effect-hooks` | 105 | 101 | 126 to 101 |
| `use-render-phase-calls` | 35 | 29 | 35 to 29 |

- Effects: three that copied a value into a ref after the paint (bot sidebar, bot menu, bot management) use `useLatestRef`, so a
  handler never reads the previous rows. The bot chat closes the stash menu in the render that opens the trigger menu, through the
  hook the thread column now shares, instead of one commit later.
- Render phase calls: calls that ran one after another became one (the timeline's fork history, the pull request and issue sources,
  pull request actions). The reads and writes and their order are the same. This is bookkeeping; no render count changed.
- A parked page that reloads every 30 s: unthrottled for as long as it lives before, throttled 90 s after the last use now.
- A 2 MiB tool input: all of it in the DOM before, at most 64 KiB now.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip (2026-12-27) |
|---|---|---|---|
| `perf/mem-sweep-w3-web-desktop` | memory sweep wave 3 lane | all of the above | `6bf8f65065` plus this entry, not merged |

## Verification Proofs
Observed on `6bf8f65065`, 2026-12-27, unless a line names another commit:

- `vitest run` in `packages/goat2-client`: 350 files, 4,773 passed.
- Web unit tests of the touched areas (onboarding, composer, timeline, chat components, threads, bot home, app, forge, `src/test`):
  3,652 passed, 1 failed. `ProofTimelineCard.test.tsx` fails the same way on `b4d9f070cf`.
- Desktop `src/preview`: 1,094 passed, 1 failed, 2 cancelled. The failure, `AutomationSecretFence.test.ts`, is the same on
  `b4d9f070cf`. The two cancelled tests, in `BrowserSession.test.ts`, are cancelled on `c1a0d191f8` too.
- Typecheck of web, desktop and client, and `check:ratchets`, `check:frontend`, `check:parity`, `check:i18n`, discipline and the entry
  bundle check: pass.
- Before the merge, `4fb6c51fed`: web unit shard 4 of 4, 3,061 passed. Seven failures of `e2e/join-aside.spec.ts` and
  `e2e/proactive-bot.spec.ts` are the same on `c1a0d191f8`.
- Independent review (gpt-6.1-terra, xhigh): the first pass blocked with two P1 (a dock that failed to load hid a waiting request, long
  shell commands had no limit). Both are fixed. The last pass had no P0 or P1. It did not cover the later one-line import in
  `ProactiveBriefingCard.tsx`, two test changes, or the two merges of `goat2`.

NOT RUN: all four web unit shards, the web browser tests, e2e and the full desktop suite on the merged commit. A packaged app. Heap or
CPU of a running app: the page throttle and the input limit are proven by tests only. Rust (no Rust changed).

## Open Gaps
- The icon table loads glyphs the first frame does not draw (see "Not done").
- The failures listed above that exist on `goat2` are not fixed here.

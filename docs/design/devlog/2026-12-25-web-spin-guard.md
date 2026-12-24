# Web: no work on hidden pages, no card walks on streamed frames

Branch base: `origin/goat2` `9c546995834`, merged up to `2dabcb1fe38`. Scope: `apps/web`, `packages/provider-icons`,
`scripts/lib/perf-guards*`, one step of `ci.yml`. No Rust, no protocol change, no intended visual change.

## Goal

Polls, clocks and endless animations stop on a hidden page (the listed exceptions aside), and readers of the thread cards no
longer walk them on a streamed frame. Guards in CI catch the common ways back.

## Baseline

Observed at `9c546995834`:

- The idle threads view was already quiet: 20 s, 186 cards, headless Chromium, 2 ms of script, 0 animation frames, 0 interval
  ticks and 0.1 timeouts a second. The test that measures it logged the numbers and asserted nothing.
- The new static checks, run on the unchanged sources, count 47 raw `setInterval` calls in `apps/web/src`, 2 components
  subscribed to the whole client snapshot and 35 subscriptions that can walk the card map on a streamed frame.

Read from the code at the same commit:

- `HostClient.subscribe` wakes once per animation frame while any thread streams. `findThreadCard` walks every card when the
  thread has none, `keyMachine` and `machineForNode` walk to the first match. A transcript mounts several such readers per
  row, so the cost grew with rows times cards.
- Two phone sign-in stores live as long as the app and asked the host 40 times a minute together, hidden or not.
- The file tree's loading glyph spins in a shadow root, which the rest rule of `motion.css` cannot reach.
- `apps/desktop/src` has no idle poll: its timers wait for an install, an open helper window or a 60 s memory check.

## Decisions

1. Card readers use `cardsSubscribeOf` (`apps/web/src/lib/cardsSubscribe.ts`) or `useCardsSelector`. `subscribeCards` wakes on
   cards, bots, catch-up and connection changes, which covers what they read.
2. Three readers need every wake and skip the walk instead: the open agent's detail publishes only when its own view or card
   changed, live voice walks the cards only when the map changed, and the side chat list is picked once per card map.
3. Polls and clocks use `visibleInterval`: stopped while hidden, one catch-up on show. Retries that ask the host again use
   the new `visibleTimeout`. A rollback itself never waits for one, only the display of its result does.
4. 24 raw intervals stay, each with its reason in `scripts/perf-guards-allowlist.json`: sign-ins approved in another window,
   expiries and undo countdowns, the connection heartbeat, live voice's switch-off, timers that already skip hidden pages,
   demo hosts, and two in `bot-home`, which another change owns.
5. The file tree's glyph reads a custom property `motion.css` sets on its host element. The provider chip's ring joins the
   existing rest list.

## Guards

| Guard | Runs in | On the base |
|---|---|---|
| `web-raw-interval`, `whole-snapshot-subscription`, `stream-frame-card-walk` | `check:ratchets`, fast CI | 47, 2, 35 findings |
| `motionCss.test.ts`: endless animations in TypeScript | fast CI | red |
| `idleWork.test.tsx`: hidden stores and clocks hold no timer and send nothing; streamed frames never enumerate the cards | fast CI, compiled and not | 18 of 22 red with the old behaviour put back; the other 4 record what the base already did |
| `ownerIdle` limits: under 1 frame, 1 interval tick and 2 timeouts a second | browser-perf job on dispatch | green, records what the base already did |

The static checks read one file at a time. The forms that pass them are listed at the top of
`scripts/lib/perf-guards-web-wakes.ts`, such as an aliased `setInterval` or a `setTimeout` that rearms itself.

The `stream-frame-card-walk` check found 8 readers that two manual audits had missed. 6 moved to the cards subscription and
2 stay with a reason.

## Audit and review

- Plan audit round 1 (Opus 5.6, high): 1 P1, 10 P2, folded into the plan. Round 2 on the amended plan: 0 P0, 0 P1. The build
  had started before round 2; that round changed no code.
- Code review of `f5656c2dc61` (Opus 5.6, high): 0 P0, 0 P1, 1 P2, 5 P3. All six were fixed after it and that delta had no second
  review: the checks now see `useHostSelector((s) => s.state)`, block bodies and `Object.keys` or `Object.entries` of the cards,
  no longer flag a loop over a small list, the side chat test uses a real side chat, and two countdowns with a wrong
  allowlist reason moved to `visibleInterval`.

## Verification

Observed on this branch, macOS arm64:

- `pnpm typecheck`, `check:ratchets` (`react-effect-hooks` 126 of 126, no cap changed), `lint:oxlint`, `check:frontend`,
  `check:parity`, `check:i18n`, `check-discipline` and the entry bundle budget: pass.
- `scripts/lib/perf-guards.test.ts`: 13 pass. `@goat2/client`: 4154 pass, run before the last base merge.
- Web unit and unit-compiled: 11790 pass, 11 fail, all in `src/auth/AccountMeshJoinPanel.recovery.test.tsx`. One test steps a
  1 s clock through many hours, reaches its 5 s limit in a full parallel run and takes the ten after it down. The same 11 fail
  in a full run with the base sources. Alone the file passes: 4.0 s for that test here, 3.6 s on the base.
- 66 browser test files around the changed readers: 307 pass, run at `f5656c2dc61`.
- Idle view again, 20 s, 186 cards: 2 ms of script, 0 frames, 0 interval ticks and 0.1 timeouts a second.

After merging `2dabcb1fe38` (#7306), two conflicts. The agents panel keeps the extracted loader and takes the translated
reason. The file tree glyph takes the Reduce motion property of `app.css` and keeps the pause at rest. The checks above ran
again and pass. Web unit: the same 11 fail, and `src/sidebar/failedMarks.test.tsx`, which looks for a line in the host's Rust
source that #7301 rewrote. It fails without this branch too.

NOT RUN: the browser tests after that merge.
NOT RUN: the other browser test files and the browser-perf files besides `ownerIdle`.
NOT RUN: cargo tests and clippy, no Rust file changed.
NOT RUN: CPU or GPU load of a packaged app before and after. The effect is shown by counted card walks, timers and requests.

## Open

- The two phone sign-in stores still poll every 3 s while the page is visible. Ending that needs a push from the host.
- An orchestration board that receives another project page without a card change shows it at the next card change.
- The `bot-home` status timers still wake while hidden, although they skip the read.
- `AccountMeshJoinPanel.recovery.test.tsx` needs a cheaper clock step.

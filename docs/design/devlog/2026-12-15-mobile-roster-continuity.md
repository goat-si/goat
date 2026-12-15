# Bot Home continuity during startup and refresh

## Goal and baseline

A reported launch showed a complete list, a sync notice, a single assistant, then all members again. A first-frame timer alone misses that sequence. The relevant owner, roster and list code at the comparison tag `4419c0aa507` matched the local baseline `62b1d5745f6`. The exact path taken by the reporting phone remains unknown.

A mounted React probe at baseline took a direct Hub from three profiles to a pending refresh of the identical answer. The display emitted a default assistant with no profile and then three profiles. A separate screen probe supplied that transition to the real screen. Both its native model and React Native fallback went from three entries to one and back to three, with the connection card visible in the middle. The corresponding secondary refresh kept three. A changed revision with only one actual member of the roster correctly showed one.

In a second probe the ordinary client received only the main profile without a catch-up event. Two list calls with a shortened deadline returned that single row on just one subscription. That reproduced an independent partial-result problem. Neither probe identifies a specific transport as the cause of the phone incident.

## Decisions and local commits

- `5a50b53a8c2` in `packages/client-runtime/src/goat2/botMethods.ts` requires completion before returning an ordinary roster, rejects lossy conversion and refusal, and fences initial reads against newer command replies. The next complete snapshot retires rows left behind by an interrupted one. The direct Hub's existing ability to prove the full membership before unrelated card traffic finishes is preserved.
- `4c7900981ac` on `goat2_startup1215_native` keeps a verified, unexpired answer visible on the same direct refresh. Retention is local to the mounted reader and checks both applied sessions, selection, query, owner mapping and exact previous value. Stored summaries remain scoped to standalone displays. Retained direct rows grant no new actions. An existing chat can keep its main and member addresses and draft while sending is paused. Unknown or replaced owners cannot inherit the old names or photos.
- A partial mapped answer containing the current main gets one immediate reread. An already waiting reader coalesces that request. Ordinary errors retain the two-second delay. This removes a scheduled wait in that specific case. It does not establish a two-second launch improvement. No change was made to the direct Hub's separate three-second recovery window.
- While the app cannot show verified rows, the screen preserves only bounded layout counts. The placeholders are static and have no tap targets. A real one-bot answer still uses the solo layout. The first-pair card waits for the machine catalog. Refusal and offline recovery remain visible, including when unrelated machines are online.

GOAT 1 at `bd37d35b333` used a single service read in `apps/server/src/channels/ChannelBotMembers.ts` lines 761–762 and kept offline profiles in `apps/mobile/src/features/goat-bot/useMobileBotRoster.ts` lines 28–42. The Pool ownership checks here are specific to GOAT 2.

## Verification

The initial 123 mobile and 118 runtime checks passed before the new cases. The new screen checks caught the transient solo layout and stale open and pin events. The independent reviews exposed an overtaken first read, missing removal notifications and lost composer state during member and main refresh. Regression tests cover all three, including a true solo main and unchanged ownership counters on replacement. The first broad mobile run had four failures from an incomplete offline query fixture. Its result now matches the disabled query contract and the offline assertions remain intact.

The client-runtime suite passed 4,983 tests across 416 files. Mobile and runtime typechecks, changed-file lint, layer checks, parity, ratchets, discipline and diff checks passed. All commits here are local.

The final mobile rerun on `4c7900981ac` passed 11,096 tests across 1,142 files with one optional skip. The signed iOS Simulator Release build used development-channel Pen with Rust required. The paired Replay host had three real profiles. While Home was open the fixture renamed Scout to Scout 2. The updated label appeared alongside GOAT and Atlas. During an open Atlas conversation we typed an unsent ASCII draft, restored Scout's name and changed Atlas to Atlas 2 on the host. The composer still contained the exact draft after the new title appeared. We cleared the draft without sending it, navigated back, verified all three buttons and restored the original names. One fixture rename initially returned bot_not_found and succeeded on the verified scratch bot ID. A Korean input attempt gave an uncertain automation result and subsequent inspection showed an empty field.

The simulator verifies behavior at observation points. The mounted React tests check intermediate commits during the forced same-answer wait, including no single-bot frame. TestFlight incident attribution and a general startup speedup remain unproven.

On the signed final build the first run during the full test suite recorded 5,482 ms. Three subsequent runs after the suite finished recorded 3,066, 2,911 and 2,932 ms from process creation to the first populated native frame, with a median of 2,932 ms. Each was a launch after installing the same build over existing paired data. Each recorded a Rust open, three live rows, and the expected three distinct buttons. The main conversation also showed its seeded history and returned to the three buttons. The earlier 3,081 ms figure came from another experiment and is not a matched control.

NOT RUN: physical devices at the user's request, Android app build or device session, hosted CI, PR, release or TestFlight distribution. Light-mode screenshots and an uninterrupted high-frame-rate recording of the phone incident were not taken.

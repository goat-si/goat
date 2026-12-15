# Mobile Wave 1B: Board steer and join, pairing, Korean text · 16 December 2026

Base: `origin/goat2` @ `7127eab00ac8b4e7265f450161e6ce2bed3c48d8` (includes #6115-#6118). Scope: `apps/mobile/` only.
Sources: [surfaces board audit](./2026-12-16-surfaces-board-perf-audit.md) (Mobile Quick steer, Mobile join) and
[onboarding audit](./2026-12-16-onboarding-corpus-audit.md) (P1-PAIR-02, P2-PAIR-03, P2-PAIR-06, P2-ONB-03,
P1-I18N-01, P1-I18N-02).

## Changes

| Finding | Change |
| --- | --- |
| Board Quick steer P1 | `apps/mobile/src/features/board/boardSteerDraft.ts` keeps one steer state per board in `MobileBoardHost`: drafts keyed by member, the picked recipient, Hold, the send in flight and the last failed send. Reopening the sheet keeps the recipient. When the recipient leaves, the draft stays with that member, Send is off and a notice asks who should get it; picking a new member moves the draft only by that choice. A ref plus the stored pending send allow one post per board at a time. A retry of the same text to the same member reuses its `clientRequestId` (`useMobileBoard` `post` now accepts one; the host's idempotency window answers a repeat with the first event). An answer clears the draft only when it still equals the text that was sent. |
| Board join P1 | `MobileBoardHandoff.tsx`: the Join alert has Cancel (`style: "cancel"`), a read-only or closed board shows "This board is read-only." and no Join, a join in flight disables the button and ignores a second confirm, and a failed join offers Cancel or Try again (which joins again). `useMobileBoardPeek().joinThread` reads the board again after a successful join so the new membership shows. |
| P1-PAIR-02 | After a Pen pairing for Pair a machine or Change machine finishes identity, `penHubPairing.ts` `selectPairedPenHub` remembers the new machine as the hub and runs the same `finishHubPairing` removal offer as the address-and-code path. Pending or refused identity keeps the old hub. |
| P2-PAIR-03 | Add route (`routeFor`) checks the scanned Pen QR's node against the stored Pen machine of that environment before pairing (`verifyPenRoute`). A different node shows "This QR code is for a different machine. Scan the code shown on {machine}."; an environment with no stored Pen machine is refused with "GOAT cannot verify this machine. Pair it separately before adding a route." |
| P2-PAIR-06 | Closing the QR approval sheet leaves the camera parked until the person taps Scan again, so the same QR frame cannot reopen it. |
| P2-ONB-03 | Mobile copy names Settings › Machines › Devices that can connect › Pair a device, like web and trygoat.ai. |
| P1-I18N-01 | New thread header, composer placeholders, branch loader, sidebar empty states and the draft's "on {machine}" target line go through `useSafeGT()`. |
| P1-I18N-02 | Bot Home suggested cards, work and routine sections, the Connected computers / "{botName}'s active work" / Channels / Files / Memory headings and the computer state chips take whole translatable messages (no possessives built from English). |

## Review and follow-ups

Independent review (`gpt-6.3-astra`, high): round 1 on `6c7d55a3` found two P1s, both fixed with regression tests.
A failed steer send's retry id was lost after sending to another member, so `failed` is now per member. Bot Home's
pair actions opened pairing without an intent, which a phone with one machine treated as Change machine, so they now
pass `intent: "add-server"`. Round 2 on `291be95e` approved (0 P0, 0 P1). The P2/P3 follow-ups since then are a hub
change that reads stored machines when the screen's refresh failed and refreshes after removal, Add route decode
errors translated through `toPenPairingDecodeError`, and an inline Join retry using the current state. The iOS
Simulator pass on a Korean phone found the remaining Bot Home and draft strings above; each change has a test that
fails on the previous head.

Fix-forward (P2/P3, not done here): the inline Join retry should share the Join button's own conditions (board
summary present, thread not already a member) and use the 14-unit (44 pt) touch size. Shared
`packages/client-runtime` Bot diagnostics ("Not working", "Answers on …", "No open work") and
`new-task-context-presentation.ts` ("From main (remote)", "From PR #…") are still English.

`ConnectionsNewRouteScreen.tsx` stays at 1000 lines; the Pen route and hub helpers live in `penHubPairing.ts` so
React Compiler still compiles the screen (no value blocks inside its try/catch).

## RED -> GREEN

Board, against the `origin/goat2` board files with the new tests:

- reopen keeps recipient: `expected [ 'Alpha' ] to deeply equal [ 'Beta' ]`
- member left: `expected [ 'Alpha' ] to deeply equal []`
- double send: `expected "vi.fn()" to be called once, but got 2 times`
- late success keeps later text: `expected '' to be 'first, then more'`
- join cancel: `expected undefined to be 'Cancel'`; read-only: Join button still rendered; double join: called 2 times
- join refresh: `expected [ 'summary', 'join_thread' ] to deeply equal [ 'summary', 'join_thread', 'summary' ]`
- stable id: `expected [ 'uuid', 'uuid' ] to deeply equal [ 'stable-id', 'uuid' ]`

Pairing and Korean text failed first on: no `remember` call after Pen change-hub, `createMobilePenPairing` called for a
mismatched Add route QR, the approval sheet reopening on the same frame, the missing Settings path, and English
`New thread`, `Ask anything`, `Loading branches…`, `No threads in Studio` and Bot Home sections under a Korean translator.

Proof commands and simulator evidence are recorded in the pull request.

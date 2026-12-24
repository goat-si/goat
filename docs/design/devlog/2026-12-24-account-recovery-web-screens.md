# Account recovery screens on web and desktop (issue #7089, PR C)

## Goal

A person who changes computers is warned before a sign-out that would lock the new one out, and a new computer that waits
for or was refused by the others always shows a way on. Work class C4 (account trust, a destructive reset). Branch
`feat/7089-c-account-recovery-web` into `goat2`. The host and Pen side is in the two sibling changes of the same issue.

## Baseline & Audit Evidence

Baseline `d3b10e6e8c` (2026-12-24), read in the code at that commit and at the heads of the two sibling branches.

- A waiting join offered "Check now" and "Cancel" only. A refusal showed Pen's English text without its duration.
- The account store's clock stands still outside a pending sign-in, so a countdown on it would freeze.
- Dropping the browser's reset request does not stop Pen, which finishes a reset confirmed later.
- On the host a replace cancel can overtake an arm that still waits, and a fleet reset leaves an armed replacement in place.
- The replace status calls a move inactive after 30 minutes although the move goes on.

Independent plan audit before any product code: 0 P0, 8 P1, 9 P2. All P1 were accepted.

## Decisions

1. The reset lives in a store of its own, outside the join panel: it changes the join state while it runs. Its sign-in never
   enters the account store, whose polling would complete it as an ordinary one.
2. A 428 repeats the identical request, at least a second apart. The code's expiry counts only once the host still waits.
   Cancel tells the host to end the attempt; without that answer the outcome is shown as unknown.
3. An answer to the reset sign-in that offers a direct provider page or another intent is refused.
4. Ticking "main Hub" arms at once, so it also holds for an approval without a code. Arm and cancel go one after the other.
   Leaving the join or starting a reset withdraws it first.
5. A computer that has not joined yet cannot name the one it replaces. The finished card asks for it and arms again with that
   id, so the host still decides whether it may be removed. That check never moves the Hub, and it is offered only while the
   Hub is here, because the host looks at the chat channels only then.
6. Removing the old computer opens the existing decommission dialog for exactly that id. The typed device id stays.
7. Undo after a denial shows when the host lists the denial, and without a time when the host did not answer. A host that
   refuses or lacks the route gets none. It lasts ten seconds and waits while it is held.
8. An older host answers 404 or leaves fields out. Each part then hides, and support with the fleet ID remains.

## Review

Round 1 (independent, on `eac7ec0e4f`): 0 P0, 3 P1, 8 P2. The P1 were dead ends: an expired or declined browser confirmation
offered only the spent code, a computer unblocked in Settings came back with a card nobody could answer, and a replacement
that ended with a warning could not be checked again. All three and the P2 are fixed, each P1 with a test.

Round 2 (independent, on `662086db9b`): 0 P0, 2 P1, 4 P2. A reset that was applied without registering this computer led in a
circle; it now ends in an ordinary sign-in. The new check could move the Hub back without asking; it now only looks. Both have
a test, and the P2 are fixed too.

Confirmation (independent, on `5bb214a65a`): 0 P0, 0 P1, 5 P2, verdict GO. The P2 were messages and states around the check and
a blocked reset. They are fixed in the window after that review, with tests.

Last commit of that round (independent, on `a6dfa898ac`): 0 P0, 0 P1, 7 P2, verdict GO. The P2 are listed under Open Gaps.

Measured contrast then found three texts below 4.5:1 in dark: the invite field's placeholder (2.95), the destructive reset
button under the pointer (3.71) and "Sign out anyway" (4.32). They are fixed, and the browser test now measures every view.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/7089-c-account-recovery-web` | This entry | see the pull request |

## Verification Proofs

- Vitest `src/auth src/settings src/onboarding src/i18n`: all pass. Six deliberate defects (frozen countdown, Hub check on
  two missing ids, stale denied answer, cancel without the host, polling by `active`, parallel arm and cancel) each fail a test.
- Playwright `e2e/account-recovery.spec.ts`: 16 pass, light and dark, English and Korean, with the host's answers simulated.
- Typecheck, i18n, ratchets, discipline, flat check and the entry bundle budget: see the pull request for the final head.

NOT RUN: against a real host with both sibling changes, the deployed login service, two real computers, the packaged app.

## Open Gaps

- Rare orders of events around the check of a replaced computer: a move started from a second window can look like the check, a
  check whose answer is lost looks like a move, an unknown Hub leaves the check button without a message, and a request that
  overlaps the check can lose its busy state. None of them moves the Hub or removes a computer.
- If the Hub leaves this computer while the host checks, the host skips the chat channels and may allow the removal. The
  host should end such a check with a warning.
- After a reset with an unknown outcome, the messages for a rate limit and for an unsupported host still say that nothing
  changed.
- The replace status does not say whether a request only checks. After a reload the window shows a running check as a move,
  and a check that ran out offers the ordinary retry. A `preferMakeHub` field in the status would close this.
- The deny card's Undo covers account requests. The six-digit code join has no denial to take back.
- Reasons the host writes in a replacement's status are English prose and are shown as sent.

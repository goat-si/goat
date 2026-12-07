# UX bug audit (goat2_ux_bug_audit)

## Goal
A severity-ordered ledger of UX bugs a person sees in the GOAT 2 web and desktop renderer, with the safe UI-only
ones fixed in small PRs. Plan: [ux-bug-audit-plan.md](../ux-bug-audit-plan.md).

## Baseline & Audit Evidence
Baseline `48779df28a` (goat2), 2026-12-07. Captures through the fake host with Playwright chromium; screenshots kept
outside the repository.

- Aside research (coordinator request): NOT RUN, the Aside CLI on the lane machine reports account u0 signed out.

## Decisions
- Lead model renders and triages; terra auditors take one surface each and report ledger rows (read-only).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ux_bug_audit | lane UX | plan, ledger, UI fixes | (pending) |

## Verification Proofs
NOT RUN: all (audit in progress).

## Open Gaps
Ledger in progress.

# First-run provider setup and the rest of computer replacement (issue #7089)

## Goal

A person who opens GOAT for the first time gets one clear next step for every provider, whatever state it is in. A person
who changes computers is led through it on both computers: connect the new one, move the Hub, sign out the old one. No
screen on either path ends without something to do.

Work class C3 (web only: welcome, Settings > Providers, account join screens, Settings > Account). The account and Hub
actions already exist on the host and keep their contracts. No Rust, Go or wire change.

## Baseline & Audit Evidence

Baseline `b27963d2f4` (`origin/goat2`), 2026-12-24. Read from code at that commit unless noted. #7202, #7208 and #7218
already shipped the core of #7089: the pinned Hub move, short denials that can be listed and cleared, the fleet reset, the
sign-out warning, the ways on from a waiting or refused join and the invite dialog. This entry covers what they left open.

### Provider setup in the welcome (`apps/web/src/onboarding/welcomeProviders.logic.ts`, `WelcomeProviders.tsx`)

| State the host reports | What the person sees today | Gap |
|---|---|---|
| ready, sign-in `unknown` (gateways, agents that check on first use) | "Status unknown", never offered as the default | Dead end. Observed live on a lane machine: Codex behind a gateway reports ready with an unknown sign-in |
| installed, the check could not tell about the account (`warning`; Antigravity, Claude) | "Status unknown", "Set up" | Checking again changes nothing; the way on is a sign-in |
| switched off by the person | "Status unknown", "Set up" | The way back on is a switch inside the details page |
| probe running after a change (`warning`, "Checking") | "Status unknown" | Reads as a failure |
| installed and broken (`error`) | "Status unknown", "Set up" | No reason, no reinstall in the list |
| an account that needs signing in again; `expired` or `planRequired` (no engine sets these two yet) | "Connected", but missing from the default list | Contradiction |
| signed in, account paused or deactivated | "Connected", but missing from the default list | Contradiction |
| connected, no models | "Connected" next to "No agents are ready" | Contradiction |
| sign-in outside GOAT only | "Connect" opens a line under the whole list | Command and recheck are far from the row |
| not listed by the host, also when its build lacks the driver | "Status unknown", a guide link | No command, no recheck, no word that this version may not include it |

`FirstRun.tsx` (Settings > Providers with nothing added): "didn't find one" has no recheck, and "Add all" that fails halfway
leaves the page without opening the ones that were added.

### Computer replacement

1. `ReplaceComputerWizardModal.tsx` says "Approve the request here", but `AccountJoinDock` is drawn at z-index 905 and the
   dialog's backdrop at 1000. The request cannot be answered while the guide that asks for it is open.
2. The guide on the old computer is a fixed list. It does not notice that the new computer connected, cannot move the Hub and
   does not say when signing out is safe. The person has to find each step alone, which is how the Hub stayed on the old laptop.
3. `isLastApprover` is false while the fleet is unknown (`AccountSettingsPage.tsx`), so the warning disappears exactly when
   GOAT cannot tell.
4. "Unbind mesh" takes the account from every computer. Its question says that syncing stops, but not that nobody can then
   approve a new computer.
5. The refused screen shows the time left. It does not say why the wait is long (15 minutes, 2 hours, 24 hours), that the other
   computer can end it (Settings > Account, Blocked computers), or how long it can last when no time came with it.
6. The waiting screen does not say that a phone can approve only while one computer is on, so a person waits for nothing.
7. A new computer that connected without ticking "main Hub" is never asked again during the welcome.
8. `ReplaceProgressCard` still says "Replacement complete" and "ready to use" when the Hub has since gone to another computer.

## Decisions

1. One pure function, `welcomeSetupStep(entry)`, names the step. It replaces `welcomeStatus`, so the list, the default choice,
   the count and the guide face cannot disagree. Every step but `checking` and a named provider's `ready` has something to press.
2. Only `auth.status: authenticated` is a sign-in. The host derives `loginState: signed_in` for every ready row
   (`capability_manifest.rs`), so a ready provider with an unknown sign-in is `ready_unverified`: it can be the default, a
   confirmed one is preselected before it, and it is never called connected.
3. A row without version, CLI, path or models does not prove an install (the host's `install_known` rule), so a failed check
   there is `recheck` and shows no "Installed" badge. Where the install is proven and only the account is unclear, the row
   offers the sign-in first and the check second (`sign_in_check`).
4. A failure that a reinstall cannot fix is `attention`. Antigravity's installer refuses to run over a copy
   (`install_recipes.rs`, `self_updating`), so it gets the reason and the guide instead of a button that always fails.
5. Steps GOAT cannot do itself show the command, Copy and Check again in their row; without a known command, the guide link. An
   in-app terminal is not added: the welcome has no project or thread to open one in.
6. The guide on the old computer follows the fleet: connect, move the Hub, sign out. The person can name any other computer that
   is on. One that joined after the guide opened is chosen for them, and the choice outlives closing the guide.
   A computer that was there before is only a suggestion ("already connected"), and a chosen one that goes off is never
   replaced by another by itself.
7. "Done" for the Hub means `host_status.poolOwner` is ready on another computer that is on. The control record already names the
   new Hub when a move is accepted, before the copy is installed; until then the guide says "moving" and offers no sign-out.
8. Signing out is offered only when, besides that, the control record is healthy and keeps a majority of votes from computers
   that are on, without this one. The host's rule for removing a computer counts votes of computers that are off too.
   The ordinary Sign out button reads the same facts and warns in every case where the guide would not offer it because of the
   Hub or the record. The text says that chat channels and some routines may still run here, because
   this computer cannot check that.
9. The approval docks stay mounted once and draw into the guide while it is open (`approvalSlot.ts`, a portal). A second dock
   would have lost an answer on its way and running Undo timers.
10. With an unknown or stale fleet the sign-out warning shows and says that GOAT cannot tell. The test that expected the plain
    question for an unknown fleet changed with this decision.
11. The welcome's machines step offers the Hub move when another computer holds it. Continue stays the main way on.
12. Unbind keeps its one question. Only its text changes.

## Plan

1. Red tests: `welcomeProviders.logic.test.ts` (every host state above to a step), `WelcomeProviders.test.tsx` (action per step,
   default choice with an unknown sign-in), `FirstRun.test.tsx`, `AccountSettingsPage.recovery.test.tsx` (unknown fleet, guide
   steps, embedded approval), `AccountMeshJoinPanel.recovery.test.tsx` (denial rule, unblock, unknown time, phone line),
   `WelcomeMachines.test.tsx` (Hub offer), a card test for the Hub that left.
2. Code for each slice, then 9 locales.
3. Playwright: `welcome-popup.spec.ts` gets a provider state matrix, `account-recovery.spec.ts` the live guide and the refused
   screen, both light and dark, with the existing contrast check.
4. Typecheck, unit, i18n, ratchets, discipline, frontend and parity checks, entry bundle (baseline 4,642,612 B raw, 1,387,161 B
   gzip on `b27963d2f4`).
5. Independent code review, at most two rounds. The pull request stays open (merge freeze).

## Review

Plan audit (independent, on the first version of this plan): 0 P0, 6 P1, 8 P2, verdict GO with changes. All P1 were accepted.
They are decisions 2, 3, 6, 7, 8 and 9. The P2 on Antigravity repair, missing commands, the default order, a stale fleet and the
wording are in decisions 2, 4, 5 and 10 and in the table above. One P2 is open, see Open Gaps.

Code review, round 1 (independent, on `3580d49622`): 0 P0, 2 P1, 8 P2, verdict NO GO. The P1: the ordinary Sign out button
trusted the control record while the Hub did not answer or the record would lose its majority, and a manual sign-in outside the
three named providers lost its way to the details. Both are fixed, each with a test that failed on the reviewed commit through
the button. Seven P2 are fixed too. One is declined: the Hub offer in the welcome asks no second question, because the sentence
above the button already says what happens and the move can be cancelled before the copy starts.

Code review, round 2 (independent, on `65531997ae`): 0 P0, 0 P1, 4 P2, verdict GO. Both P1 are closed and an ordinary healthy
fleet gets no warning. Three P2 are fixed in `87517f5cd4`, each with a test that failed before: moving the Hub to a computer that
was connected before now counts as choosing it, the warning names this computer's vote only when it has one, and a failed
reinstall stands beside what the check says now. The fourth is older than this work, see Open Gaps. `87517f5cd4` itself had no
further review round.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/onboarding-replacement-hardening` | This entry | code at `87517f5cd4`, then this entry |

## Verification Proofs

All on `87517f5cd4`, on a Linux machine.

| Check | Result |
|---|---|
| `vitest run --project unit` | 1470 files, 10705 passed, 3 skipped |
| `vitest run --project unit-compiled` | exit 0 |
| `vitest run --project browser` for onboarding, settings, auth, fleet | 13 files, 27 passed |
| `pnpm typecheck` (web), `pnpm lint:oxlint`, `pnpm check:ratchets`, `check-discipline` | exit 0, 0 findings |
| `check-frontend`, `pnpm check:parity` | 0 new, 0 findings |
| `check-web-i18n` | 9 languages, 13125 keys, 0 missing, 0 problems |
| `check-entry-bundle.mjs` | passed, 4,647,852 B raw, 1,389,164 B gzip (base 4,642,612 and 1,387,161) |
| Playwright: account-recovery, welcome-setup-steps, welcome-popup, account-auto-join, onboarding-o1-pitfalls | 43 of 44 passed |

- The Playwright failure is `welcome-popup.spec.ts:126` (the Settings menu item is detached while it is clicked, after a reload).
  `account-auto-join.spec.ts:50` also fails at times. Six repeats of both tests gave 11 of 12 failures on `65531997ae` and 10
  of 12 with the web sources of the base `b27963d2f4`, on the same two lines. The cause was not looked into.
- No file under `crates/` changed, so `goat2-host-core` has the same number of lines.
- `scripts/disk-preflight.sh` found enough space (236 GB free) but exits 1 because kache and the OpenSSL headers are missing on
  this machine. The web checks above ran anyway. No Rust was built.
- NOT RUN: a live host, a real Hub move between two computers, the login service, the packaged desktop app, macOS and Windows,
  a screen reader, Rust tests, and CI.

## Open Gaps

- A request to connect that arrives while another dialog is open (the sign-out warning, the welcome) still waits behind its
  backdrop until that dialog closes. Only the replacement guide has a place for it.
- The old computer cannot check chat channels or routines with a webhook, event or script trigger before it signs out. The guide
  says so. The new computer's removal check does look at the channels.
- Whether the login service lets a new computer in after "Unbind mesh" was not checked. The text claims only what Pen does.
- Two computers that share no Hub yet: the guide waits for one when the other has just joined, and says there is nothing to move
  when both were there before. A host that sets up its first Hub very late could show the second text for a moment.
- The phone apps show neither the guide nor the new states.
- A voter that is not in the fleet's list of computers counts as off, so the sign-out warning can show once too often.
- French names Settings in two ways ("Réglages" and "Paramètres") in texts older than this work.

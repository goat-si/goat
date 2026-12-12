# Mobile onboarding, pairing, auth and files bug bundle

## Goal

Eight mobile E2E issues fixed in `apps/mobile` in one PR, each with a regression test that fails on the baseline
and passes after the fix:

- #5610 (P1) New Thread > Choose project is empty on first use while Library shows the host's projects.
- #5643 Setup checklist can never show "Set up Computer Use".
- #5634 (P1) Android: a pairing link opened while the app is stopped leaves the Pair sheet below the screen.
- #5609 Korean setup checklist header wraps one glyph per line at 200% text size.
- #5608 Android: Google sign-in with no enabled browser shows a raw Expo error.
- #5593 Android: returning through the launcher icon cancels Google sign-in.
- #5649 (P1) Add project defaults to an offline environment while a connected one exists.
- #5648 Files New folder: a prefilled `<dir>/` keeps Create enabled, and the sheet stays open after a deep link.

Class C4 overall (#5608/#5593 change the Google sign-in flow; PKCE, state checks, single-use handoff and "no token
polling before a verified redemption" must hold). The other slices are C2/C3.

## Baseline & Audit Evidence

Baseline `origin/goat2` a08afd3be7 (2026-12-13). All findings below are inferred from reading code on that commit,
matched against the issue reports.

- #5610: `apps/mobile/src/draft-route-flow.ts:9-25` marks the root new-task flow active only when a draft `Thread`
  route is the top Thread route. `AdaptiveWorkspaceLayout.tsx:573-576` opens `NewTaskProject` directly when the
  destination has no project, so no draft route exists. `new-task-flow-provider.tsx:132-149` then returns
  `projectScopes: []` (gate added by the perf change 4a9c664cde), and `NewTaskRouteScreen.tsx:252` builds its rows from
  those scopes. `selectProject` (`NewTaskRouteScreen.tsx:314-368`) already works without a draft route.
- #5643: `MobileSetupChecklistSection.tsx:147-150` passes `computer_use: { applicable: false }`, and
  `packages/goat2-client/src/onboarding/checklist.ts:82` drops inapplicable steps. A phone can read the host's Computer
  Use status through `serverEnvironment.computerUse` (`server.checkComputerUse`; GOAT 2 phone policy allows
  `ComputerUsePermissions { machine: None }`, `crates/goat2-host-ws/src/ws/phone_policy.rs`), and the machine page
  `SettingsEnvironmentDetail` already shows that host's Computer Use readiness.
- #5634: `App.tsx` `appLinking.getInitialURL` returns the OS URL, so a cold `<scheme>://pair?pen=...` becomes the
  initial navigation state with `Pair` (an Android native formSheet, `Stack.tsx:981-992`) mounted in the first frame.
  The warm path (Linking `url` event -> navigate action) works in the report.
- #5609: `MobileSetupChecklistSection.tsx:196-216` always lays the title column and the Show/Hide button side by side.
- #5608: expo-web-browser 58.0.6 rejects `openBrowserAsync` with `NoMatchingActivityException` ("No matching browser
  activity found"); `MobileAccountSignInCard.tsx:359-362` shows `sanitizeMobileAuthError(err)`, which keeps that text.
- #5593: expo-web-browser's Android auth session (`_openBrowserAndWaitAndroidAsync`) resolves `dismiss` as soon as
  the app becomes active again, so a launcher return is indistinguishable from Back. `MobileAccountSignInCard.tsx:340-344`
  then throws the flow away.
- #5649: `AddProjectScreen.tsx:168-191` selects the route's requested environment even when it cannot create
  projects, ahead of a connected one.
- #5648: `NewFolderSheet.tsx:94` enables Create for any non-blank text; `lib/newFolder.ts:49-58` accepts a trailing
  separator, empty segments and `.` in nested mode; the screen-local `Sheet` has no tie to its screen's focus.

## Plan

Revised after A-gate round 1 (gpt-6.1-terra xhigh, VERDICT FAIL: 3 P1, 5 P2; all folded below).

| Issue | Change | Regression test (RED on baseline, GREEN after) |
|---|---|---|
| #5610 | `draftRouteFlowProps` also reports `pickingProject` (a `NewTaskProject` route sits in the root stack at or below the focused index); `NewTaskFlowProvider` builds `projectScopes` and subscribes to thread shells when `active \|\| pickingProject`. Draft creation, branch/status queries and outbox work stay behind `active`. Prompt links read the same scopes (`usePromptLinkResolver.ts:312`), so they stop reporting a missing project too. | `new-task-flow-provider.test.tsx`: a real `StackRouter` state Home -> navigate NewTaskProject (no draft route) fed through `draftRouteFlowProps` gives the host's project scope; popping the picker empties it again; `draft-route-flow.test.ts` covers picker under AddProject, picker popped, draft Thread route. |
| #5643 | Checklist reads `serverEnvironment.computerUse` for the first connected machine while the checklist is not dismissed (or is reopened). Pure `computerUseChecklistSignal`: applicable once a status for a supported platform has arrived; done when the host reports `tools: "available"` (setting on and driver ready; a host without `tools` falls back to `running`); a first check that fails or reports platform `other` hides the step (a host that does not serve the permissions check fails it, the web's capability rule); skip honoured. The section remembers the same computer's last status, so a failed refresh keeps the row. The row opens `SettingsEnvironmentDetail` for that machine. Done means "agents can use it", not only "setting on", because the phone cannot flip the GOAT 2 setting and the machine page explains what is missing. | `MobileOnboarding.test.tsx`: pending row (2 of 4) navigates to that machine; tools available -> done; unsupported or failed first check -> hidden; success then a failure with no value keeps the row, another computer's status is not carried over; dismissed checklist -> no query; first connected machine changes -> query follows. |
| #5634 | Android only: `getInitialURL` holds a cold pairing-sheet link (`pair`, `connections/new`) and returns the normal launch URL, so no formSheet is in the initial state (react-navigation/react-navigation#12911; its workaround is to navigate after mount). The held link goes to React Navigation's own `url` listener once the live container is ready (`navigationRef.isReady()`, checked again when the frame fires), after one frame and an idle callback: the path a warm link takes. A newer pairing link replaces the held one; the held link is delivered once; a remounted container is waited for again. iOS and warm Android unchanged. | `lib/coldPairingLink.test.ts`: Android cold pair link -> launch URL first; delivered once after ready + frame; listener before or after ready; duplicate `getInitialURL`; newer link while held; warm link after ready drops the held one; unsubscribe and re-subscribe; remounted container not ready yet; iOS and non-pair links untouched. |
| #5609 | Header measures its width, the action's natural width and the one-line widths of the title and the progress line (sum of `onTextLayout` line widths); it stacks (title + progress full width, action on its own row, same label/state/44pt target, same reading order) when the wider of the two cannot fit beside the action. Content measured, so translated labels and Android non-linear scaling are covered. | Pure `checklistHeaderStacks` cases plus component tests driving `onLayout`/`onTextLayout`: Korean-at-200% widths stack, default English widths stay one row, a progress line longer than the title stacks, no flip-flop between modes. |
| #5608 | `isNoBrowserAvailableError` classifies the Expo rejection (code `ERR_NO_MATCHING_ACTIVITY` or its message); the card shows a localized "no browser" message with what to do; the Google button stays as the retry; no token polling starts. | Card test: browser launch rejects -> friendly text, no raw Expo text, `redeem`/`poll` never called. |
| #5593 | Android `dismiss` with an unexpired device login keeps the attempt as a paused flow owned by its generation: Continue signing in reopens the same auth URL (same PKCE state, same device code), ignored while a browser is already open; while paused a deep-link callback for the redirect URI is taken by a listener, verified, and consumed once; Cancel, a new attempt, expiry (timer and on Continue) and unmount clear the flow and drop any later browser result or callback. Every path keeps: allowlisted redirect + constant-time state check -> one handoff redemption -> token polling. iOS `cancel` and every other no-callback result keep today's message. | Card tests: Android dismiss -> Continue -> verified callback redeems once then polls; wrong state -> error, no redeem, no poll; double Continue -> one browser open; late deep-link callback consumed once (a second copy ignored); callback after Cancel or after a new attempt ignored; expired -> timed out, no browser, no redeem; unmount while browser open -> no redeem; iOS dismiss -> cancel message; redeem rejection -> no poll. |
| #5649 | Caller fix. The flow exposes `selectedEnvironmentChosen` (a picked project or environment, or a reopened saved draft). `NewTaskRouteScreen` sends its environment to Add project when it was chosen, when it can answer, or when no environment is connected; an unchosen default that cannot answer (`offline`, `error`, `reconnecting`, `unsupported`) while another environment is connected is not sent, so Add project selects a connected one. An `available` default (a saved machine the 1-hop policy dials on demand, #4208) or a `connecting` one stays named. `AddProjectScreen` and its "blocks local add on a requested unavailable host" test stay unchanged. | `NewTaskRouteScreen.projects.test.tsx`: unreachable default + another connected -> no environment; chosen unreachable -> kept; available or connecting default -> kept; nothing connected -> default kept. Provider tests for `selectedEnvironmentChosen`. |
| #5648 | Create waits for a folder name after the folder the field started in (`newFolderNameReady`: `src/`, `src`, `./src//` are the existing folder); Return on such a name shows "Type the new folder's name after src/."; a nested name that names no folder (`.`, `./`) is refused, as the host and the web do. Names the host normalises (`a//b`, `./a/b/`, `src/new/`) stay the host's call: `folder_segments` (`crates/goat2-host-assets/src/files/file_io/create_dir.rs`) drops empty and `.` segments, so refusing them would refuse valid folders. `NewFolderSheet` closes on its screen's navigation `blur` only. | `newFolder.test.ts`: `.`, `./`, `.//.`, `.\.` refused; `a//b` left to the host; prefix-only names not ready; `NewFolderSheet.test.tsx`: `src/` Create disabled, Return shows the hint and sends nothing, `src/new` submits; blur closes once; focus and mount do not. |

New user-facing strings go into all 9 mobile catalogs; `apps/mobile/src/i18n/catalogs.test.ts` (mobile suite) proves the key sets and placeholders (`pnpm check:i18n` is the web check).

## Decisions

- #5649 (A-gate P1): the Add project screen keeps blocking on an unavailable requested machine (owner P0 2026-12-07,
  `NewTaskRouteScreen.tsx:182-186`); only the New Thread caller stops sending an unchosen offline default.
- #5593: Expo resolves Back and a launcher return both as `dismiss` on Android, so both keep the attempt open with an
  explicit Cancel. A deep-link callback is consumed only while a paused flow exists and only once.
- #5634: deferral only on Android; iOS keeps its cold-launch path. The native cause is the upstream Android formSheet
  initial-state bug; device proof needs an Android lane (below).
- #5643: done = host tools available, not only "setting on" (see table).

## Completion conditions

Ready PR to `goat2` with `Closes` for all 8 issues; mobile tests, `pnpm -r typecheck`, `pnpm check:ratchets`,
`pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2` green on the final
head; `ci:mobile` green on the exact final head; Release Hermes iOS Simulator screenshots of the changed screens
(coordinator lane) and an Android release run of #5634/#5593/#5608/#5609 (Android E2E lane).

## C-gate

Dual review of `a08afd3be7..42928fc115` (xai/grok-4.7 xhigh and anthropic/claude-opus-5-5 xhigh, read-only): both
VERDICT PASS, no P0/P1. Folded before publishing (fix forward, tests RED first):

- P2 (opus) #5649: an `available` default was treated as offline, which undid #4208's dial-by-route; now only
  `offline`/`error`/`reconnecting`/`unsupported` defaults are dropped.
- P2 (grok) #5643: a refresh that fails with no value hid the row; the section now remembers the same computer's last
  status (`AsyncResult.value` keeps a previous success too, but the section no longer depends on it).
- P3 (both) #5609: the progress line is measured with the title.
- P3 (opus) #5593: a callback link with another attempt's state leaves the paused attempt waiting instead of ending it.
- P3 (opus) #5634: readiness comes from the live container, so a remounted container is waited for again.
- P3 (grok): the Korean no-browser line uses 해요체 like the rest of the catalog.

Not changed, with reasons: `\\` stays a separator on the client as on the web (the host refuses it on Unix with a
sentence, as before); no App.tsx wiring test (the Android E2E lane covers cold links end to end); #5593's Continue reuses
the same auth URL, and whether auth.trygoat.ai accepts a second `/v1/oauth/google/start` for one state cannot be checked
in this repo, so the paused panel keeps Try again (a fresh attempt) beside Continue; `Closes #5634` and `Closes #5593`
stay as the coordinator asked, with the Android proof called out as pending in the PR.

## Verification Proofs

RED first: each new or changed test was run against the code before its fix and failed for the reported reason (#5610
picker scopes `[]`; #5643 "2 of 3 complete" with no Computer Use row, then the row lost after a failed refresh; #5609
header never stacks, then a long progress line ignored; #5634 five Android cold-link cases against a pass-through of the
old `getInitialURL`, then delivery to a remounted container before it was ready; #5608 raw
`ExpoWebBrowser.openBrowserAsync` text; #5593 ten paused-attempt cases, then a foreign-state link ending the attempt;
#5649 Add project pushed with the offline default, then an `available` default dropped; #5648 Create enabled for
`src/`, no close on blur, `.` accepted).

Gate set, run on the final head after the C-gate folds and the rebase onto `goat2` (exact head SHA and results in the PR
body; Node 26.12.1 on this Mac): `cd apps/mobile && vp test run --project unit --project react` (includes
`i18n/catalogs.test.ts`), `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`,
`pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`,
`pnpm --filter @goat2/oxlint-plugin test` + `pnpm lint:oxlint`, `@goat2/client` + web/mobile core parity,
`@goat2/features`, `node scripts/check-surface-parity.ts --base origin/goat2 --head HEAD`, and the browser/mobile e2e
harness tests. Before the folds, the same set passed on `42928fc115` (mobile: 1059 files, 9810 passed, 1 env-gated skip).
`mobile-file-lines-over-1000` stays at 26: the project list moved to `features/home/useHomeProjectScopes.ts`.

NOT RUN: Android release runs (no Android SDK or AVD on this machine or a free mesh host; handed to the Android E2E lane:
cold, warm and background pairing link with code visible and one host request; launcher return during Google sign-in,
then Continue -> signed in, which also proves auth.trygoat.ai accepts the second start; no-browser sign-in; Korean 200%
checklist). iOS Simulator Release Hermes boot and changed-screen proof (this Mac has only the Command Line Tools;
coordinator lane, after the PR is Ready).

## Open Gaps

1. Android release proof for #5634, #5593, #5608 and #5609 (Android E2E lane).
2. iOS Simulator Release Hermes changed-screen evidence (coordinator lane).

# Native iOS agent parity, pass 12

## Goal and baseline

Implement the agent and workflow parity fixes on base `9fde5b50013555760a280fbb9c6446754f73e28a`.
RN references at `5c2b8db0bd6720604ea6f78c48abfe60409068b2`:
`apps/mobile/src/features/threads/ThreadAgentsSheet.tsx:175`,
`apps/mobile/src/features/threads/ThreadWorkflowGroup.tsx:66`,
`apps/mobile/src/features/threads/threadAgentsPresentation.ts:130`,
`apps/mobile/src/features/threads/SubagentRow.tsx:76`,
`apps/mobile/src/features/threads/SubagentStatusDot.tsx:6`, and
`apps/mobile/src/features/threads/SubagentStopButton.tsx:58`.

## Evidence and decisions

- The pending-only workflow selection regression failed before the fix: one test, one failure,
  selecting `queued` instead of `working`. The same test passed after the workflow change.
- Before the destination fix, `ThreadAgentsRenderingTests` observed 16 child builders in two
  renders; `ThreadAgentsPreviewTests` found four missing child targets.
- Status color follows RN's adaptive sky, emerald and rose (Tailwind 600 in Light, 400 in Dark) and the muted
  foreground for stopped (`SubagentStatusDot.tsx:6-18`). The worker first used the theme accent for working, which
  is magenta or green in some themes; the lead replaced it with RN's fixed values (`agentToneHex`, red-first:
  one test, six failures, then passing).
- Row details require core binding producers for provider driver, branch, folder, memory grant
  ceiling, current memory access, and its reason.

## Verification and open work

- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed after the final test-class rename.
- `swift test --filter 'ThreadAgents|AgentAwareness|ThreadBackgroundWork'`: 44 tests, zero failures,
  one snapshot skipped because its output directory was not configured.
- `swift test`: exited 0 with 2,056 XCTest tests, 48 skipped and zero failures, and 354 Swift Testing
  tests passed. A previous run's wrapper failed to retain the exit status; the corrected rerun supplied it.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: zero findings.

NOT RUN: simulator capture (the lead owns the simulator); a live one-second timeline tick was not
observed by the rendering regression, which renders the roster twice.

## Lead rows and final checks (branch goat2_nt_ios_s6k_pass12)

Rows closed in this branch, RN at `origin/goat2`:

- P12I-04: rows gate child navigation by route name (`canOpen(.thread)`), so no row builds a thread screen per tick.
- P12A-03: Preview agents point at existing Preview threads and machines, and carry drivers and row details.
- P12A-04: the 54 pt band is reserved only while the capsule or a status shows (`ThreadDetailScreen.tsx:914-919`);
  scroll-to-end alone floats. Unit-tested; every Preview thread has device, browser and agent counts, so the
  idle state cannot be shown in the demo.
- P12A-05: Agents and Background work close with a neutral trailing button (`ThreadAgentsSheet.tsx:179-188`).
- P12A-06, -07, -09: phase tone and counts, row status colors and metadata, and the Stop alert (above).
- P12A-08: queue hidden on `goat2-remote:` threads, readiness from loaded content, scroll-to-end selection haptic.
- P12A-10: a base status keeps the capsule while background work moves to the card (`floating-working-status.ts:515-519`).
- P12I-05: one Preview device and browser client pair per process. P12I-06: Agents and Background work open on
  the resolved machine.
- P12A-01: RN's base status has no working case (`ThreadDetailScreen.tsx:814-883`), so the capsule correctly shows
  no "Working" label. Connection, Stop/Force stop, held, Starting, child input and Pi need snapshot inputs the
  client does not provide yet; background work is wired.

Checks on the merged head (trunk `5c9f9d827f`): `swift build --build-tests -Xswiftc -warnings-as-errors` passed;
`swift test` 2,120 XCTest, 50 skipped, 0 failures, and 362 Swift Testing passed. GOAT Dev iPhone, Debug
`GOAT2NativeDev` with `-goat-preview-demo`: thread capsule, background capsule and Agents sheet in Light and Dark.

NOT RUN: iPad; keyboard plus pending-card position (waits on the composer lane's #6702); live host producers
for agents and background work (`LiveGoatCoreClient` from #6568 does not implement them and
`DeferredLiveGoatCoreClient` does not forward them).

## Pass 13 and 14 rows (branch goat2_nt_ios_s6l_pass13)

- P13G-01: Background work rows open a thread only for subagents (RN `threadExecution.ts:814`), play the selection
  haptic, read as one VoiceOver stop, and check the route by name in render and the exact route on tap (P14C-03).
- P13G-02: the background label measures against the 760 pt chat column (RN `layout.ts:34`).
- P13G-04/-05: the toast's spinner is not a VoiceOver stop, Close is RN's 48 pt `IconButton`, the toast mounts on the
  screen column and comes first in VoiceOver order, and Open PR opens the URL outside the app without an in-app route.
- P14B-05: Link, Unlink and Watch PR change the Git status revision; Commit, Push, Pull, the header quick actions,
  the confirmation and the branch and worktree actions already did.
- P14C-01: closed on #6719 (`8b6d56aca5`). P14C-02: Queue, previews and side chat open on the resolved machine.
- P14C-04: an agent row without a model reads "Not reported" (RN `subagentDisplay.ts:79-83`); a failed detail is
  the adaptive rose.
- P12A-08: Agents child open plays the selection haptic; a loaded empty thread is ready (RN
  `threadContentPresentation.ts:22-25`). Still open: the iPad thread inspector (shell lane).
- Keeper walk of #6719: (1) the toast is reachable by VoiceOver on M3-A (`ThreadGitToastAccessibilityTests`, passes
  with the toast on the feed or on the column, so it guards the route rather than proving a fix) and a tap on Open PR
  opens the pull request; Phone Use's `observe()` omits the toast over a scrolled feed (backlog P2). (2) RN dismisses
  a success toast after 5 s even with Open PR (`use-vcs-action-state.ts:28,55-60`); native matches. (3) Demo agents
  open their own child threads with their own feed and no agents; the device and browser counts follow every thread
  by the Live Surfaces lane's design. (4) A background Stop interrupts the demo's working agents in the open list.

NOT RUN: iPad; live host; the band move (waits on #6702).

## Band reserve, menu lift and pass 16 (branch goat2_nt_ios_s6m_band)

- P16N-03: a failed workflow member's error uses the failed tone, rose, on one line (RN `ThreadWorkflowGroup.tsx:270-274`).
- P16N-02: the column keeps the band's coverage above a pending card (`pendingTopReserve`, #6702), so with the keyboard
  up the band sits at the card's top edge below the header. An open find bar adds its own height, so it and the band
  never overlap. An open '@' or '/' menu lifts the band by its height plus 8 pt (RN `composerPopoverLift`,
  `ThreadDetailScreen.tsx:1180-1197`); the menus publish their height (`ComposerPopoverHeightKey`).
- Find field: VoiceOver reaches the find bar's controls over the feed. Phone Use's `observe()` leaves the bar out when
  feed rows lie behind it and lists it otherwise, as with the Git toast (backlog P2).

Device run on GOAT Dev iPhone, Preview demo, trunk `fa7adac74b` against the branch:

- Before: with the keyboard up, the pending card and Find open on M3-A, the find bar covers the band's device and
  browser counts. On Direct Tailscale the open '@' menu draws over the band.
- After: the find bar, the band and the card stack without overlap, and the band stays below the header. The card's
  own cap shrinks by the reserve, so with the keyboard up its Submit row sits at the keyboard edge inside the card's
  scroll view (#6702's cap). The band sits 10 pt above the '@' menu, and the menu's Files row is listed as an element.
- Phone Use refused the card's custom-answer field and the composer by ref with `target_covered` while their
  coordinates were free; point taps worked (backlog P2 entry).

Checks on `b47103d987`: `swift build --build-tests -Xswiftc -warnings-as-errors` passed; `swift test` 2287 XCTest,
66 skipped, 0 failures, 379 Swift Testing passed; GOAT Dev iPhone `ThreadGitToastAccessibilityTests` and
`ThreadBandReserveTests` 6 tests, 0 failures; generic iOS Simulator build with `-warnings-as-errors` succeeded;
`check-discipline` 0 findings.

NOT RUN: iPad; live host; Dark "before" captures (the before set is Light only).

### Pass 17 on #6761

- P17D-02: the Find bar focuses its field when it appears and on every later open, as RN `autoFocus`
  (`ConversationFindBar.tsx:120-123,161`). Red first on GOAT Dev iPhone: `testTheFindFieldTakesFocusWhenTheBarOpens`
  failed both assertions (no first responder) on the pre-fix build and passed after.
- P17D-04: S8 clips the card slot to its frame (its follow-up). This lane keeps `pendingTopReserve` and the band
  placement and does not clip the feed: RN's thread header is transparent with scroll edge effects on Liquid Glass
  (`Stack.tsx:94-95`), so RN's feed also scrolls under the header glass.
- P17B-08 (View PR falls back to the browser from the header) waits for S10's #6747 on the trunk.

Checks on the merged head (trunk `8938b40785`, with #6735): strict build passed; `swift test` 2311 XCTest, 69 skipped,
0 failures, 401 Swift Testing passed; GOAT Dev iPhone `ThreadGitToastAccessibilityTests` and `ThreadBandReserveTests`
7 tests, 0 failures; generic iOS Simulator build with `-warnings-as-errors` succeeded; `check-discipline` 0 findings.

### Pass 18 (branch goat2_nt_ios_s6o_pass18)

- P17B-08 landed with #6772: View PR from the header falls back to the browser through the Git bridge's
  `openExternalURL` (RN `useOpenPullRequest.ts:31-36`).
- P18B-06: the feed states without a scroll view (loading, failed, empty) clip to the feed's room
  (`ThreadFeedNonScrollingContent`), the scroll-to-end circle alone keeps its room above a pending card, and the band's
  room grows with the capsule under larger Dynamic Type sizes. S8's pending slot is a scroll view, which clips.
- P18B-07: with an approval card, an open '@' or '/' menu lifts the band only past the card (RN takes the larger of the
  card's coverage and the menu lift, `ThreadDetailScreen.tsx:1186-1197`). The slot is measured as the gap between the
  feed's bottom and the composer's top.
- P18B-08: the Find field selects its query when it takes focus (RN `selectTextOnFocus`, `ConversationFindBar.tsx:162`).

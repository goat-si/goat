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

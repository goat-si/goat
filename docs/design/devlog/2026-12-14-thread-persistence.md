# Thread persistence

## Scope and baseline

At `f9f9aaaad904edd0e6a557cadf46bc2fb2727ed6`, model choices already survived reconnect through
`crates/goat2-contracts/src/model.rs:22–36` and `crates/goat2-thread-store/src/fold/event.rs:101–103`.
The earlier option shape is covered by `packages/contracts/src/modelSelection.test.ts:16–20` at
`bd37d35b333b06b79ef3de8c69716730300e1510`. Thread persistence is a new opt-in.

## Design decisions

- Keep ordinary reasoning and service preferences intact. Advertise the switch per model and
  validate support at dispatch. Preserve a deliberate off choice when support changes.
- Pause targets one owned run. Only confirmed engine interruption creates a resumable card.
  General Stop, a completed turn racing Pause and process loss must never offer this continuation.
- Resume is explicit and consumes the observed pause once. The host verifies the current session
  and input state again before admission. No prompt or attachment replay and no automatic retries.
- Keep goal and permission controls independent. Do not pass the switch to new chats or children.
  Show the owner’s published state on the shared desktop renderer and on paired devices.

## Verification

The base ratchet check passed with 91,391 of 91,495 permitted host core lines. The initial frame
roundtrip failed because the control was unknown. The independent design recheck cleared all five
blockers covering completion races, foreign turns, inheritance, session clearing and phone reload.

NOT RUN: Release and simulator certification remain separate from the source checks.

## Implementation and checks

On `5568d331ec613e5bcc3dd3419563e88955539705` the implementation spans the model option
and closed control frame (`1bf9ce3eed1`), paired shell (`af253e0de36`), web and mobile
(`ff564ef4051`, `d4f32fafa0d`, `8b96d9714dd`), model selection and routing
(`02f12193da2`, `0307b96815b`), engine (`135ebc3e71d`) and actor. The command partition
moved unchanged except for the new operation. Host execution owns the final eligibility check.
The default is off. Use the composer or model panel, or press Cmd/Ctrl+Alt+P in the focused
thread. Pause interrupts the current turn. Resume sends one new continuation in the same
session. Existing queued messages keep their own queue controls.

Observed during integration, with fake sessions and isolated data:

- `cargo test --locked -p goat2-contracts --test roundtrip` passed 47 tests. Generated artifacts
  passed six checks. `cargo test --locked -p goat2-thread-store --test active_run` passed five,
  including the initially missing pause ID after restart. The driver test binary passed 17
  persistence cases, including foreign turns, pending steer, real interruption and lost replies.
- The phone operation scope, peer routing and closed remote frame tests passed, as did the
  scheduled and forked thread inheritance checks. Clippy with all targets and warnings denied
  passed on an integration snapshot of the fourteen affected crates.
- `pnpm --filter @goat2/client test` passed 2,448 tests. Four affected client runtime suites passed
  101. The focused web suites passed 158. Mobile passed 2,270 tests including compiler, color
  coverage and locales after supplying the missing parent model in side chat fixtures.
- Chromium exposed a stale subscription cursor after a live change. The composer now checks
  the last event in the matching epoch too. The two theme flows and the narrow keyboard and
  command palette flow passed. The design reviewer inspected eight light and dark captures
  with zero blocking findings. These captures exercise the shared renderer using seeded data.
- Workspace typecheck, web translations, lint and ratchets passed during integration.
  The first size check caught three files above the limit. Dedicated keyboard and palette tests
  and a compact import resolved it without raising caps. `node scripts/check-discipline.ts
  f9f9aaaad904 HEAD` reported zero findings on the implementation commit.

NOT RUN: paid provider execution, packaged desktop launch, cross-machine live mesh,
Release simulator, full CI and release. The coordinator owns final mobile evidence.

## Review follow-up

The first code audit of `9b6d34544058` identified three races. Two host regressions
failed before `cfa131f8f30` and passed afterwards. A stalled continuation can no longer
become an ordinary input on Retry. The finish write compares the run's original selection
to the locked card before recording a pause. `ca7a2a9b751` stores the whole turn setting
in the existing allocation after Clippy caught the size increase. In `1d2324d1c06`,
a cold continuation waits for the bounded goal read and an unknown result blocks it.
The focused engine integration run passed 21 tests including delayed and invalid answers.
The host run passed 16 including goal and queue regressions. In `fb3bfff1704`, Stop
remains available during a pending pause request. The web label distinguishes an explicit
stop, and the keyboard and both theme scenarios passed in Chromium.

## First-frame regression and base integration

The CI merge of `73d0ce4f4a0a` with `935f1d0038f5` exceeded the compressed split
thread and terminal drawer caps by 1,840 and 4,207 bytes. The same sizes reproduced
after integrating `76835563cc73` in `53b32cda932`. The shared renderer now includes
the persistence indicator, control and thread state. The command palette action was
already deferred. Two closed search views were still reached through static imports
from the palette frame, and every composer loaded the voice model manager.

Keep the palette frame, shortcut handler, microphone and persistence controls available
at startup. Move the two search views into the existing preloaded palette body and
fetch voice management on demand through the retryable dialog loader. The graph
check caught both eager search imports before the split. The unchanged entry check
then measured 2,912,383 and 2,955,810 bytes gzip. Chromium passed all eight persistence,
search and add-project cases, including keyboard focus and Escape in both searches.

The base also added 22 host core lines, putting the combined change 11 over the cap.
Move provider eligibility and the shared stale-session refusal to the existing
persistence policy in host ports. Preserve both the single-use warmup regression
and the persistence test module in the engine suite. Focused runs passed 22 engine,
16 host and 5 policy tests, 237 web tests and 2,297 mobile tests.

NOT RUN: packaged desktop, paid provider session and Release simulator on this revision.

## Composer visibility follow-up

At `aa81ac96fc89` the web composer showed an inactive button and the mobile
model control included the off value in its generic trait summary. Both were
reproduced in tests. Only supported models now offer the switch, including
inside the effort popover. The composer shows persistence only while enabled.
The mobile model label and accessibility summary leave status to the separate
banner. Thread settings and the attachment menu still offer opt-in.

The shortcut and palette now use the focused pane's registered action even
when the button is absent. The palette checks the original pane, thread,
model and toggle state again before applying the change. Tests cover a locked
or replaced pane, both toggle directions and restoring the original effort.
The two theme runs show the effort picker, active thread and confirmed pause.

NOT RUN: Release simulator verification is scheduled separately for the new head.

The focused suites passed 197 web and 2,283 mobile tests after the visibility
change. At `2350204e2fc4` the separate action exports changed generated chunk
imports and the media feature measured 18,538 bytes gzip. Sharing one registry
export for registration and lookup restored it to 18,433 bytes. The existing
CI bundle script passed without budget changes. The split thread measured
2,912,102 bytes gzip and the terminal drawer measured 2,955,532 bytes.

## Streaming regression in the web composer

Release run `49271562906` reported a regression after `b84fd89571f`. On
`d236f43eac01`, the first test in
`apps/web/src/perf/timelineStreamingRenders.browser.test.tsx:148` reproduced
523 renders for ten deltas, including ten each for the composer and primary
button. React's commit diagnostics showed changes to the drop handler, send
element and live action. The picker stayed stable.

At `806d17b01888`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx:733`
builds the shortcut scope when the ref attaches. The compiler now caches
the drop handler and live action input. This alone reduced the count to 463.
Line 949 passes the new-thread toolbar directly, avoiding a new empty spread
when the terminal handler changes in an existing thread. The persistence
lock, selection, status and shortcut cleanup are unchanged.

Observed with `pnpm --filter @goat2/web exec vitest run --project browser src/perf/timelineStreamingRenders.browser.test.tsx --reporter=verbose` on the
fix before commit. All three passed, with 373 renders for ten deltas and zero
for the composer, primary action, banners and history control. A temporary
probe with the demo provider and Running persistence status also measured
373 renders. No test thresholds changed.

NOT RUN: The coordinator owns the release CI rerun after merge.

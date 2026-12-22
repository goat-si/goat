# Desktop preview: shared auto-attach, crash recovery, coordinates, drag, inline PDF (PR-BU-1)

Base: `041eafec55` (`goat2`, includes `78084f57a0`, #7050). Class C4: secret redaction and the debugger session change.

## What was wrong

| Area | Symptom |
|---|---|
| Auto-attach | A screenshot turned `Target.setAutoAttach` off and detached every iframe session while observation still counted on them. |
| Cross-process frames | `Page.getFrameTree` and `DOMSnapshot` leave out frames of other processes, so `hasOutOfProcessFrames` never said yes in real Chromium and those frames were never read. |
| Screenshots with iframes | The box over an iframe disappears once the iframe is shown. The geometry check took that for drift and refused the screenshot. |
| Motion | Any move over 0.5 px between the two mask checks refused the screenshot, in the page helper as well as in main. |
| Coordinates | Elements of same-process iframes kept their own document's coordinates, scroll was ignored for cross-process ones, and snapshots are in device pixels (2x on a Retina display) while boxes and input are CSS pixels. |
| Crash | After `render-process-gone` the tab still said `Success` and debugger commands never answered. |
| Drag | `mouseMoved` did not name the held button, so Chromium never started an HTML5 drag. |
| PDF | `/pdf/<id>` addresses, `application/x-pdf` and a viewer element in a closed shadow root on a fenced site were not recognised. |

## Decisions

- **One switch, leases.** `AutoAttachCoordinator.ts` owns `Target.setAutoAttach` per debugger and is exposed as `BrowserControlSession.autoAttach`. Observation, screenshots and recordings hold leases. The last release detaches and turns it off. A recording's paused mode wins while it is held, and frames that waited for it are resumed when it ends. Commands of a state change go out in one turn, so no lock is needed. A debugger detach ends every lease.
- **Dropped sessions.** Observation still detaches sign-in, payment and opaque frames, deferred while another lease may use them. Frames that are only small, hidden or past the caps now keep their session: Chromium attaches a frame once, so a widget that opens later would otherwise never be read.
- **Bounded reads.** A cross-process frame gets 2 s, all of them together 6 s. A stuck one is reported as omitted.
- **Motion.** The page samples every frame and reports the box swept by each secret, grown by the last step. Main paints the union of both checks and the sweep, and pads boxes inside an iframe that moved. Still refused: more than 64 CSS px, a box that came or went, a changed viewport or scale, a content change, motion during a gap of over 100 ms between samples, or motion with no sample at all. Style and class writes count as motion because they can only move what is already masked.
- **Coordinates.** Snapshots are converted to CSS pixels once (`snapshotGeometry.ts`), with the scale from `Page.getLayoutMetrics`. All element bounds are in the tab's document.
- **Crash.** `RendererCrashRecovery.ts` drops the debugger at once, outside the session lock, and sets `LoadFailed` with code -1000. No debugger attaches until a document has loaded again. Agents see a new `generation` and `surfaceGeneration` with the existing `guest_replaced` reset, so no wire contract changes.
- **History.** The bounded waiter armed before `goBack()` and `goForward()` already existed. Added: it answers after 100 ms, instead of 5 s, when `beforeunload` keeps the page. Without that hold a retry could be cancelled by the renderer's late reply (seen under CPU load).
- **Removed.** `backgroundTabLifecycle.ts` had no production caller. Its unused instance, the module and its test are gone.
- **Host list.** `sensitiveOriginHosts.ts` is the union of the two former lists.

## Verification

- `apps/desktop` has no vitest; its suites run with `node --test`.
- `cd apps/desktop && node --test "src/**/*.test.ts" "scripts/*.test.ts"`: 2193 pass, 8 skipped, 8 failed or cancelled in `BrowserSession`, `compileCache`, `stopComputerUse` and `updaterAsarFs`. The same 8 fail on the base commit on this Linux machine.
- The new regression tests were run against the base sources: the bug cases fail there, the fail-closed cases pass on both.
- Probe of the production modules in Electron 45.7 under Xvfb, at scale 1 and 2 and page zoom 1.25: observed boxes equal `DOM.getContentQuads` for the top document, a same-process iframe, a cross-process iframe and an iframe inside it, scrolled and not. Observation survives two screenshots and a recording. A moving password field left no unmasked pixel in 12 captures at each scale, and a 400 px jump was refused. Crash, reload and observe worked.

NOT RUN: the packaged app, macOS and Windows.

## Known limits

- CSS transforms that scale an iframe are not applied to the elements inside it.
- A crash in a managed popup window is not turned into a failed state.
- Sign-in and payment frames that observation detached stay fully masked in later screenshots.

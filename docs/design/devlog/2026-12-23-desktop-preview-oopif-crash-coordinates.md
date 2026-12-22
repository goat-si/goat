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
  Between observes such a frame is let go as soon as it attaches or navigates there. The same check runs when an observe ends, for a frame that navigated meanwhile. Detaching happens after the event was handled: Electron 45.7 crashes with a segmentation fault when a session is detached inside `Target.attachedToTarget`.
- **Private pages stay private.** A capture has no record of a frame observation detached, so an iframe that stays masked now marks the page as sensitive. Otherwise a checkout page could get an idle poster after an observe.
- **Bounded reads.** A cross-process frame gets 2 s, all of them together 6 s. A stuck one is reported as omitted.
- **Motion.** The first check freezes the page: running animations are paused. A style or class write after that is measured in the mutation callback, before it can be painted, and an animation it starts is paused there. The page reports the box swept by each secret, and how far each iframe was from where it ended. Main paints the union of both checks and the sweep, and pads boxes inside an iframe by that distance. Every frame is measured again after layout and before its paint, from the first report of a fresh `ResizeObserver`. A box that has moved by then without a style write in between is refused, whatever is written later (one exception is under known limits). Also refused: more than 64 CSS px, a box that came or went, a changed viewport or scale, a content change, a scroll, and an animation a script started.
- **Pixels match the frozen page.** Chromium's compositor can run an animation past its paused time and keep showing that. The base leaks a column of pixels this way too. Before the capture, each paused animation is painted one frame away and then put back, which makes the compositor take the paused place. The step goes backwards when a cycle is about to end, so that the page gets no extra animation events. This adds four frames when something is animated and two otherwise. A top page that does not answer is refused.
- **Coordinates.** Snapshots are converted to CSS pixels once (`snapshotGeometry.ts`), with the scale from `Page.getLayoutMetrics`. All element bounds are in the tab's document.
- **Crash.** `RendererCrashRecovery.ts` drops the debugger at once, outside the session lock, and sets `LoadFailed` with code -1000. A debugger attaches again once a renderer runs. The tab stays failed until a load commits a document, so a reload that was stopped or answered with 204 does not read as the page that crashed. The secret fence of a tab survives a crash, because the guest and its history do. Agents see a new `generation` and `surfaceGeneration` with the existing `guest_replaced` reset, so no wire contract changes.
- **History.** The bounded waiter armed before `goBack()` and `goForward()` already existed. Added: it answers after 100 ms, instead of 5 s, when `beforeunload` keeps the page. Without that hold a retry could be cancelled by the renderer's late reply (seen under CPU load).
- **Removed.** `backgroundTabLifecycle.ts` had no production caller. Its unused instance, the module and its test are gone.
- **Host list.** `sensitiveOriginHosts.ts` is the union of the two former lists.

## Verification

- `apps/desktop` has no vitest; its suites run with `node --test`.
- `cd apps/desktop && node --test "src/**/*.test.ts" "scripts/*.test.ts"`: 2211 pass, 8 skipped, 8 failed or cancelled in `BrowserSession`, `compileCache`, `stopComputerUse` and `updaterAsarFs`. The same 8 fail on the base commit on this Linux machine.
- Probe of the production modules in Electron 45.7 under Xvfb, at scale 1 and 2 and page zoom 1.25: observed boxes equal `DOM.getContentQuads` for the top document, a same-process iframe, a cross-process iframe and an iframe inside it, scrolled and not. Observation survives two screenshots and a recording. Crash, reload and observe worked.
- Second probe, for the defects two rounds of independent review found. 80 captures per page and commit in Electron 45.7. Each cell is accepted captures, then how many of them showed an unmasked pixel of the password field.

  | The page | `041eafec55` (base) | `7bca6c36a7` | `2e6c25f7e4` | Now |
  |---|---|---|---|---|
  | Moves the field 40 px by a style write and back between two frames | 19, 0 | 80, 37 | 80, 0 | 80, 0 |
  | The same, 300 px | 20, 0 | 43, 18 | 0, 0 | 0, 0 |
  | Moves it 400 px by a stylesheet rule and back, with an unrelated style write | 18, 18 | 68, 46 | 53, 41 | 0, 0 |
  | The same, 55 px one way and 40 px the other | 17, 17 | 67, 39 | 60, 49 | 0, 0 |
  | Moves it 400 px by a stylesheet rule and back | 60, 42 | 62, 39 | 48, 39 | 0, 0 |
  | Restarts a CSS transition every 150 ms | 20, 1 | 78, 7 | 80, 0 | 76, 0 |

- The same probe on the current code: no unmasked pixel in 10 captures of a keyframe animation, or in 64 accepted of 80 captures of an iframe swinging by 10 to 60 px. A checkout page stays sensitive after an observe, and no payment frame stays attached between observes. After a crash, a stopped load, a stopped reload and a 204 leave the tab failed with a working session, and the next load recovers it.

- Independent review: round 1 on `7bca6c36a7` 0 P0 / 4 P1, round 2 on `2e6c25f7e4` 0 P0 / 1 P1, round 3 on `5f00d0d311` 0 P0 / 0 P1. After round 3 only a comment and this file changed.

NOT RUN: the packaged app, macOS and Windows.

## Known limits

- **Open P2 from round 3.** A page can move a secret after the last look: in the callback of a nested element its own `ResizeObserver` watches, through a stylesheet rule, taken back before the next frame. The review saw the whole field in 38 of 77 accepted captures when an unrelated style write followed, a page the base refuses, and in 45 of 79 without one, where the base leaks too (47 of 80). Next step: compare the boxes an `IntersectionObserver` reports for the painted frame with the swept ones.
- A capture of a page with a hidden or off-screen cross-process iframe takes about a second, because Chromium slows timers there. The base refuses those pages. The first check in a hidden window also takes about a second.
- A page that scrolls by itself during a screenshot is refused, as on the base. The caller's retry applies.
- A page that writes styles in every frame while a CSS animation runs is always refused, and so is one with a scroll-driven animation. The base refuses both too.
- CSS transforms that scale an iframe are not applied to the elements inside it.
- A crash in a managed popup window is not turned into a failed state.
- Sign-in and payment frames that observation detached stay fully masked in later screenshots.

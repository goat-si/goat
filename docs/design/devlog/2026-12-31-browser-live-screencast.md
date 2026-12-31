# A live view of a browser tab that moves evenly

A live view of a headless tab polled one capture after another. Each took about 80 ms and waited for the agent's own
call on the tab, so a page that scrolled was shown at 4 to 10 pictures a second, and not at all during a long call.

## Decisions

- A tab has one `Page.startScreencast`, owned by one task (`direct_cdp/ops_live/cast.rs`). It holds each
  acknowledgement back for 33 ms, runs while somebody watches and never takes the tab's call lock for a moving picture.
- Nobody watching stops the screencast. The upstream project withholds the acknowledgements instead. Stopping sends
  just as little and leaves no old picture for whoever comes back.
- A viewer that asks for a new look gets only pictures taken after that. Chrome's own number of a frame cannot tell:
  it is read when the frame is encoded, so a slow frame of an older start carries the new number. Its time can, with
  care: it is when Chrome expects to show the frame, up to a display interval ahead. So a new start waits 60 ms after
  the stop is confirmed, and frames timed less than 50 ms after the stop are not shown.
- A viewer opts in with `frameCap.maxFps` above 10 and the full 256 KiB a frame. Every other viewer keeps the polled JPEG.
- Chrome 160 refuses a second start, so every restart stops first.
- A page at rest is taken once more as a WebP that Chrome encodes, under the tab's call lock and never while a dialog is
  open. One over the size limit, or wider than its viewer, is sent as a JPEG of at most quality 85, because the image library writes only lossless WebP.
- The hub follows a cast for its viewers and reads the privacy gate before it asks for a picture, so nothing drawn before
  a gate change passes it. When there is no cast or no picture within a second, they poll for five seconds.
- The browser gives a tab back a moment after the hub knows. A picture marked as a person's is asked for once more before
  its viewers go back to polling.
- The line of a viewer is judged once for each picture that is sent. It was late when another picture had to give way
  since the one sent before. Three late ones in a row lower the JPEG quality from 65 to 40, twelve in time restore it, and two
  seconds lie between two changes. Counting each replaced picture instead missed a line that always loses half of them,
  and one short stall was enough to lower the quality.
- A cast has one quality for everybody, so one viewer whose line keeps up keeps it at 65. The sharp picture of a resting
  page stays as it is. Only the line of the machine that has the browser is judged: when another machine passes the
  pictures on, its own line to the viewer is not.
- The agent's input waits up to a second for the first paint of a page that is loading. Another document that takes its
  place meanwhile never gets the input, however ready it is. A person's input does not wait like this, but taking control
  waits for an agent's input that is under way, which can now be a second longer.

## Stack

1. The cast of a tab, without a viewer yet.
2. The settled WebP picture, and the hub that follows a cast.
3. The quality switch on a slow line, and the wait for a first paint.
4. Web and Desktop.
5. Text that appears on hover in recordings (G-28).

## Verification Proofs

Observed on Linux with Chromium 160, page of 1440x900:

- Raw protocol: 45 to 60 pictures a second moving, 57 to 60 on scroll, about 25 with an acknowledgement after 100 ms.
- `a_cast_moves_evenly_rests_sharp_and_ends_with_its_last_viewer` in an unoptimized test build, counted from the first picture: 44, 46,
  47, 56 and 57 a second, on a machine with a load of 20 on 16 cores. The rate is printed there, never asserted.
- The tests of the cast and of the hub that follows it passed 50 of 50 runs with every core kept busy, with the code of
  the second part of the stack.
- The test of older frames fails without the 50 ms margin, and without the check of a frame's time.
- The quality switch on a moving page in real Chromium, three runs: 44 to 60 pictures a second while low, and no gap above
  73 ms. The plain test page became only 4 % smaller. A full page went from 117 KB to 87 KB in the raw protocol.

NOT RUN: the quality switch over a real slow network.
NOT RUN: any of this on macOS or Windows. The wrong page size of Chrome on macOS is covered by a scripted browser only.

## Web and Desktop, 2026-12-31

At `bb7743ebc1`, `apps/web/src/preview-sessions/livePictureSource.ts:220` discarded binary WebP.
The recording loop in `apps/desktop/src/preview/captureRedactionPage.ts:753-761` moved existing masks
without checking for new CSS hover content.

- The full interactive view requests up to 45 fps from the connected host at 256 KiB. Other machines
  keep their polling limits, passive cards keep JPEG, and a local Electron webview still draws its page directly.
- As in GOAT 1 `916b5ccc1b2` at `packages/client-runtime/src/preview/serverBrowserStream.ts:513-563`,
  a slow decoder finishes the current picture and keeps only the latest one waiting. The displayed image
  owns the input mapping. Disconnects, private frames and tab changes discard pending work.
- The recording world checks hover changes across roots before paint, then follows generated text and animations.
  An incomplete scan or a mask it cannot place makes the frame private until a full check confirms recovery.

Observed on the implementation at `1e98ca5a77` against `bb7743ebc1`:

- `node --test apps/desktop/src/preview/captureRedactionGenerated.test.ts` passed 7 tests in Chromium.
  The recording test sampled hover, delayed fade, joined text and a closed shadow root without the host timer.
  It then checked refusal and recovery after a rotation that prevented placement.
- The focused Web Vitest run (unit and unit-compiled) passed 70 tests. The media ticket test failed on
  truncated JSON before the retry fix and passed with it. `node scripts/check-discipline.ts bb7743ebc1 HEAD`
  reported zero findings.

NOT RUN: end-to-end throughput against a live host, macOS or Windows.

### Review follow-up

The independent review of `bdaad6bc8d` found that a partial scan could commit text groups before
masking them, a delayed animation could join text after the pointer stopped, and lost frames could
strand a drag. At `72a84000d3` the recording page commits group changes only after covering them.
A drag keeps a release for its original tab. All other input still requires a displayed picture.

Observed with the extended Chromium test in `apps/desktop/src/preview/captureRedactionGenerated.test.ts`:
a delayed join inside a closed root, a class change and recovery from an exhausted scan each failed
the pixel check before its fix. The final run passed all 7 tests. The 70 focused Web tests also passed
with coverage of frame loss during a drag, including a pointer release racing teardown.

The follow-up at `cfdbdba139` covers two more cases from review of `cef4c0957a`.
A class change on a stationary trigger can reveal generated text on its sibling.
Inline text directly under a closed shadow root needs to be classified together inside that root.
Both failed the Chromium pixel check before their fixes. The same test advances a manual clock through
the host's decision and checks that the safe label reappears while the split value stays covered.
The generated-text suite passed 7 of 7 and discipline reported zero findings.

At `5363b0edda` the recording check also follows inherited CSS properties below an animation
target and compares visible runs when an intervening label disappears. The 7 Chromium pixel
tests passed after reproducing the missing masks both before and after the host decision.
The focused Web run passed 75 tests, including a pending toolbar action that survives a resize
but is cancelled by tab changes, private mode, lost capture or unmount. An over-budget scan
suppresses the picture until verification, which can repeat on a busy, large page.

At `aa921b8bf7` the initial read and the recording decision use the same inline boundaries.
Chromium reproduced a change between collection and first verification, a safe direct shadow
label remaining hidden, and an unrelated following digit invalidating a split-value match.
The fixture in `apps/desktop/src/preview/captureRedactionGenerated.test.ts` checks the same
pixels after approval. Its 7 tests passed. The first read now saves the ordered text nodes,
and the host evaluates light DOM and direct shadow text against separate snapshots.

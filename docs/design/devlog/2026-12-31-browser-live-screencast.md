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

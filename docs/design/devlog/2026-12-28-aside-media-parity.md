# Aside media parity

## Goal
A person can send images to Aside from GOAT 2, with or without words, and sees the images Aside makes or
captures in the chat timeline, on both transports of the `aside-acp` bridge.

## Baseline & Audit Evidence
Baseline `e6ee0462fe`, 2026-12-28. All findings below come from reading code at that commit, unless marked observed.

- `crates/goat2-aside-acp/src/server.rs:471` did not advertise `promptCapabilities.image`, so
  `crates/goat2-engine-acp/src/flavor.rs:977` never sent image blocks.
- `src/turn.rs` read text only and refused a prompt of images alone. `src/remote_stream.rs` dropped every image block of a
  tool result or reply.
- `crates/goat2-engine-acp/src/items/body.rs:489` reads ACP image blocks, but
  `items/projector/mod.rs:745` adds them to `DynamicTool` rows only. The bridge labels `browser_*` tools `fetch`, which
  becomes a web search row, so their images would still be lost.
- Observed: a tool result of 17 MiB ended the turn with `Message too long: 17826056 > 16777216` (the default frame limit).

## Decisions
- An update that carries images also carries `kind: "other"`. The engine merges it, and the row can show them.
- A named image (`media/...`) is asked for on the turn's own socket. Its tool call is reported once the image arrived, failed,
  or 10 s passed without any image arriving. Other frames go on meanwhile, and the end of the turn waits for it. The
  lane brief suggested 5 s. A 10 MiB image needs longer than that on a 20 Mbit/s link.
- Limits: 10 MiB an image, 8 images and 20 MiB for a message, a tool call and the named images of a turn. What does not fit is
  named in text.
- The CLI takes text only. The path notes GOAT writes stay as they are. An image that no noted file holds is written to a
  private temporary folder that is removed with the turn.
- After a CLI turn, only `u/<account>/sessions/<session>/artifacts/` is read, without following links. New or changed images are
  shown, videos are named by path. The folder is listed and read through one descriptor. In a session without a list from
  before the turn, the change time of a file tells whether it is new.
- At most eight tool calls wait for named images at once, and their images are shared, so memory stays bounded.
- Writes to the socket have their own task, so a slow peer holds up neither reading nor a cancel.
- `base64` is no dependency of this crate and `Cargo.lock` was out of scope, so decoding is a small function with its own test.
  `tempfile` moved from the dev dependencies, which leaves the lock file unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/aside-acp-image-prompts-and-media-display` | ASIDE-MEDIA | `crates/goat2-aside-acp` | see the branch (2026-12-28) |

## Verification Proofs
- The nine tests first written in `tests/remote_media.rs` and `tests/cli_media.rs` failed on the baseline and pass now.
- Without the wait branch in `remote_stream.rs`, `a_host_that_never_sends_an_image_does_not_hold_the_turn` fails.
- Review round 1 (gpt-6.1-terra, xhigh, on 3dbb6b7d63) found four P1 and three P2. All seven are fixed, each with a test
  that failed on that commit, except two: the listing through a link and the session without an earlier list have tests of
  the new code only.
- Review round 2 (the last, on dccb09d83e) found two P1 in the new writer task: a message still being written could reach
  Aside after the interrupt of a cancel, and a failed write could leave the turn waiting. Both are fixed after it, with
  tests that failed first, as is a P2 about images of a replaced result. No third review looked at these fixes.
- The two media test files passed 50 runs with every core busy on dccb09d83e. The unit tests and tests/remote_media.rs did
  so again after the fixes of round 2.

NOT RUN: a live Aside daemon or Remote Control relay on any system, a build or test on Windows or macOS, a visual check in the
web, desktop or mobile client, the whole workspace's tests.

## Open Gaps
- The shapes of the `media` request and reply come from the lane brief and were not seen on a live relay.
- Windows names artifact images by path only, since the shared link-free open has no Windows form.
- A turn with more than eight named images shows the first eight and says how many are missing.
- From review round 2, left as they are: a folder of more than 65536 entries is not read to its end; a read error in the
  middle of a listing counts as its end; a file rewritten with the same size and its old modification time is not shown,
  because the change time also moves when a person only opens a file on macOS; the 100 ms allowance for file times can
  show a file that changed right before the turn, in a session without an earlier list.

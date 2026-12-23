# Skip unchanged pixels

## Goal

A screen that did not change should cost little. A still window in live view is not encoded again on every tick. An
agent that looks again at a window or a phone can ask for no picture while it looks the same. A live browser frame
that is already small enough goes out as the browser made it. A phone screenshot over the cell's image budget is
re-encoded once or twice instead of up to six times.

Class C4 (privacy, tool contract). Base: goat2 at 3c7479401e.

## Baseline & Audit Evidence

Inferred from reading code at 3c7479401e unless marked observed.

- The macOS helper encoded and sent a JPEG for every tick of every live target (computer-use-helper/Frames.swift). The
  host dropped most repeats of a still window only after decoding them (live_frames/hub/delivery.rs).
- The host sends an identical frame again after 1000 ms, because a viewer calls its picture stale 3000 ms after it
  arrived. A second viewer of a running target does not start a new request. So a helper that never repeated a frame
  would show "not updating" on every still window and leave the second viewer without a picture.
- The desktop engine already fingerprinted every screenshot to notice a window that stopped painting, but did so on
  the driver's bytes, before the privacy verdict and before redaction (desktop/observe/read_steps.rs).
- reencode_to_fit walked a fixed list of six sizes and qualities (screen/phone_observe_image.rs).
- Observed: upload_guard's test resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling
  fails on the untouched base on the machine used here.

## Decisions

1. **Live frames.** The helper hashes the raw pixels (64-bit FNV-1a, row padding left out) after the session, private
   window and window identity checks that follow a capture, and before it encodes. It skips a frame equal to the last
   one it sent for that target, but sends it again after 750 ms, which stays ahead of the host's own refresh. Every
   refusal, closed window, failed capture and new request forgets the hash.
2. **Hash after redaction.** Screenshot fingerprints are made only of the picture that passed the privacy verdict and
   redaction. The old fingerprint for the paint-freeze hint moved there too. It reads the encoded bytes: equal bytes
   are equal pixels, so a change is never missed, and nothing has to be decoded.
3. **skipUnchanged.** app.screenshot({ skipUnchanged: true }) and phone.observe({ screenshot: true, skipUnchanged: true })
   answer { unchanged: true, unchangedFromImageRef } without a picture. The default is false. On the desktop the same
   crop, size and encoding must be asked for. The skipped capture still gets its own region, so points work.
4. **Only a picture the agent has.** The cell host remembers the newest picture of each window or phone that the running
   cell holds or an earlier cell of the turn attached, and passes that one reference on. A picture that was refused, left
   out of a result or lost with a failed cell is therefore never named, and nothing carries over to the next turn.
5. **What clears a record.** Desktop: every privacy or stop refusal of the window under any target of the thread, a failed
   delivery, a driver restart and the end of the run. Phone: every refusal, pause, withheld screenshot, the end of the run
   and ten minutes. The end of a run reaches both engines through Supervisor::finish_cursor_run, which the host calls
   when a run finishes. on_turn_ended clears too, but nothing in the product calls it. The end of a run on another machine
   is not announced here, and neither is that of a run whose log could not be written, so a timer in each engine drops
   every record ten to eleven minutes after it was made. A masked password field on a phone is no refusal: its redacted picture is compared.
6. **An older phone owner** refuses an observe that names the new keys. The call is then sent once more without them,
   in the steps of a batch too.
7. **Live browser frames** pass through when their JPEG header shows a width within the asked width and density, the
   bytes are within the limit and the file is complete.
8. **Phone budget.** The size is calculated from the length of a full-size JPEG. A PNG source is encoded once at full size
   first: calculating from the PNG's own length would shrink the copy far more than the budget asks for. A budget of at
   least 70% of that length is tried at full size with quality 60 before the picture is made smaller.

## Four-layer wiring

| Capability | Core | Contract | Cell and tool surface | Skills and tests |
|---|---|---|---|---|
| skipUnchanged, desktop | goat2-host-cua engine/shot_ingest.rs, desktop/bound.rs | call arguments of screenshot (untyped map) | prelude.js app.screenshot, app.observe; ShotOptions text | computer-use, workflows.md; shot_ingest_tests, shot_points_tests, protocol.rs |
| skipUnchanged, phone | goat2-host-screen phone_observe_image.rs, phone_screen_context.rs | remote_phone.rs observe keys | prelude.js phone.observe; phone topic text | phone-use, phone.md; phone_observe_image_tests, phone_port_tests_part2, phone_remote_tests |
| Live frames | FramePixelHash.swift, direct_cdp/ops_live.rs | none changed | none | FramePixelHashTests.swift, frame_cap_tests.rs |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| feat/cua-fast-2-pixel-hash-skip-and-zero-reencode-cdp | computer use speed lane | everything above | see the pull request |

## Verification Proofs

The counts for the final head are in the pull request. Run on macOS:

- scripts/test-computer-use-helper.sh
- cargo test --locked for goat2-host-cua, goat2-host-screen, goat2-host-skills, goat2-screen-cell, goat2-contracts and
  goat2-host-mcp-catalog. One goat2-host-screen test, named under Baseline, also fails on the untouched base here.
- cargo clippy --locked --all-targets for these six crates with -D warnings
- cargo fmt --all --check, scripts/check-discipline.ts, scripts/check-layers.py --manifests, scripts/check-ratchets.ts

NOT RUN: live Screen Recording of a real window, a real phone, Linux and Windows, the full workspace suite.

## Review

An independent review of 342abf9e2b found one P1: nothing in the product called the only code that cleared a record at
the end of a turn. Fixed with the run-end path in decision 5, tested through the supervisor. Its notes on batches to an
older phone owner, the full-size quality 60 try and the Shot type are fixed too. A second review found no P0 or P1. Its
P2, a run that ends because its log cannot be written and so kept its desktop record, is why the timer now covers this
machine's records as well.

## Open Gaps

- The records are kept per thread. A provider's own subagent that shares the thread may be told unchanged for a picture
  the other agent received. The answer names the picture, and a call without skipUnchanged always sends one. The older
  dedupe option behaves the same way.
- A cell that returns only again.unchanged of a picture it took itself does not attach that picture. Returning the
  screenshot object does. The result's note lists every picture that was left out.
- In live view the cursor travels with a frame. Over a still window it now moves about once a second at the shortest
  interval, before twice a second.
- The helper now encodes a live frame on its own queue, after the checks and the hash, so several large windows that all
  change are encoded one after another. Not measured.
- A live browser frame that passes through keeps the browser's quality of 90, also when the viewer asked for less. It
  stays within the viewer's byte limit.
- A viewer that asks for a frame every 750 ms or slower gains nothing from the helper's skip.

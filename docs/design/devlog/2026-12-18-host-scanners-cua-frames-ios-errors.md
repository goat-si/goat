# Host scanners, folded thread open, CUA frame reuse and physical iOS error fidelity (#6351)

## Goal

- A physical iPhone or iPad that refuses an observation says why: the sidecar's own reason reaches the agent and the
  person (sanitized), and a screenshot GOAT cannot release names its cause instead of `control_disabled`, which asks
  the person to switch on control that is already on (#6351).
- The usage ledger spends its CPU on the lines that can produce usage: Codex and Claude JSONL lines the parsers ignore
  are not parsed into a `serde_json::Value`, and Antigravity `gen_metadata` is read in pages instead of one SQL query
  per row.
- A folded desktop cold open (`subscribe_thread.foldSettledTurns`) does not lose older turns to tool output it then
  leaves out.
- A still window's live preview does not re-transcode or re-send the same picture.

## Baseline & Audit Evidence

- Base: `origin/goat2` `534cb24f` (observed with `git log` on 2026-12-18).
- Paths differ from the original plan (observed with `find`): the physical iOS backend lives in
  `crates/goat2-host-device/src/physical_ios/` (not `goat2-phone`), and the Antigravity reader is
  `crates/goat2-host-engines/src/providers/usage_ledger/antigravity_proto.rs` (not under `scanner/`).
- #6351 (issue comments, reported 2026-12-18): observe fails in the bundled sidecar with `transport_error`; GOAT maps it to
  `upstream_error` "Device operation failed" (`physical_ios/mod.rs:275` at `534cb24f` drops the message), and a
  screenshot becomes `control_disabled` (`physical_ios/native_backend.rs:631-632`).
- Read at `534cb24f`: `pixel_epoch` returns `None` for a privacy curtain (pause, emergency stop, a secret-fill hold) or
  shutdown, and every caller turned that into `control_disabled` (`native_backend.rs:631-639,659-661`,
  `native_backend_media.rs:53,239-240,392-393`).
- `scanner/read.rs:175-246`: every JSONL line went through `serde_json::from_slice::<Value>` before the provider parser
  looked at its `type`.
- `antigravity_proto.rs:33`: `GENERATION_PAGE_ROWS = 1` (one query per row), each blob copied into a `Vec<u8>`, every
  field of every message collected and the `gen_metadata` field list cloned.
- `ws/replay.rs` `scan_fresh_tail`: with folding on, the older turns' reasoning and tool lines counted against the 1 MiB
  budget although `fold_settled_turns` drops them afterwards.
- `live_frames/driver_source.rs:345` transcodes every PNG capture; `live_frames/hub/delivery.rs` fans every admitted
  frame out with a new `seq`.

## Decisions

- #6351, one new public code (additive): `privacy_curtain_active` (503, retryable), the code the phone stack already
  uses for the curtain. Every pixel refusal on this backend uses it: a GOAT curtain or hold, a curtain move during the
  capture, the device's curtain flag on a screenshot answer, and the device refusing a pixel read (`screenshot`, or
  `observe` asking for the image) with `privacy_curtain_active`. Shutdown is `sidecar_unavailable`, as
  `ensure_not_shutting_down` already reports. `control_disabled` stays for the control setting and for input and
  control calls (the web client treats it specially on input). The agent hint names the next step: observe, then
  retry.
- #6351, `not_observed` dropped after review. An agent observes through `screen.phone()`, which runs on a separate
  adapter sharing the daemon, so this backend cannot know whether an observation succeeded. A `not_observed` that
  fires after a successful observe would mislead just as `control_disabled` did.
- #6351, upstream detail (after two review rounds that found leaks in word-level sanitizing):
  `PhysicalIosError::public_detail` never repeats device text. For `upstream_error` it returns the message's leading
  error code only when it is one of a fixed list of known codes (`transport_error`, `method_not_found`, ...), and a
  fixed sentence from a static table of recognized diagnostics: Developer Mode off, not paired, locked, disk image,
  tunnel, usbmuxd, timeout, unsupported, and last the generic connection failure. The table is matched on the
  message after the code, with path-like words removed, so a socket path cannot decide the diagnosis. Only the first
  4 KiB of the message is read. Example: "Device operation failed:
  transport_error: The connection to the device failed." The observe receipt now carries `detail.reason` into
  `upstream_error` (it kept only the code), so the diagnostics see the device's words. The local HTTP error body gains an
  additive `detail` field. `public_message` is unchanged. Wiring this touched files next to the two named in the
  brief: `device/service_physical_ios.rs`, `device/agent.rs`, `physical_ios/{stream_proxy.rs,native_backend_map.rs,
  native_backend_uds.rs,native_backend_media.rs}`.
- Scanner: a borrowed typed peek replaces the brief's byte pre-gate. A byte gate cannot skip JSON validation without
  changing `malformed_lines_skipped` (pinned by `usage_ledger/tests.rs`), and it would need a fallback for a `type`
  written with a `\u` escape. Only JSON objects are peeked. Each is checked as UTF-8, then serde reads only `type`
  (Codex also `payload.type`, Claude also the session id) and skips the rest. The peek never changes parser state. A
  Claude line whose session id differs from the parser's takes the full parse, so the parser applies the change
  exactly as before, and only when the full parse accepts the line. Any line the peek cannot read (a non-string
  `type`, a duplicate key, a `payload` that is not an object, invalid JSON) takes the full parse, which decides. Other providers are unchanged. No new dependency (`memchr` was not
  added).
- Known difference (malformed count only, events and parser state unchanged): a skipped line that only the full parse
  rejects is no longer counted in `malformed_lines_skipped`. Examples are a number out of `f64` range or a lone
  surrogate escape inside an ignored field.
- Antigravity: 64 rows per page for `gen_metadata` (as for `steps`), blobs borrowed with `row.get_ref`, and a
  wanted-field decoder that applies the same depth, field-count and bounds rules as the full decoder.
- Folded open: an older turn's intermediate item (the fold's own rule) is charged nothing once the backward scan has met
  its run's `run.finished` with a checkpoint after it, and later its window's `run.started` names that run. Anything
  else is charged. A boundary that would end inside a window with uncharged lines is checked with them charged. The scan
  reads at most 4x the budget of older lines. Compact mode and unfolded replays are unchanged. The checkpoint closing the
  turn before the latest stays uncharged, as in the unfolded rule. `REPLAY_RULE` goes from 3 to 4 because the start
  of a folded fresh tail changed, so clients drop tails cached under rule 3 once.
- Out of scope, so not done: the open still decodes every scanned line in the thread store (`read_page_sized` returns
  decoded `LogLine`s). Skipping that decode needs a raw-line read in `goat2-thread-store`, outside this lane's files.
  Charging only kept bytes lets up to `max_turns` turns in, so a folded open may decode more lines than before (at most
  4 MiB of older lines). It does not cut open CPU by itself.
- CUA: a process-wide memo of the last 8 transcodes (byte-equal PNG and bounds, re-checked before insert) in
  `png_to_jpeg.rs`, with an 8 MiB cap per PNG. The hub skips a frame every viewer of the target already holds (same
  picture, size, viewport and cursor fields; same plan and gate generation; nobody told "no picture" since). It still
  re-sends at least every `PREVIEW_FRAME_STALE_MS / 3` (1 s), because the web client shows "not updating" 3 s after the
  shown capture. This needed one state field in `hub.rs` and `hub/tasks.rs`. The observe same-picture fingerprint
  (`read_steps.rs`) now reads eight bytes per step; the old byte-wise helper in `desktop/observe.rs` had no other
  caller and was removed. No Windows UIA code was touched.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this pull request's branch | host performance work | the four items above | `a27d773b` code head (2026-12-18) |

## Verification Proofs

Observed on 2026-12-18 on the branch.

- Red first, run at `aa7412d8` (the first implementation, before review): the base behavior was restored in the source
  files and the new tests were left unchanged.
  - #6351: the upstream-detail test (now `physical_ios_upstream_error_names_the_device_side_cause`) and
    `withheld_screenshots_name_their_cause_instead_of_control_disabled` fail (`left: "control_disabled"`).
  - Scanner: full parses 69 vs 8 (Codex) and 38 vs 3 (Claude). Antigravity page queries 155 vs 3.
  - Folded open: 5 turns open folded vs 10.
  - CUA: the unchanged screenshot is transcoded twice, and the repeated identical frame is re-sent.
  - The review rounds since changed some expectations: the upstream detail is now a known code plus a fixed sentence,
    and the scanner tests count 9 and 8 full parses because any peek error now takes the full parse.
- Independent review: `gpt-6.3-astra` (high, default tier), four rounds. Rounds 1-3 requested changes (sanitizer leaks,
  observe reason, curtain envelopes, `not_observed`, peek state, replay rule, memo), all addressed. Round 4 approved
  `cbd3f6b7` with 0 P0 / 0 P1; its two P3 notes and one P2 (unprefixed diagnostics) are fixed on the final head.
- Green on the final head: see the PR body for the gate commands and results.

## Open Gaps

- `goat2-phone` maps a daemon `observe` error envelope `privacy_curtain_active` to `PhoneError::ControlLocked`
  (`crates/goat2-phone/src/sidecar/uds.rs`), so that one path still reaches the agent as `control_disabled`. The fix
  belongs in `goat2-phone`, outside this lane's files.
- The folded open still decodes every scanned line in the thread store. A raw-line read in `goat2-thread-store` would
  let `scan_fresh_tail` skip decoding left-out items.
- The web live-view input refusal list (`apps/web/src/components/device/deviceStreamSession.ts`) does not know
  `privacy_curtain_active`; it shows the generic refusal for it.

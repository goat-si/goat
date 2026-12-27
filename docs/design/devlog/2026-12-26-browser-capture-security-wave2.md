# Browser captures: filled values past the text limit, one-step copies, pinch zoom, Korean labels

## Goal

A capture never shows a value GOAT filled, a password that a page copies and clears in one step, or a field because the
page is pinch zoomed. A picture says its own pixel ratio, and a contact sheet can be read when its labels are Korean.

Work class C4 (secret redaction).

## Baseline & Audit Evidence

Baseline `2b747c0bf534`, 2026-12-26. Observed on Linux x64 with Chrome 157.0.8103.50. Each case below was reproduced by a
test that failed before its fix.

- `apps/desktop/src/preview/CaptureRedaction.ts:808`: a page the setting shows as it is was searched for filled values only
  in the 256 KiB of text that were read. A value further down was shown. `RecordingRedaction.ts:444` had the same gap.
- A password set in a closed dialog, copied to visible text and cleared in one step after the masking decision was shown.
  So was one set and cleared through the `value` attribute.
- `redactPng` placed masks by the layout viewport. On a pinch zoomed page the picture shows the visual viewport, so masks
  missed their fields in agent and person screenshots.
- `crates/goat2-host-screen/src/screen/tabs/images.rs:338` copied the `dpr` of the browser's capture after the host had made
  the picture smaller. A 2880 px capture of a 1440 px page, delivered at 1280 px, said 2 where 0.8889 is right.
- `the_setting_decides_what_real_captures_hide` failed on Chrome 157: it gives a sandboxed iframe its own process. The
  secret in the frame was covered. The page around it followed the setting, which the test did not expect.
- The headless label list knew neither 패스코드 nor 패스워드, and the shared one not 패스코드 or "passcode". Neither knew
  `oneTimeCode` as a name.
- `contact_sheet.rs` has a bitmap font for ASCII only: every Korean character was a filled box, on every platform.

## Decisions

- **More text than is read and any filled value: the page is screened.** Checked again with every verification, so a value
  filled during the capture voids it. A page over the limit stays unscreened while GOAT has filled nothing.
- **Two traces tell of a one-step copy.** A script that sets a value cuts the field loose from its `value` attribute, also
  after the value is cleared. That is read from a copy in a document without scripts, so the page sees nothing. A field that
  was already loose is watched by `selectionchange`, which Chrome sends when a script sets a value. Then the page counts as
  hiding something: a text change in the same capture refuses it. A page that never touches the field is not affected.
- **The zoom is part of the measured geometry.** The page helper reports the visual viewport with the boxes. If it moves
  between the checks, a capture with masks is refused. Annotation crops go through the same code.
- **`dpr` is delivered pixels per CSS pixel**, as in `2026-12-26-browser-webgl-capture-metadata-sync.md`. The host keeps no
  ratio between captures.
- **The rule for frames that cannot be read did not change.** The test now has a readable frame, whose page must be screened,
  and the sandboxed frame, which must be covered with or without a process of its own.
- **Field names are decided by the rules, not in the page script.** `collect_redaction.js` only collects, so the new names are
  in `rules.json`, `sensitiveLabels.ts` and `direct_cdp/redact.rs`. That also covers observed text. The rule for
  `oneTimeCode` covers JSON keys and parameters too.
- **Hangul is drawn from strokes** in `contact_sheet_hangul.rs`: no font file, no new dependency, the same on every platform.
  Labels spelled in single letters, as macOS file names are, are put together first. The size of the sheet did not change.

## Verification Proofs

Linux x64, Chrome 157.0.8103.50, on `39cbce465b` unless noted. The commit after it changes only this file.

- Clippy with `-D warnings` on `goat2-host-screen`, `cargo fmt`, the ratchets, the discipline check, `git diff --check` and
  both TypeScript checks pass. `packages/secret-redaction`: 664 tests pass. `cargo test -p goat2-secret-redaction` passes.
- `cargo test -p goat2-host-screen` before the last test-only commit: 1261 passed, 1 failed, 1 ignored. The failure is
  `pixels_of_every_delivered_picture_click_drag_and_scroll_the_right_element`, which reached the 60 s limit of a cell on a
  busy machine. The baseline sources failed there in the same way at that time. On a quiet machine it passes with this
  change (81 s for the test). The test added last passes too.
- Desktop: 359 capture, recording and screencast tests pass, one file at a time. In a parallel run of all `src/preview` and
  `src/screen` tests, two timing tests failed on a busy machine and pass alone. Two `BrowserSession` tests were cancelled,
  as on earlier baselines with Node 22.
- Independent review of `ea7a6faef0` (Codex `gpt-6.1-terra`, xhigh): no P0 or P1. Its note on crops and pinch zoom led to
  the last test.

NOT RUN: macOS, Windows, a packaged desktop app, a pinch gesture in Electron (the zoom was tested in headless Chrome),
an older Chrome that keeps sandboxed iframes in the page's process, the other crates that use `rules.json`, the full CI suite.

## Open Gaps

- A field that was written before the capture leaves only `selectionchange`, which comes a moment after the change. A capture
  whose last check runs before that event would not see it. Not observed in the tests.
- For a field in a shadow root the event names only the document. Any selection change on such a page counts, so it can be
  refused without need if its text changes too.
- A value a page keeps in a script variable, or in a field that is never in the page, leaves no trace.
- Headless still refuses a screenshot of a pinch zoomed page that was moved sideways or down.
- Contact sheet labels in Japanese, Chinese or with emoji are still boxes.

# Browser screenshots: precise redaction, kept captures, retry and file extensions

## Goal

An agent that checks a clean page gets its screenshot. A page that holds a secret never shows it. A refused screenshot
says why without telling anything about the page. One failed screenshot does not take away the ones before it.

## Baseline & Audit Evidence

Baseline: `goat2` @ `9ec4b97e2f`, 2026-12-26. Observed in real Chrome unless marked otherwise.

- A page that changes text at every frame was refused `redaction_refused` although it holds nothing to hide. Any text
  change between installing the page helper and the host's decision was masked and set `hides` for good
  (`captureRedactionPage.ts:380`), so every later change refused the capture.
- **A part of a password field in a scaled iframe was left uncovered in a desktop screenshot.** `CaptureRedaction.ts` moved
  the boxes of a frame by the place of its iframe and ignored the iframe's scale. A password field draws dots, but the same
  boxes cover keys and card numbers in plain text. A rotated or mirrored iframe was accepted with its boxes in the wrong
  place too (that the field showed there is inferred, not measured).
- Headless masked every transformed iframe whole (`collect_redaction.js:60`), so clean pages came out grey.
- The headless collector left out an iframe's padding: boxes inside were off by it (read in the code).
- Both redaction paths took an instruction such as "do not write the door password here" for a password label. The
  headless path also matched "card" inside "discard".
- `cell_images.rs` dropped every screenshot of a cell that did not complete. So did `code_cell_images.rs`.
- Thread assets already have real extensions since #7426. `blob/io.rs` still named every file `.txt`, and a screenshot
  could only be saved to a `.png` path.

## Decisions

- **Early changes are held back, and only released when nothing was hidden** (lane). Dropping the flag would be unsafe: a
  change before the decision can be a copy of a password that is gone by then. The helper notes such changes. They count as
  harmless only if no field, no text drawn as dots and no other frame hid anything up to the decision, and if the text
  passes the same check as later changes. Otherwise they are masked as before.
- **What stays strict** (lane): a page that changes while it shows or hides a secret, a page with an iframe of another site
  that changes before it is read, and a closed shadow root found after a change.
- **Only a plain scale is mapped** (lane). Rotated, skewed, mirrored and 3D iframes stay hidden whole in headless. On the
  desktop they are refused when they hold something to hide.
- **The instruction exemption needs an empty field** (lane). A person can write a door code there all the same, so a filled
  field is masked. The instruction must name the secret itself: "비밀번호 (공백은 입력하지 마세요)" stays a password label.
- **The diagnostic is made of fixed words** (coordinator approved the contract change). An unknown word reads as `other` and
  its text is dropped. The desktop sends the field only to a host whose `host_status` has `screenRelayRefusalDiagnostic`,
  because an older host refuses a reply with a field it does not know.
- **Cells that end early keep their screenshots unless they filled a secret** (brief). This includes cells a person stopped.
- **A saved `.jpg` is encoded by the host from the masked PNG** (lane), so the browser request stays as it was.

## Verification Proofs

On the branch's working tree before its first commit, Linux, real Chrome.

- Red first: with each fix reverted in place, its tests fail (10 desktop cases, 10 in `goat2-host-screen` and
  `goat2-host-mcp-dispatch`, 1 in `goat2-thread-store`), and pass with it.
- Desktop: password fields in scaled, zoomed and nested scaled iframes are covered to the last pixel. Rotated and mirrored
  ones are refused. On the baseline a part of the field showed in the five scaled cases, and the other two were accepted.
- Headless: the same scaled cases, five other transforms that stay hidden whole, and clean canvas pages without any mask.
- `cargo test -p goat2-host-screen`: 1251 passed, 0 failed, 1 ignored.
- `goat2-contracts` (`generated`, `p3s_screen_relay`, `pr_card_state`, `dev_import`): 26 passed.

NOT RUN: macOS and Windows, a packaged desktop app, the other `goat2-contracts` tests, the full `goat2-host` suite.
The pull request lists the results on its final commit.

## Open Gaps

- A page with an iframe of another site that changes text before it is read is still masked and then refused if it keeps
  changing. Nothing tells whether that iframe held a secret at the time.
- A slotted iframe whose slot is in a closed shadow root is not mapped on the desktop: refused if it holds something.
- Desktop label rules do not know "card number" or the plural "passwords" by themselves. This is older than this change.
  Card digits are still found by their check sum. Next step: extend `SENSITIVE_FIELD_LABEL_PATTERN` in its own change.
- Two cases in `BrowserSession.test.ts` are cancelled on Linux, on the baseline too.
- The tool descriptions for agents still name only `.png` for `screenshot({path})`.

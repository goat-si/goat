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
  harmless only if no field, no text drawn as dots and no other frame was seen hiding anything up to the decision, and if
  the text passes the same check as later changes. A secret field that is not displayed, such as the password of a closed
  sign-in dialog or a form token, is enough to mask them: its value can be set, copied and cleared in one step, which
  leaves no trace. Otherwise they are masked as before.
- **With the `browserCaptureRedaction` setting** (merge of #7495). A frame the setting shows as it is may change to anything
  before the decision too, except to a value GOAT filled. Frames beside it that are screened keep the rules above.
- **What stays strict** (lane): a page that changes while it shows or hides a secret, a page with an iframe of another site
  that changes before it is read, and a closed shadow root found after a change.
- **Only a plain scale is mapped** (lane). Rotated, skewed, mirrored and 3D iframes stay hidden whole in headless. On the
  desktop they are refused when they hold something to hide.
- **The instruction exemption needs an empty field** (lane). A person can write a door code there all the same, so a filled
  field is masked. The instruction must name the secret itself: "비밀번호 (공백은 입력하지 마세요)" stays a password label.
- **The diagnostic is made of fixed words** (coordinator approved the contract change). The lists are closed: a reply with
  any other word is refused, so a new word needs a new capability. The desktop sends the field only to a host whose
  `host_status` has `screenRelayRefusalDiagnostic`, because an older host refuses a reply with a field it does not know.
- **One more try after a timeout, and its answer is final** (brief). A page that moves during that try is not tried again.
- **Cells that end early keep their screenshots unless they filled a secret** (brief). This includes cells a person stopped.
  They come as a completed cell would carry them. Pictures of a device or an app are not redacted in either case.
- **A saved `.jpg` is encoded by the host from the masked PNG** (lane), so the browser request stays as it was.

## Verification Proofs

Linux, real Chrome.

- Red first: with each fix reverted in place, its tests fail, and pass with it.
- An independent review of the first commit found two leaks that the baseline did not have. A password that was set, copied
  and cleared in one step before the decision was shown, and headless showed filled "private comment" fields. Four new
  desktop cases fail on that commit and pass now. The two Korean words are secret labels again.
- Later reviews found more, all fixed with a test that fails without the fix: a copied form token, also from an iframe, a
  password copied to a second place just after the decision, text drawn as dots for one step, and in headless an iframe
  that hangs out of a closed component which turns it. Headless now masks a frame whole when its size is not the one its
  ancestors explain, to a tenth of a pixel.
- Desktop: password fields in scaled, zoomed and nested scaled iframes are covered to the last pixel. Rotated and mirrored
  ones are refused. On the baseline a part of the field showed in the five scaled cases, and the other two were accepted.
- Headless: the same scaled cases, five other transforms that stay hidden whole, and clean canvas pages without any mask.

NOT RUN: macOS and Windows, a packaged desktop app, the other `goat2-contracts` tests, the full `goat2-host` suite.
The pull request lists the results on its final commit.

## Open Gaps

- A page with a closed sign-in dialog that changes at every frame is still refused on the desktop, as on the baseline.
- A value that is set, copied to visible text and cleared in one step leaves no trace. After the decision the baseline
  accepts such a copy from any field that is not drawn, a password field too (observed on the baseline), and so does this
  change. Before the decision the baseline masked every change. This change still does so beside a secret field that is not
  drawn or an empty field that asks for no secret, and where a style or a stylesheet may have drawn text as dots. A copy
  from a field that no rule calls secret is judged by its own text, as it is after the decision. A rule that a script adds
  to a stylesheet and removes in the same step is not seen, and neither is a field that comes and goes in an iframe before the helper is in it. Next step: note
  values as they are set, which needs a hook in the page.
- A page with a stylesheet of another site that cannot be read, and that changes a class and a text in one step at every
  frame, is still refused, as on the baseline.
- A same-site iframe that hangs out of a closed component which turns it without changing its size is not noticed in
  headless, as on the baseline.
- A page with an iframe of another site that changes text before it is read is still masked and then refused if it keeps
  changing. Nothing tells whether that iframe held a secret at the time.
- A slotted iframe whose slot is in a closed shadow root is not mapped on the desktop: refused if it holds something.
- Desktop label rules do not know "card number" or the plural "passwords" by themselves. This is older than this change.
  Card digits are still found by their check sum. Next step: extend `SENSITIVE_FIELD_LABEL_PATTERN` in its own change.
- Two cases in `BrowserSession.test.ts` were cancelled in some Linux runs, on the baseline too.
- The tool descriptions for agents still name only `.png` for `screenshot({path})`.

# Direct browser backend: observe, logs, PDF and screenshot reads

## Goal
An agent that reads a page through the direct CDP backend gets each thing once, where a person sees it, and a query never
tells more than the delivered page does. Logs name what they cannot hold, a PDF tab says it is one, and a screenshot
hides every text the page itself draws as a secret.

## Baseline & Audit Evidence
Baseline `b647ab1ddfa` (2026-12-27). Observed there with the new tests, each red before the change:

- `pierce.rs` matched a query's name and text on closed shadow content before redaction. A query for part of a password
  returned the row that echoed it and a wrong guess returned nothing. In the open page name and text were not matched at all.
- Closed shadow boxes were document positions in layout pixels, so they were wrong on a scrolled page or a scaled display.
- Five hosts of `apps/desktop/src/preview/sensitiveOriginHosts.ts` were missing from the Rust list.
- `observe.js` listed every `<option>` and every element inside an editor, put script, style and hidden text into names,
  dropped transparent native inputs and visible children of hidden elements, and never reported `occluded`.
- `sinceTimestampMs` was accepted and ignored. Canceled requests were logged as failures.
- Text drawn as dots was unmasked where its element has no box of its own (`display: contents`) or it paints outside it.
- Review round 1 found that a role query dropped rows before redaction, so half of a password split over two elements came
  back unmasked. `scope`, `interactiveOnly`, `fullPage: false` and a lower element limit did the same.
- Review round 1 found that `aria-labelledby` could read the uneditable part of a sensitive editor into a button's name.
- Review round 2 found three more edges of the same rule: a scoped read left closed roots and cross-origin frames out before
  redaction, a secret could straddle the 4,096th element, and generated text was joined with `::before` behind the children.
- Found on the way: text that sits directly in an open shadow root was never collected, so a card number there was
  visible in a screenshot. Fixed in the same collector.

## Decisions
- Every observation is read 256 elements past the default cap and redacted whole. The extra elements are never delivered. Filters, the query (with the desktop's rule,
  `filterObservationByQuery`) and the caller's limits take rows away after that. The page and the closed shadow reader no
  longer see the query, so a role query on a page past 4,096 elements finds what is among the first 4,096 and says it is cut.
- Closed shadow boxes need the scale of `Page.getLayoutMetrics`. Without it the observation is refused: a wrong box
  would send a click elsewhere. Pages without a closed root never ask for it.
- An attached Chrome tab does not get `Runtime.enable`. The page can see it, no history can mask what was logged before,
  and the extension detaches idle tabs, which turns it off without a word. Its logs carry `consoleUnavailable: true`.
- `occluded` means that painted layers (positioned with a background, a dialog, a frame) hide every sampled point of the
  part in view. A transparent layer hides nothing. One walk spends at most 2,048 hit tests, later elements stay unmarked.
- An editor's `contenteditable=false` parts keep their buttons, because pages put their tools there. Inside a sensitive
  editor nothing is listed.
- Labels are read raw to judge whether a field is sensitive and as visible text to name it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/browser-w3-direct-cdp-observe-perf` | WAVE3-BROWSER-B2 | this entry | see the pull request |

## Verification Proofs
PROOFS

## Open Gaps
- NOT RUN: a headful Chrome that shows its PDF viewer. Headless Chrome downloads a PDF, so the frame tree and the recorded
  type are covered by scripted answers.
- NOT RUN: a real display at 2x. The scale is covered by a scripted snapshot, the scroll offset by a real page.

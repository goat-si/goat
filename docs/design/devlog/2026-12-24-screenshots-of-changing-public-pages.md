# Screenshots of public pages that change by themselves (#7091)

Base: `5e107bed94` (`goat2`, includes #7080 and #7085). Class C4: secret redaction.

## Goal

`screenshot()` and `observe({ screenshot: true })` work on a public page that updates text, animates or scrolls, such
as `https://trygoat.ai/ko/`. A page that shows a secret is still masked or refused.

## Baseline evidence (observed 2026-12-24, Electron 45.7 under Xvfb, production `prepareCaptureRedaction`)

- The live page still failed on the base: 2 of 15 captures refused at the top and 2 of 15 further down. Nothing on it
  was masked in any capture. It has no email or password field today, only radio buttons, a slider and canvases.
- The check that refused is `domMutatedSinceFreeze` in `captureRedactionPage.ts`: any text, child or attribute change
  between the first mask check and the one after the pixels voided the screenshot, whatever the change was.
- Ten of eleven public fixture pages were refused in 25 of 25 captures: a ticker, a waitlist form with a ticker, appended
  rows, a moving slider, a placeholder typed letter by letter, a script-started animation, a style written every frame,
  a page that scrolls itself, changing titles, an API page with an `sk-` example and a ticker.
- The eleventh, a still page with `<input type="email">` and a `mailto:` link, was never refused. The field rules are
  not the cause and did not change.
- The headless Rust path (`crates/goat2-host-screen/src/direct_cdp/ops_screenshot.rs`) turns page scripts off before it
  captures, so it has no such trigger. `goat2-host-cua` has no browser redaction. Both read from code, no Rust change.
- Two leaks on the base, found by the new tests: a shown field that holds a key for one frame, and a closed shadow root
  attached while the page is frozen. Both screenshots were taken.

## Decisions

- **Judge a change by what it shows.** The helper notes every changed text run and every shown field whose description
  changed (`captureRedactionChanges.ts`), in the mutation callback, which runs before the change can be painted.
  `verify()` returns the notes and main judges them with `decideFrame` (`changesAreHarmless`). Anything it would mask
  refuses the capture. The notes survive a thaw, because what was noted may have been painted. They are bounded at 256 Ki
  characters.
- **Not judged means masked, and refused while frozen.** That covers an added or removed field, iframe, object or embed,
  a change inside masked text or an editable element, a change in a tree that is out of the page, an attribute other than
  style or class of a masked field, a changed value of a text field, typing into a shown field, a replaced document, a
  node that came from another frame, a page with a form whose inputs hide DOM methods, and any exception.
- **The whole inline run is read**, also after something was removed, blanked or hidden, once with its hidden parts and
  once as it is seen. New attribute values are judged as text, as a stylesheet can show them.
- **Noted blocks and shown fields are read again** once in every frame, before its paint, and at every check. A stylesheet,
  an attribute nothing watches or a checkbox can join two harmless blocks, and a label can start to describe a field.
- **The rule, and what it gives up.** The base refuses every text change, whatever it shows, and it shows the same text
  once the page stands still. A page may tick only if some of those changes are let through. So the measure is not "what
  the base refuses" but "what the base would mask on a page that stands still". A page that hides nothing and shows a
  password or a code in no known format as plain text is accepted. The base shows it too once the page stands still. On
  a page that never stands still, such as one with a fast counter, the base never showed it. That protection was an
  accident of the refusal and is gone.
- **Nothing is judged once the tab hid something.** Changes are then masked before the freeze and refuse after it, as on
  the base. This lasts for the capture. It starts with masked text, a masked field that may hold a value, a field that
  held a value when the helper first saw it and is gone, emptied or hidden when main decides, a change that cannot be
  judged, and a field or frame that comes or goes. Main refuses noted changes of one frame when another hides something,
  was not read, is not shown or navigated. Comparing changes with masked values was tried and dropped, as it always misses
  a variant (review round 2). An empty field in a closed dialog and `<input type="hidden">` do not count.
- **Before main has decided, nothing is judged.** Text that changes between the install and the decision is masked and
  counts as hiding something. This costs captures of pages that change many times a second.
- **Partly typed secrets.** A page that types a secret shows most of it before a rule matches. At the end of a text, and in
  and after each word that could be part of a secret, main asks the shared ruleset whether the text would go on into one.
  It tries a few endings, completes card numbers of 15 to 19 digits, and looks for the start of filled secrets. There is no
  second list of patterns, but the choice of words is a filter for speed. Bounded at 400,000 characters per check.
- **Values that need no second look:** a slider, radio button, checkbox or colour field holds no text, and the value of a
  button is an attribute, which was noted.
- **Shadow roots.** The page cannot see a closed root. One found while frozen refuses the capture. An open root of an added
  element is read before its first paint. An element taken out of the page that can have a root is looked into by main
  (`DOM.describeNode`), as the root stays with its element, up to 2,048 of them.
- **Motion matters only where something is masked.** The helper reports drift apart from content. Main accepts drift in a
  frame only if nothing in it, rendered or not, and nothing in a shown frame below it is masked. A hidden empty field
  counts only if it would be masked in sight. `<input type="hidden">` does not count, as it is never drawn.
- **Fail closed by default.** Without `captureRedactionChanges` the helper refuses every change, as before. Live recording
  does not use it. It does get the new `plain` list of `decideFrame`: a hidden empty field that is harmless in sight too
  stays shown when it comes into view, where it was masked until the next decision before.

## Verification (Electron 45.7, Linux, production `prepareCaptureRedaction`)

60 captures per page on the final code, accepted on the base and now:

| Page | Base | Now |
|---|---|---|
| `trygoat.ai/ko/` top, further down | 55, 57 | 60, 60 |
| `trygoat.ai` | 55 | 60 |
| `linear.app` | 0 | 60 |
| `tailwindcss.com` | 28 | 60 |

20 captures per page: `vercel.com`, `developer.mozilla.org` and `github.com/login` (its field masked every time) 20 and 20,
`stripe.com` 0 and 0.

Fixture pages that change every 40 ms, 60 captures, none accepted on the base: a counter 49, a waitlist form with a counter
46, added rows 46, a slider with its label 41, a typed placeholder 35. These vary from run to run (26 to 57 in three runs).
Pages that only move: 60 each.

- Ten hostile fixture pages, 40 captures each on every version: no unmasked pixel of the secret in any accepted capture. A control page
  shows that the detector finds one.
- `CaptureRedactionChangingPage.test.ts` runs real headless Chrome. It also passes on the capture module bundled with the
  minifier options of `scripts/bundle-main.ts`.

NOT RUN: the packaged app, macOS, Windows, a Retina display.

## Audit and review

- Plan audit, on the first draft: 0 P0, 4 P1, 9 P2. The P1s are fixed.
- Review round 1, on `2ae188975b`: 0 P0, 5 P1, 6 P2. A known shadow root that changed out of the page, an exception in the
  callback, nodes from another frame, a masked item replaced by its plain text, and typed secrets whose rule needs a
  delimiter.
- Review round 2, on `b1433dd825`: 0 P0, 3 P1, 5 P2. A shadow root whose host left before the page was read, short or new
  values of masked fields copied into text, and typed American Express numbers and addresses inside code. The second one
  led to the rule that nothing is judged while the tab hides something. It replaced the comparison with masked values.
- Review round 3, by a new reviewer, on `0208627927`: 0 P0, 4 P1, 4 P2. Text copied before the page was read, a masked
  field that came and went, frames that were not read, and typed card numbers after a dash or a filled secret inside a
  sentence. The first three led to the lasting mark above. The review also found a pattern with quadratic cost.
- Review round 4, by the reviewer of round 3, on `0336dce166`: 0 P0, 3 P1, 3 P2. What a page hid when the helper was
  installed and took away before main decided, the same before the helper reached a frame or a shadow root, and card
  numbers before an underscore or after `order1-`. Early masks are never dropped since then.
- Review round 5, by the same reviewer, on `3bff39691d`: 0 P0, 2 P1, 4 P2. Halves of a key joined by a style change outside
  their block, and a label that starts to describe a field. The reviewer listed the pages the base refuses only because
  something changed separately, found none that should block, and agreed with the measure above.
- Confirmation of the round 5 fixes, on `4265e94a1e`: 0 P0, 1 P1, 3 P2. The same join inside a component that was added
  during the capture. Fixed with the line the reviewer named and tried, and their three cases as tests. The reviewer asked
  for no further round, so the commit after it was not reviewed again.
- Each P1 was a page that shows a secret the base masks or refuses. Each has a test that failed before its fix.

## Known limits

- **Wider than before:** the open P2 of `2026-12-23-desktop-preview-oopif-crash-coordinates.md` (a page moves a masked
  field through a stylesheet in a second round of its own `ResizeObserver` callbacks and back before the next frame) was
  hidden by a refusal when the page also changed text. Such a page is now judged like one without the text change.
- The first 11 digits of a card number, and up to ten letters after `Bearer`, `Basic`, `sk-`, `npm_`, `hf_` or `gsk_`, are not taken for the start
  of a secret, as counters and prose look the same.
- The value of an `<input type="hidden">` that a page copies into text is judged by the rules only, so a short code passes.
  The base refuses the change and accepts the same text at rest. Most forms carry such a field.
- A page that clears a password before the helper is there, in the same task, or in a closed dialog without an event before
  the page is frozen, and later shows it as plain text, is judged by the rules only.
- Two halves that a page joins in a late `ResizeObserver` callback and parts again before the next frame are not seen.
- A capture of a page that changes thousands of elements at once is slower, as their text is read again in every frame. In
  review, a counter directly in a `body` with 5,000 paragraphs took 3.3 s instead of 1.1 s. It is read half as often since.
- Some ordinary words are refused when they change, as they look like the start of a secret: a UUID, an IBAN, a number of
  12 digits. The base refuses every change.
- A page that changes text during the set-up of the capture, a few milliseconds on a small page and about 165 ms on one
  with 300 components, is refused if it changes again during the capture.
- Still refused, as on the base: changing text on a page that masks something, for example an API page with an example key
  and a live counter, or a sign-in page with a ticker. Also a page that masks something, even off screen, and writes
  styles in every frame while an animation runs (the Stripe home page, for its sample card number), changing text on a
  page with more than 256 KiB of it, and a component that attaches a shadow root during the capture.
- A value a script writes to a text field and takes back between two frames is not seen, as on the base. The field does not
  paint it, but a copy of it in text is judged by the rules only.

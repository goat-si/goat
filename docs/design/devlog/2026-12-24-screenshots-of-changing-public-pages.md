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
  once as it is seen, and again after a style or class write that may join noted blocks. New attribute values are judged
  as text, as a stylesheet can show them.
- **Nothing is judged once the tab hid something.** A frame that masks text or a field that may hold a value, or did so at
  any time since the helper was installed, takes the path of the base: changes are masked before the freeze and refuse
  after it. A change that cannot be judged and a field or frame that comes or goes count as well. Main refuses noted
  changes of one frame when another hides something, was not read, is not shown or navigated. No rule recognises a
  password or a card code that a page copies into plain text, and comparing values always misses a variant (review
  round 2). An empty field in a closed dialog and `<input type="hidden">` do not count.
- **Before the decision, a change is masked and noted.** The mask is dropped only when the page turns out to hide nothing,
  and the note is judged then.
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

## Verification (Electron 45.7, Linux, 20 captures per page, accepted on the base and now)

| Page | Base | Now |
|---|---|---|
| `trygoat.ai/ko/` top, middle, lower | 18, 19, 20 | 20, 20, 20 |
| `trygoat.ai` | 18 | 20 |
| `linear.app` | 0 | 20 |
| `tailwindcss.com` | 8 | 20 |
| `vercel.com`, `developer.mozilla.org` | 20, 20 | 20, 20 |
| `github.com/login`, its field masked every time | 20 | 20 |
| `stripe.com` | 0 | 0 |

- Ten hostile fixture pages, 40 captures each: no unmasked pixel of the secret in any accepted capture. A control page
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
- Every P1 let a page show a secret that the base masks or refuses. Each is fixed with a test that failed before.

## Known limits

- **Wider than before:** the open P2 of `2026-12-23-desktop-preview-oopif-crash-coordinates.md` (a page moves a masked
  field through a stylesheet in a second round of its own `ResizeObserver` callbacks and back before the next frame) was
  hidden by a refusal when the page also changed text. Such a page is now judged like one without the text change.
- **Wider than before:** two noted halves of a secret that a stylesheet edit, an attribute the helper does not watch or a
  slot puts side by side are not read again. The base refuses the text change and accepts the rest.
- The first 11 digits of a card number, and up to ten letters after `Bearer`, `Basic` or `sk-`, are not taken for the start
  of a secret, as counters and prose look the same.
- The value of an `<input type="hidden">` that a page copies into text is judged by the rules only, so a short code passes.
  The base refuses the change and accepts the same text at rest. Most forms carry such a field.
- A page that changes the placeholder of a text field in the few milliseconds of the set-up is treated as one that hides
  something (1 of 40 captures of a page that types one every 40 ms).
- Still refused, as on the base: changing text on a page that masks something, for example an API page with an example key
  and a live counter, or a sign-in page with a ticker. Also a page that masks something, even off screen, and writes
  styles in every frame while an animation runs (the Stripe home page, for its sample card number), changing text on a
  page with more than 256 KiB of it, and a component that attaches a shadow root during the capture.
- A value a script writes to a text field and takes back between two frames is not seen, as on the base. It is not painted.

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

- **Judge a change by what it shows.** From the moment the page is read, the helper notes every changed text run and
  every shown field whose description changed (`captureRedactionChanges.ts`). It does so in the mutation callback, which
  runs before the change can be painted. `verify()` returns the notes and main judges them with `decideFrame`, filled
  secrets included (`changesAreHarmless`). Anything it would mask refuses the capture. The notes survive a thaw,
  because what was noted may have been painted. They are bounded at 256 Ki characters. Past that the change is not
  judged.
- **The whole inline run is read**, also after something was removed or blanked, and again after a style or class write
  that may join two noted blocks. New `title`, `placeholder` and `aria-label` values are judged as text, as a stylesheet
  can show them.
- **Half a secret counts.** A page that types a secret shows most of it before a rule matches. `endsInsideSecret` asks the
  shared ruleset whether the text would go on into a secret, completes card numbers and compares starts of filled
  secrets. There is no second list of patterns.
- **Not judged, so masked, and refused while frozen:** an added or removed field, iframe, object or embed, a change inside
  masked text or an editable element, an attribute other than style or class of a masked field, a changed value of a
  field that can hold text, typing into a shown field, a replaced document.
- **Sliders, radio buttons, checkboxes and colour fields** may change their value: they hold no text.
- **Shadow roots.** The page cannot see a closed root. One found while frozen refuses the capture. Every element taken out
  of the page that can have a root is looked into by main (`DOM.describeNode`), as the root stays with its element.
- **Motion matters only where something is masked.** The helper reports drift apart from content. Main accepts drift in a
  frame only if nothing in it, rendered or not, and nothing in a shown frame below it is masked. A hidden empty field
  counts as masked only if it would be masked in sight.
- **Ticks before the first read** need no masks: `collect` reads the page anyway and starts from nothing.
- **Fail closed by default.** Without `captureRedactionChanges` the helper refuses every change, as before. Live recording
  does not use it and is unchanged.

## Audit

Plan audit (independent, on the first draft of this plan): 0 P0, 4 P1, 9 P2. Fixed: closed roots on elements that are
removed (P1), notes across a thaw (P1), joined halves (P1), typed secrets (P1), and P2 5, 6, 7, 9, 10, 11 and 13. P2 12 is
half done: a late root found before the freeze is read and judged, one found while frozen refuses. P2 8 is under known
limits.

## Known limits

- **Wider than before:** the open P2 of `2026-12-23-desktop-preview-oopif-crash-coordinates.md` (a page moves a masked
  field through a stylesheet in a second round of its own `ResizeObserver` callbacks and back before the next frame) was
  hidden by a refusal when the page also changed text. Such a page is now judged like one without the text change.
- A page that has something masked, even off screen, and writes styles in every frame while an animation runs is still
  refused. The Stripe home page is one.
- A value a script writes to a text field and takes back within one frame is not seen, as on the base. It is not painted
  either, unless a frame falls in between, and each frame is checked.

# Desktop runs the shared browser page scripts

## Goal
The Desktop browser runs `center_by_id.js`, `query_selector.js`, `page_wait.js`, `page_witness.js` and `fill_fields.js` of
`packages/browser-core/src/page-scripts`, and its own copies are gone. Waits for `hidden` and `detached` see open shadow
roots and same-origin frames in both engines. Desktop keeps a 0x0 input that sits in view, and refuses a date, time or
number its field cannot read.

## Baseline & Audit Evidence
Base `eddded590c5efaf96e82baa2a4b242678da3cf94`, observed on 2026-12-31.

- Seven new cases of `wait_cases.json` failed the same way in both engines. A wait for `hidden` was met while an open
  shadow root or a frame of the page showed the element.
- Desktop wrote `23/12/2026` into a date field, answered `ok` and left the field empty.
- Two Desktop tests already failed on this Mac without the change. `ScreenTabChromium.test.ts` ("does not count a layer
  that went away before the click") failed in every run. The upload through an iframe button failed in 5 of 6 runs.
- An independent audit of the plan found two regressions before any code was written: a card number typed into a field
  the person had not named, and refused clicks under bars that float near an edge. All nine findings were taken.
- The first review of the finished change failed it. A fill whose field's frame left the page on the input was reported
  as nothing typed, so the page got no fence. The click point was ignored for a target in a frame, and a form field named
  `matches` switched the cover check off. Each has a test that failed before its fix.

## Decisions
- `AutomationPortShared.ts` reads the scripts as files, which works in tests. `bundle-main.ts` puts their text in place of
  the reads and fails the build when one is left, because the app ships no `packages` folder.
- Rules only Desktop had moved into the shared scripts: bars that float near an edge, scroll snapping, partial logins and
  cards, and the named card field first. The direct engine gains them too.
- A dialog at an edge covers its target on Desktop (`dialogs`). The direct engine still scrolls out from under one.
- A layer around a frame counts before a bar inside it.
- `hidden` asks about the matches of all roots together. On a page with more than 200,000 elements, what was not found
  does not count as gone.
- Desktop checks the origin and types in one call in an isolated world. Page hooks on a field no longer see the script.
- Desktop now refuses a secret for a named field nobody can see, as the direct engine does.
- A readable number still goes through the keys, so a covered field is refused as before.
- `ScreenTabVerify.ts` lost a probe that only its test used. The test now guards the witness that production runs.

## Verification Proofs
The pull request lists the commands and results for its final head.

- NOT RUN: a packaged Desktop build. The bundle was built in memory: it holds the five scripts and no file reads of them.

## Open Gaps
- `ops_fill.rs` still reads "Cannot find context" as nothing typed, which the review showed to be wrong for a page that
  removes its own frame. The file belongs to another change.
- A 0x0 input inside a cross-origin frame is still marked offscreen (`Observation.ts`).
- `verify_state` looks at the first match of a selector only, while `wait_for` looks at all of them.
